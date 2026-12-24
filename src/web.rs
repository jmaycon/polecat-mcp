//! Opens one page: from memory, else by a plain request, else with the browser. Always at the pace of the site.

use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use reqwest::header::{self, HeaderMap};
use tokio::{sync::Semaphore, time::Instant};
use tracing::info;
use url::Url;

use crate::{
    browser::Browser,
    fetch::Fetcher,
    now,
    pace::{Pace, Signal, Turn, Wait},
    page::{self, Page},
    robots::{self, Robots},
    store::Store,
};

const REDIRECTS: usize = 5;

/// Why there is no page.
#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    /// robots.txt says no.
    Robots(String),
    /// Nothing can be read from this site for now.
    Wait(Wait),
    Other(String),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Robots(host) => write!(f, "robots.txt of {host} does not allow this page"),
            Self::Wait(wait) => wait.fmt(f),
            Self::Other(text) => f.write_str(text),
        }
    }
}

impl From<Wait> for Problem {
    fn from(wait: Wait) -> Self {
        Self::Wait(wait)
    }
}

impl<T: Into<String>> From<T> for Problem {
    fn from(text: T) -> Self {
        Self::Other(text.into())
    }
}

/// Which hosts may be opened. A name stands for its subdomains too.
#[derive(Default)]
pub struct Hosts {
    pub allow: Vec<String>,
    pub deny: Vec<String>,
}

impl Hosts {
    pub fn parse(allow: &str, deny: &str) -> Self {
        let list = |text: &str| text.split(',').map(|h| h.trim().trim_start_matches("*.").to_ascii_lowercase()).filter(|h| !h.is_empty()).collect();
        Self { allow: list(allow), deny: list(deny) }
    }

    fn check(&self, url: &Url) -> Result<(), String> {
        let host = url.host_str().unwrap_or_default().trim_end_matches('.');
        let has = |list: &[String]| list.iter().any(|h| host == h || host.strip_suffix(h.as_str()).is_some_and(|rest| rest.ends_with('.')));
        if has(&self.deny) || (!self.allow.is_empty() && !has(&self.allow)) {
            return Err(format!("the settings of this server do not allow {host}"));
        }
        Ok(())
    }
}

pub struct Web {
    pub fetcher: Fetcher,
    pub browser: Option<Browser>,
    pub pace: Pace,
    pub store: Store,
    pub hosts: Hosts,
    pub obey_robots: bool,
    /// Reading a large page is work for the processor, so only a few at once.
    pub readers: Semaphore,
    pub rules: Mutex<HashMap<String, (Instant, Arc<Robots>)>>,
}

/// The name under which a site is paced. The variant with www is the same site.
pub fn site(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default().trim_end_matches('.');
    let host = host.strip_prefix("www.").unwrap_or(host);
    url.port().map_or(host.into(), |port| format!("{host}:{port}"))
}

/// Without the parts that only follow people around.
pub fn tidy_url(text: &str) -> Option<Url> {
    let mut url = Url::parse(text.trim()).ok().filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host())?;
    url.set_fragment(None);
    if url.query().is_some() {
        let tracks = |part: &&str| !part.starts_with("utm_") && !["fbclid=", "gclid=", "msclkid="].iter().any(|t| part.starts_with(t));
        let kept = url.query().unwrap_or_default().split('&').filter(tracks).collect::<Vec<_>>().join("&");
        url.set_query((!kept.is_empty()).then_some(&kept));
    }
    Some(url)
}

fn text<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default()
}

fn retry_after(value: &str) -> Option<Duration> {
    let value = value.trim();
    value.parse().ok().map(Duration::from_secs).or_else(|| httpdate::parse_http_date(value).ok()?.duration_since(SystemTime::now()).ok())
}

fn signal(status: u16, challenged: bool, wait: &str) -> Signal {
    match status {
        429 | 503 => Signal::Slower(retry_after(wait)),
        _ if challenged || status == 403 => Signal::Blocked,
        _ => Signal::Fine,
    }
}

/// Pages that some protections show instead of the real one, with status 200 or 403.
fn is_challenge(title: &str) -> bool {
    ["just a moment...", "attention required! | cloudflare", "access denied", "are you a robot?", "pardon our interruption..."]
        .contains(&title.trim().to_lowercase().as_str())
}

