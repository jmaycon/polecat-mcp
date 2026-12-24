//! A small crawl of one part of one site. It goes on in the background, and the same call collects the rest.

use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
    sync::{Arc, Mutex},
    time::Duration,
};

use tokio::{sync::watch, time::Instant};
use url::Url;

use crate::{
    page::Page,
    rank, shorten,
    web::{Problem, Web, site, tidy_url},
};

/// Crawls at the same moment.
const RUNNING: usize = 32;
/// How long a finished report stays.
const KEEP: Duration = Duration::from_secs(1800);
/// How long the background waits for a turn, or for a site that asks for a short rest.
const PATIENCE: Duration = Duration::from_secs(120);

struct Row {
    id: u64,
    path: String,
    title: String,
    score: f64,
    snippet: String,
}

#[derive(Default)]
struct Report {
    scope: String,
    rows: Vec<Row>,
    robots: usize,
    failed: Vec<String>,
    left: usize,
    end: Option<Instant>,
    stopped: Option<String>,
}

pub struct Job {
    report: Mutex<Report>,
    done: watch::Sender<bool>,
}

type Key = (String, String, usize);

#[derive(Default)]
pub struct Jobs(Mutex<HashMap<Key, Arc<Job>>>);

/// The part of a site that belongs to a start address: its folder, or everything below it.
#[derive(Clone, Debug)]
struct Scope {
    site: String,
    path: String,
}

impl Scope {
    /// A start at the front page means the whole site, also when it answers with /en/home.
    fn new(asked: &Url, answered: &Url) -> Self {
        let path = if asked.path() == "/" { "/" } else { answered.path() };
        let last = path.rsplit('/').next().unwrap_or_default();
        let path = if last.contains('.') { &path[..path.len() - last.len()] } else { path };
        Self { site: site(answered), path: path.trim_end_matches('/').into() }
    }

    fn has(&self, url: &Url) -> bool {
        site(url) == self.site && url.path().strip_prefix(&self.path).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }
}

/// Files that are not pages.
fn is_file(url: &Url) -> bool {
    const FILES: &str = " pdf png jpg jpeg gif svg webp ico css js mjs json xml rss atom zip gz tgz tar exe dmg msi deb rpm mp3 mp4 webm mov woff woff2 ";
    let name = url.path().rsplit('/').next().unwrap_or_default();
    name.rsplit_once('.').is_some_and(|(_, end)| FILES.contains(&format!(" {} ", end.to_ascii_lowercase())))
}

/// One key for addresses that differ only in ways that rarely matter.
fn same(url: &Url) -> String {
    let query = url.query().map(|q| format!("?{q}")).unwrap_or_default();
    let path = ["index.html", "index.htm", "index.php"].iter().find_map(|end| url.path().strip_suffix(end)).unwrap_or(url.path());
    format!("{}{}{query}", site(url), path.trim_end_matches('/'))
}

fn promise(question: &str, url: &Url, words: &str) -> f64 {
    let depth = url.path().split('/').filter(|p| !p.is_empty()).count() as f64;
    rank::coverage(question, &format!("{words} {}", url.path())) * 10.0 - depth * 0.1 - f64::from(url.query().is_some())
}

fn row(id: u64, page: &Page, question: &str) -> Row {
    let passages = page.passages();
    let score = |text: &str| rank::coverage(question, text);
    let best = passages.iter().max_by(|a, b| score(&a.text).total_cmp(&score(&b.text)).then(std::cmp::Ordering::Greater));
    let mut snippet = String::new();
    let mut total = score(&page.title) * 0.5;
    if let Some(best) = best {
        total += score(&best.text) + score(&best.heading) * 0.5;
        let parts: Vec<&str> = best.text.split_inclusive(". ").collect();
        let start = (0..parts.len()).rev().max_by(|&a, &b| score(parts[a]).total_cmp(&score(parts[b]))).unwrap_or(0);
        snippet = shorten(parts[start..].concat().replace('\n', " ").trim(), 180);
    }
    let path = Url::parse(&page.url).map(|u| u[url::Position::BeforePath..].to_string()).unwrap_or_default();
    Row { id, path: shorten(&path, 100), title: shorten(&page.title, 200), score: total, snippet }
}