fn refused(host: &str, status: u16, challenged: bool) -> Problem {
    match status {
        _ if challenged => format!("{host} asks for proof of a person, which this server does not give; use another source").into(),
        403 => format!("{host} refused the page (403)").into(),
        429 => format!("{host} answered 429, too many requests; try again later").into(),
        _ => format!("{host} answered {status}").into(),
    }
}

impl Web {
    pub fn new(fetcher: Fetcher, browser: Option<Browser>, pace: Pace, store: Store, hosts: Hosts, obey_robots: bool) -> Self {
        Self { fetcher, browser, pace, store, hosts, obey_robots, readers: Semaphore::new(4), rules: Mutex::default() }
    }

    fn check(&self, url: &Url) -> Result<(), Problem> {
        self.hosts.check(url)?;
        Ok(self.fetcher.check(url)?)
    }

    /// Waits for the site at most `patience` before each request.
    pub async fn open(&self, asked: &Url, browser: bool, fresh: bool, patience: Duration) -> Result<Arc<Page>, Problem> {
        self.check(asked)?;
        let saved = || self.store.page(asked.as_str(), now()).filter(|page| !fresh && (page.browser || !browser));
        if let Some(page) = saved() {
            return Ok(page);
        }
        if browser && self.browser.is_none() {
            return Err("this server has no browser".into());
        }
        let mut url = asked.clone();
        let mut turn = self.pace.turn(&site(&url), patience).await?;
        if let Some(page) = saved() {
            return Ok(page); // another caller was quicker
        }
        let mut plain = None;
        if !browser {
            let page = self.plain(&mut url, &mut turn, patience).await?;
            if !page.thin || self.browser.is_none() {
                return self.keep(asked, page);
            }
            plain = Some(page);
        }
        if plain.is_some() {
            drop(turn);
            turn = match self.pace.turn(&site(&url), patience).await {
                Ok(turn) => turn,
                Err(wait) => {
                    let page = plain.filter(|page| !page.text.is_empty()).ok_or(wait.clone())?;
                    return Ok(Arc::new(Page { note: wait.to_string(), ..page }));
                }
            };
        }
        match (self.rendered(&url, &mut turn).await, plain) {
            (Ok(page), _) => self.keep(asked, page),
            (Err(problem), Some(page)) if !page.text.is_empty() => Ok(Arc::new(Page { note: problem.to_string(), ..page })),
            (Err(problem), _) => Err(problem),
        }
    }

    fn keep(&self, asked: &Url, page: Page) -> Result<Arc<Page>, Problem> {
        if page.text.is_empty() {
            return Err(if page.browser || self.browser.is_some() { "the page has no text" } else { "the page has no text; it may need a browser" }.into());
        }
        let page = Arc::new(page);
        self.store.save(asked.as_str(), &page, now());
        Ok(page)
    }

    /// `url` becomes the address that answered.
    async fn plain(&self, url: &mut Url, turn: &mut Turn, patience: Duration) -> Result<Page, Problem> {
        for _ in 0..=REDIRECTS {
            self.check(url)?;
            if site(url) != turn.host() {
                *turn = self.pace.turn(&site(url), patience).await?;
            }
            self.ask_robots(url, turn).await?;
            let answer = self.fetcher.get(url).await?;
            let status = answer.status.as_u16();
            if answer.status.is_redirection() && status != 304 {
                let to = text(&answer.headers, "location");
                *url = url.join(to).ok().filter(|_| !to.is_empty()).ok_or("a redirect to an unusable address")?;
                url.set_fragment(None);
                continue;
            }
            let challenged = text(&answer.headers, "cf-mitigated") == "challenge";
            if !answer.status.is_success() {
                turn.report(signal(status, challenged, text(&answer.headers, "retry-after")));
                info!(host = turn.host(), status, "refused");
                return Err(refused(turn.host(), status, challenged));
            }
            let (address, at) = (url.to_string(), now());
            let mut page = self.read(address, answer.body, answer.html, at).await?;
            if is_challenge(&page.title) {
                turn.report(Signal::Blocked);
                return Err(refused(turn.host(), status, true));
            }
            turn.report(Signal::Fine);
            let cache = text(&answer.headers, header::CACHE_CONTROL.as_str()).to_ascii_lowercase();
            page.keep = page.keep.min(keep(&cache, text(&answer.headers, "x-robots-tag")));
            info!(host = turn.host(), browser = false, thin = page.thin, "opened");
            return Ok(page);
        }
        Err("too many redirects".into())
    }