/// The name of the site at the end of every title, with what separates it.
fn repeated(titles: &[String]) -> &str {
    let named: Vec<&String> = titles.iter().filter(|t| [" | ", " - ", " – ", " — ", " · "].iter().any(|s| t.contains(s))).collect();
    let Some(first) = named.first().filter(|_| named.len() > 1) else { return "" };
    let ends = |end: &str| titles.iter().all(|t| t.ends_with(end) || end.ends_with(t.as_str()));
    let starts = first.match_indices(['|', '-', '–', '—', '·']).filter(|(i, _)| first[..*i].ends_with(' ')).map(|(i, _)| &first[i - 1..]);
    starts.into_iter().find(|end| ends(end)).unwrap_or_default()
}

impl Jobs {
    /// Starts the crawl, or finds the one that is running or has just ended.
    pub fn start(&self, web: &Arc<Web>, url: Url, question: &str, pages: usize) -> Result<Arc<Job>, String> {
        let mut jobs = self.0.lock().unwrap();
        jobs.retain(|_, job| job.report.lock().unwrap().end.is_none_or(|end| end.elapsed() < KEEP));
        let key = (url.to_string(), question.to_lowercase(), pages);
        if let Some(job) = jobs.get(&key) {
            return Ok(job.clone());
        }
        if jobs.values().filter(|job| job.report.lock().unwrap().end.is_none()).count() >= RUNNING {
            return Err("too many crawls are running; try again in a minute".into());
        }
        let job = Arc::new(Job { report: Mutex::default(), done: watch::channel(false).0 });
        jobs.insert(key, job.clone());
        let (web, question, work) = (web.clone(), question.to_string(), job.clone());
        tokio::spawn(async move {
            let stopped = crawl(&web, &work.report, url, &question, pages).await.err();
            let mut report = work.report.lock().unwrap();
            report.stopped = stopped;
            report.end = Some(Instant::now());
            drop(report);
            work.done.send_replace(true);
        });
        Ok(job)
    }
}

/// Addresses that were found and not read yet.
struct Frontier<'a> {
    scope: Scope,
    question: &'a str,
    seen: HashSet<String>,
    waiting: Vec<(f64, Url)>,
}

impl Frontier<'_> {
    fn add(&mut self, url: &str, words: &str) {
        let Some(url) = tidy_url(url) else { return };
        if self.scope.has(&url) && !is_file(&url) && self.waiting.len() < 20_000 && self.seen.insert(same(&url)) {
            self.waiting.push((promise(self.question, &url, words), url));
        }
    }

    /// The most promising; of equals, the one that was found first.
    fn next(&mut self) -> Option<Url> {
        let best = (0..self.waiting.len()).rev().max_by(|&a, &b| self.waiting[a].0.total_cmp(&self.waiting[b].0))?;
        Some(self.waiting.remove(best).1)
    }
}

/// An error is the reason why it ended early.
async fn crawl(web: &Web, report: &Mutex<Report>, start: Url, question: &str, pages: usize) -> Result<(), String> {
    let first = web.open(&start, false, false, PATIENCE).await.map_err(|problem| problem.to_string())?;
    let answered = Url::parse(&first.url).map_err(|e| e.to_string())?;
    let scope = Scope::new(&start, &answered);
    report.lock().unwrap().scope = format!("{}{}/", scope.site, scope.path);
    let mut frontier = Frontier { scope, question, seen: HashSet::from([same(&start), same(&answered)]), waiting: Vec::new() };
    let take = |page: &Page, frontier: &mut Frontier| {
        page.links.iter().for_each(|(url, words)| frontier.add(url, words));
        let row = row(web.store.id(&page.url), page, question);
        let mut report = report.lock().unwrap();
        if report.rows.iter().all(|known| known.id != row.id) {
            report.rows.push(row);
        }
        report.left = frontier.waiting.len();
    };
    take(&first, &mut frontier);
    if pages > 1 {
        web.sitemap(&answered, PATIENCE).await.iter().for_each(|url| frontier.add(url.as_str(), ""));
    }
    let mut tries = pages * 2;
    while report.lock().unwrap().rows.len() < pages && tries > 0 {
        let Some(url) = frontier.next() else { break };
        match web.open(&url, false, false, PATIENCE).await {
            Ok(page) => {
                tries -= 1;
                // A redirect can lead out of the part that was asked for.
                if Url::parse(&page.url).is_ok_and(|end| frontier.scope.has(&end)) {
                    take(&page, &mut frontier);
                }
            }
            Err(Problem::Robots(_)) => report.lock().unwrap().robots += 1, // costs the site nothing
            Err(Problem::Wait(wait)) => return Err(wait.to_string()),
            Err(Problem::Other(why)) => {
                tries -= 1;
                report.lock().unwrap().failed.push(format!("{} ({why})", shorten(url.path(), 60)));
            }
        }
        report.lock().unwrap().left = frontier.waiting.len();
    }
    Ok(())
}