    async fn rendered(&self, url: &Url, turn: &mut Turn) -> Result<Page, Problem> {
        let browser = self.browser.as_ref().ok_or("this server has no browser")?;
        self.fetcher.check_name(url).await?;
        self.ask_robots(url, turn).await?;
        let got = browser.open(url, self.fetcher.agent()).await?;
        let header = |name: &str| got.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).and_then(|(_, v)| v.as_str()).unwrap_or_default();
        let end = Url::parse(&got.url).map_err(|_| "the browser ended at an unusable address")?;
        self.check(&end)?;
        let page = self.read(end.to_string(), got.html.clone(), true, now()).await;
        let challenged = got.blocked || page.as_ref().is_ok_and(|page| is_challenge(&page.title));
        if challenged || got.status >= 400 {
            turn.report(signal(got.status, challenged, header("retry-after")));
            return Err(refused(turn.host(), got.status, challenged));
        }
        turn.report(Signal::Fine);
        if site(&end) != turn.host() && self.obey_robots {
            // The browser followed a redirect by itself; what it found is used only if that site agrees.
            let mut turn = self.pace.turn(&site(&end), Duration::from_secs(10)).await?;
            self.ask_robots(&end, &mut turn).await?;
        }
        let mut page = page?;
        page.browser = true;
        page.keep = page.keep.min(keep(&header("cache-control").to_ascii_lowercase(), header("x-robots-tag")));
        info!(host = turn.host(), browser = true, "opened");
        Ok(page)
    }

    async fn read(&self, url: String, body: String, html: bool, at: i64) -> Result<Page, Problem> {
        let _reader = self.readers.acquire().await.map_err(|_| "stopping")?;
        let read = move || if html { page::from_html(&url, &body, at) } else { Ok(page::from_text(&url, &body, at)) };
        Ok(tokio::task::spawn_blocking(read).await.map_err(|_| "the page could not be read")??)
    }

    async fn ask_robots(&self, url: &Url, turn: &mut Turn) -> Result<(), Problem> {
        if !self.obey_robots {
            return Ok(());
        }
        let robots = self.robots(url, turn).await?;
        turn.at_least(robots.delay.unwrap_or_default());
        let path = &url[url::Position::BeforePath..url::Position::AfterQuery];
        if robots.allows(path) { Ok(()) } else { Err(Problem::Robots(turn.host().into())) }
    }

    /// The rules of a site, asked once a day. Belongs to the turn of the page, because no site expects a pause between the two.
    pub async fn robots(&self, url: &Url, turn: &Turn) -> Result<Arc<Robots>, Problem> {
        let origin = url.origin().ascii_serialization();
        if let Some((until, robots)) = self.rules.lock().unwrap().get(&origin)
            && *until > Instant::now()
        {
            return Ok(robots.clone());
        }
        let mut at = url.join("/robots.txt").map_err(|_| "an unusable address")?;
        let (mut robots, mut hours) = (Robots::all(true), 24.0);
        for _ in 0..=REDIRECTS {
            let answer = match self.fetcher.get(&at).await {
                Ok(answer) => answer,
                Err(why) if why.starts_with("cannot read") || why.contains("larger") => break, // not a robots.txt
                Err(why) => return Err(why.into()),
            };
            let status = answer.status.as_u16();
            if answer.status.is_redirection() {
                match at.join(text(&answer.headers, "location")) {
                    Ok(to) => at = to,
                    Err(_) => break,
                }
                continue;
            }
            if answer.status.is_success() {
                robots = Robots::parse(&answer.body, robots::product(self.fetcher.agent()));
            } else if answer.status.is_server_error() || status == 429 {
                // The standard: when a site cannot say, the answer is no. Ask again soon.
                turn.report(signal(status, false, text(&answer.headers, "retry-after")));
                (robots, hours) = (Robots::all(false), 0.2);
            }
            break;
        }
        let robots = Arc::new(robots);
        let mut rules = self.rules.lock().unwrap();
        if rules.len() > 2000 {
            rules.clear();
        }
        rules.insert(origin, (Instant::now() + Duration::from_secs_f64(hours * 3600.0), robots.clone()));
        Ok(robots)
    }

    /// The addresses in the sitemaps of a site, from a few files at most.
    pub async fn sitemap(&self, page: &Url, patience: Duration) -> Vec<Url> {
        let mut found = Vec::new();
        let Ok(turn) = self.pace.turn(&site(page), patience).await else { return found };
        let listed = if self.obey_robots { self.robots(page, &turn).await.map(|r| r.sitemaps.clone()).unwrap_or_default() } else { vec![] };
        drop(turn);
        let mut files: Vec<Url> = listed.iter().filter_map(|s| Url::parse(s).ok()).collect();
        if files.is_empty() {
            files.extend(page.join("/sitemap.xml"));
        }
        files.reverse();
        let mut asked = 0;
        while let Some(file) = files.pop() {
            if asked == 4 || found.len() > 20_000 {
                break;
            }
            if site(&file) != site(page) || self.check(&file).is_err() || file.path().ends_with(".gz") {
                continue;
            }
            asked += 1;
            let Ok(mut turn) = self.pace.turn(&site(&file), patience).await else { break };
            if self.ask_robots(&file, &mut turn).await.is_err() {
                continue;
            }
            let Ok(answer) = self.fetcher.get(&file).await else { continue };
            turn.report(signal(answer.status.as_u16(), false, text(&answer.headers, "retry-after")));
            let more = answer.body.contains("<sitemapindex");
            for part in answer.body.split("<loc>").skip(1) {
                let place = part.split("</loc>").next().unwrap_or_default().trim().replace("&amp;", "&");
                let Some(url) = tidy_url(&place) else { continue };
                if more { files.push(url) } else { found.push(url) }
            }
        }
        found
    }
}

/// Seconds that a copy may stay. "private" is meant for pages about one person. This server never logs in, so what it gets is
/// the same for everybody, and a short stay saves the site from being asked again for each question.
fn keep(cache: &str, robots: &str) -> i64 {
    if cache.contains("no-store") || !page::may_keep(&robots.to_ascii_lowercase()) {
        0
    } else if cache.contains("private") {
        900
    } else {
        i64::MAX
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_and_addresses() {
        let url = |text| tidy_url(text).unwrap();
        let hosts = Hosts::parse("example.org, *.example.com", "bad.example.org");
        for (address, fine) in
            [("https://example.org/", true), ("https://a.example.com/", true), ("https://x.bad.example.org/", false), ("https://notexample.org/", false)]
        {
            assert_eq!(hosts.check(&url(address)).is_ok(), fine, "{address}");
        }
        assert!(Hosts::default().check(&url("https://any.org")).is_ok());
        assert_eq!(url("https://a.org/x?utm_source=b&c=d#e").as_str(), "https://a.org/x?c=d");
        assert_eq!(url("https://a.org/x?gclid=1").as_str(), "https://a.org/x");
        assert!(tidy_url("file:///etc/passwd").is_none() && tidy_url("p3").is_none());
        assert_eq!((site(&url("https://www.a.org/")), site(&url("http://a.org:81/"))), ("a.org".into(), "a.org:81".into()));
    }

    #[test]
    fn signs_of_a_site_that_wants_less() {
        assert_eq!(signal(429, false, "120"), Signal::Slower(Some(Duration::from_secs(120))));
        assert_eq!((signal(503, false, ""), signal(403, false, ""), signal(200, true, "")), (Signal::Slower(None), Signal::Blocked, Signal::Blocked));
        assert_eq!((signal(404, false, ""), signal(500, false, "")), (Signal::Fine, Signal::Fine));
        assert!(retry_after("Fri, 31 Dec 2100 23:59:59 GMT").is_some() && retry_after("soon").is_none());
        assert!(is_challenge("Just a moment...") && !is_challenge("Access denied errors explained"));
        assert_eq!((keep("private, max-age=1", ""), keep("private, no-store", ""), keep("", "NoArchive")), (900, 0, 0));
        assert_eq!(keep("max-age=60", "noindex"), i64::MAX);
    }
}