impl Job {
    /// What is known when the crawl ends, or after `patience`.
    pub async fn report(&self, question: &str, pages: usize, patience: Duration) -> Result<String, String> {
        let mut done = self.done.subscribe();
        let _ = tokio::time::timeout(patience, done.wait_for(|done| *done)).await;
        let report = self.report.lock().unwrap();
        if let (true, Some(why)) = (report.rows.is_empty(), &report.stopped) {
            return Err(why.clone());
        }
        let mut out = format!("{}: {} pages read, {} more known\n", report.scope, report.rows.len(), report.left);
        if report.rows.is_empty() {
            out = "Nothing yet.\n".into();
        }
        let mut rows: Vec<&Row> = report.rows.iter().collect();
        rows.sort_by(|a, b| b.score.total_cmp(&a.score));
        let titles: Vec<String> = report.rows.iter().map(|row| row.title.clone()).collect();
        let name = repeated(&titles);
        let mut without = Vec::new();
        for row in rows {
            if row.score > 0.0 || question.trim().is_empty() {
                let snippet = if question.trim().is_empty() { String::new() } else { format!(": {}", row.snippet) };
                let _ = writeln!(out, "p{} {} {}{snippet}", row.id, row.path, shorten(row.title.strip_suffix(name).unwrap_or(&row.title), 70));
            } else {
                without.push(format!("p{} {}", row.id, shorten(&row.path, 50)));
            }
        }
        if !without.is_empty() {
            let _ = writeln!(out, "Without these words: {}", without.join(", "));
        }
        if report.robots > 0 {
            let _ = writeln!(out, "Skipped: {} by robots.txt", report.robots);
        }
        if !report.failed.is_empty() {
            let _ = writeln!(out, "Failed: {}{}", report.failed[..report.failed.len().min(3)].join(", "), if report.failed.len() > 3 { ", …" } else { "" });
        }
        if let Some(why) = &report.stopped {
            let _ = writeln!(out, "Stopped early: {why}");
        } else if report.end.is_none() {
            let _ = writeln!(out, "Still reading, up to {pages} pages. Repeat this call for the rest.");
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crawl_stays_in_its_part_of_the_site() {
        let url = |text| Url::parse(text).unwrap();
        let docs = Scope::new(&url("https://www.a.org/docs/intro.html"), &url("https://www.a.org/docs/intro.html"));
        for (address, inside) in [
            ("https://a.org/docs/x", true),
            ("https://a.org/docs", true),
            ("https://a.org/docsold", false),
            ("https://a.org/", false),
            ("https://b.a.org/docs/x", false),
        ] {
            assert_eq!(docs.has(&url(address)), inside, "{address}");
        }
        assert!(Scope::new(&url("https://a.org"), &url("https://a.org/en/home")).has(&url("https://a.org/x")));
        assert!(is_file(&url("https://a.org/x.PDF")) && !is_file(&url("https://a.org/v1.2/x")));
        assert_eq!(same(&url("http://www.a.org/x/index.html")), same(&url("https://a.org/x")));
        assert_eq!(repeated(&["Fees | Shop".into(), "Home | Shop".into(), "Shop".into()]), " | Shop");
        assert_eq!((repeated(&["Fees".into(), "Bees".into()]), repeated(&["Fees | Shop".into()])), ("", ""));
        assert!(promise("pricing", &url("https://a.org/pricing"), "") > promise("pricing", &url("https://a.org/about"), "About"));
    }
}
