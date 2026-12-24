//! The server as an agent uses it: over HTTP, with a stand-in for the web and for Crawl4AI.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::post,
};
use polecat_mcp::{
    browser::Browser,
    fetch::Fetcher,
    pace::{Pace, Rules},
    server::{Inner, Polecat, Shape, Tokens, router},
    site::Jobs,
    store::Store,
    web::{Hosts, Web},
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

const TOKEN: &str = "secret";
const HASH: &str = "me:2bb80d537b1da3e38bd30361aa855686bde0eacd7162fef6a25fe97bf527a25b";
const AGENT: &str = "polecat-mcp/test";

/// Every request that the site got, and when.
type Seen = Arc<Mutex<Vec<(String, Instant)>>>;

async fn serve(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

const ROBOTS: &str = "User-agent: polecat-mcp\nDisallow: /secret\nDisallow: /docs/hidden\nUser-agent: *\nDisallow: /";

async fn answer(State(seen): State<Seen>, request: Request) -> Response {
    let path = request.uri().to_string();
    assert_eq!(request.headers()["user-agent"], AGENT);
    seen.lock().unwrap().push((path.clone(), Instant::now()));
    let filler = "Lorem ipsum dolor sit amet. ".repeat(100);
    let doc = |title: &str, text: &str, links: &str| Html(format!("<title>{title}</title><main><h1>{title}</h1><p>{text}</p></main>{links}")).into_response();
    match path.as_str() {
        "/robots.txt" => ROBOTS.into_response(),
        "/prices" => Html(format!(
            "<title>Prices</title><script>x()</script><main><h1>Intro</h1><p>{filler}</p><h2>Teams</h2><p>The team plan costs 12 euros.</p><h2>End</h2><p>{filler}</p></main>"
        ))
        .into_response(),
        "/private" => ([(header::CACHE_CONTROL, "private, no-store")], Html("<p>Only for you.</p>")).into_response(),
        "/app" | "/broken" => Html("<div id=root></div><script src=app.js></script>").into_response(),
        "/moved" => Redirect::temporary("/prices").into_response(),
        path if path.starts_with("/to/") => Redirect::temporary(&format!("http://{}/prices", &path[4..])).into_response(),
        "/loop" => Redirect::temporary("/loop").into_response(),
        "/inside" => Redirect::temporary("file:///etc/passwd").into_response(),
        "/image" => ([(header::CONTENT_TYPE, "image/png")], "x").into_response(),
        "/busy" => (StatusCode::TOO_MANY_REQUESTS, [(header::RETRY_AFTER, "600")]).into_response(),
        "/wall" => (StatusCode::FORBIDDEN, [("cf-mitigated", "challenge")]).into_response(),
        "/sitemap.xml" => ([(header::CONTENT_TYPE, "application/xml")], {
            let host = request.headers()["host"].to_str().unwrap();
            format!("<urlset><url><loc>http://{host}/docs/export</loc></url><url><loc>http://{host}/other</loc></url></urlset>")
        })
            .into_response(),
        "/docs/" => doc("Docs", "Welcome.", "<nav><a href=a>Alpha</a><a href='b?utm_source=x'>Beta</a><a href=hidden>Hidden</a><a href=/other>Other</a><a href=x.pdf>PDF</a><a href=gone>Gone</a><a href=a#top>Again</a></nav>"),
        "/docs/a" => doc("Alpha", "Nothing here.", "<a href=c>Next</a>"),
        "/docs/b" => doc("Beta", "First. You can export invoices as CSV. Last.", ""),
        "/docs/c" => doc("Gamma", "More.", ""),
        "/docs/export" => doc("Export", "How to export all invoices to CSV files.", ""),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn site() -> (Seen, String) {
    let seen = Seen::default();
    (seen.clone(), serve(Router::new().fallback(answer).with_state(seen)).await)
}

async fn crawl4ai() -> (Arc<Mutex<Vec<String>>>, String) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route(
            "/crawl",
            post(|State(calls): State<Arc<Mutex<Vec<String>>>>, headers: HeaderMap, Json(body): Json<Value>| async move {
                assert_eq!(headers["authorization"], "Bearer inner");
                let (url, params) = (body["urls"][0].as_str().unwrap().to_string(), &body["browser_config"]["params"]);
                assert_eq!(params["user_agent"], AGENT);
                // Nothing that hides what this is.
                let text = body.to_string();
                assert!(["stealth", "magic", "simulate", "proxy", "js_code"].iter().all(|word| !text.contains(word)), "{text}");
                calls.lock().unwrap().push(url.clone());
                if url.ends_with("/broken") {
                    return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                }
                let html = "<title>App</title><div id=root><h1>Board</h1><p>Shown by a script.</p></div><script></script>";
                Json(json!({"success": true, "results": [{"url": url, "success": true, "html": html, "status_code": 200, "redirected_url": url, "response_headers": {}}]})).into_response()
            }),
        )
        .with_state(calls.clone());
    (calls, serve(app).await)
}

fn rules(delay: u64) -> Rules {
    Rules { delay: Duration::from_millis(delay), delay_max: Duration::from_secs(1), pause: Duration::from_secs(900), host_day: 100, hour: 100, fetches: 4 }
}

struct Agent {
    url: String,
    client: reqwest::Client,
}

impl Agent {
    async fn with(fetcher: Fetcher, rules: Rules, browser: Option<&str>, hosts: Hosts, patience: Duration, tokens: Option<Tokens>) -> Self {
        let browser = browser.map(|url| Browser::new(url, "inner", 2).unwrap());
        let web = Web::new(fetcher, browser, Pace::new(rules), Store::new(1000, 1 << 20), hosts, true);
        let polecat = Polecat(Arc::new(Inner { shape: Shape { patience, ..Default::default() }, web: Arc::new(web), jobs: Jobs::default() }));
        Self { url: serve(router(polecat, tokens, CancellationToken::new())).await, client: reqwest::Client::new() }
    }

    async fn new(rules: Rules, browser: Option<&str>, patience: Duration) -> Self {
        let tokens = Some(Tokens::parse(HASH).unwrap());
        Self::with(Fetcher::allowing_private(AGENT).unwrap(), rules, browser, Hosts::default(), patience, tokens).await
    }

    async fn send(&self, method: &str, params: Value) -> Value {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let request = self.client.post(format!("{}/mcp", self.url)).bearer_auth(TOKEN).header("accept", "application/json, text/event-stream");
        let answer = request.header("mcp-protocol-version", "2025-06-18").json(&body).send().await.unwrap();
        let (status, text) = (answer.status(), answer.text().await.unwrap());
        serde_json::from_str(&text).unwrap_or_else(|_| panic!("{status} {text}"))
    }

    /// The text, or the text of the refusal.
    async fn use_(&self, tool: &str, arguments: Value) -> Result<String, String> {
        let answer = self.send("tools/call", json!({"name": tool, "arguments": arguments})).await;
        let text = answer["result"]["content"][0]["text"].as_str().unwrap_or_else(|| panic!("{answer}")).to_string();
        if answer["result"]["isError"] == json!(true) { Err(text) } else { Ok(text) }
    }
}

const LONG: Duration = Duration::from_secs(20);

fn count(seen: &Seen, path: &str) -> usize {
    seen.lock().unwrap().iter().filter(|(p, _)| p == path).count()
}

#[tokio::test]
async fn a_page_gives_the_parts_that_answer() {
    let ((seen, base), (calls, inner)) = (site().await, crawl4ai().await);
    let agent = Agent::new(rules(0), Some(&inner), LONG).await;
    let page = |path: &str| json!({"page": format!("{base}{path}")});

    let text = agent.use_("page", json!({"page": format!("{base}/prices"), "question": "What does the team plan cost?"})).await.unwrap();
    assert!(text.starts_with("p1 Prices\n") && text.contains("# Teams") && text.contains("costs 12 euros") && !text.contains("Lorem"), "{text}");
    let outline = agent.use_("page", json!({"page": "p1"})).await.unwrap();
    assert!(outline.contains("Outline: s1 Intro; s6 Teams; s7 End") && outline.len() < 1000, "{outline}");
    let on = agent.use_("page", json!({"page": "p1", "section": "s6"})).await.unwrap();
    assert!(on.contains("[s6] The team plan") && on.contains("[s7] Lorem") && on.contains("more: s1"), "{on}");
    assert!(agent.use_("page", json!({"page": "p1", "section": "s99"})).await.unwrap_err().contains("s1 to s"));
    assert!(agent.use_("page", json!({"page": "p1", "question": "zebra"})).await.unwrap().contains("No section has these words"));
    assert_eq!((count(&seen, "/prices"), count(&seen, "/robots.txt")), (1, 1)); // one download for all of it
    agent.use_("page", json!({"page": "p1", "fresh": true})).await.unwrap();
    assert_eq!(count(&seen, "/prices"), 2);
    assert!(agent.use_("page", page("/moved")).await.unwrap().starts_with("p1 "));
    assert!(calls.lock().unwrap().is_empty()); // a page with text never needs the browser

    let app = agent.use_("page", page("/app")).await.unwrap();
    assert!(app.contains("(browser, ") && app.contains("Shown by a script."), "{app}");
    assert_eq!(calls.lock().unwrap().len(), 1);
    agent.use_("page", json!({"page": format!("{base}/prices"), "browser": true})).await.unwrap();
    assert_eq!(calls.lock().unwrap().len(), 2);

    for _ in 0..2 {
        agent.use_("page", page("/private")).await.unwrap();
    }
    assert_eq!(count(&seen, "/private"), 2); // not kept

    for (path, why) in [
        ("/secret/x", "robots.txt of 127.0.0.1"),
        ("/loop", "too many redirects"),
        ("/inside", "only http and https"),
        ("/image", "cannot read image/png"),
        ("/nothing", "answered 404"),
        ("/broken", "the browser service answered 500"),
    ] {
        let error = agent.use_("page", page(path)).await.unwrap_err();
        assert!(error.contains(why), "{path}: {error}");
    }
    assert_eq!(count(&seen, "/secret/x"), 0);
    for page in ["p999", "p-1", "nonsense", "file:///etc/passwd"] {
        assert!(agent.use_("page", json!({"page": page})).await.is_err(), "{page}");
    }
}

#[tokio::test]
async fn it_works_without_crawl4ai() {
    let (_, base) = site().await;
    for browser in [None, Some("http://127.0.0.1:9")] {
        let agent = Agent::new(rules(0), browser, LONG).await;
        assert!(agent.use_("page", json!({"page": format!("{base}/prices"), "question": "team"})).await.unwrap().contains("12 euros"));
        let error = agent.use_("page", json!({"page": format!("{base}/app")})).await.unwrap_err();
        assert!(error.contains(if browser.is_some() { "does not answer" } else { "may need a browser" }), "{error}");
    }
}

#[tokio::test]
async fn a_site_gets_time_between_requests_and_a_rest_when_it_pushes_back() {
    let (seen, base) = site().await;
    let agent = Agent::new(rules(300), None, LONG).await;
    let page = |path: &str| json!({"page": format!("{base}{path}")});
    let all = ["/prices", "/private", "/docs/a"].map(|path| agent.use_("page", page(path)));
    for result in futures(all).await {
        result.unwrap();
    }
    let times: Vec<Instant> = seen.lock().unwrap().iter().filter(|(path, _)| path != "/robots.txt").map(|(_, at)| *at).collect();
    assert!(times.len() == 3 && times.windows(2).all(|w| w[1] - w[0] >= Duration::from_millis(300)), "{times:?}");

    let error = agent.use_("page", page("/busy")).await.unwrap_err();
    assert!(error.contains("429"), "{error}");
    let before = seen.lock().unwrap().len();
    let error = agent.use_("page", page("/docs/b")).await.unwrap_err();
    assert!(error.contains("paused until 20") && error.contains("(10 min)"), "{error}");
    assert_eq!(seen.lock().unwrap().len(), before);
    assert!(agent.use_("page", page("/docs/a")).await.is_ok()); // saved ones still work

    let agent = Agent::new(rules(0), None, LONG).await;
    for _ in 0..2 {
        assert!(agent.use_("page", page("/wall")).await.unwrap_err().contains("proof of a person"));
    }
    assert!(agent.use_("page", page("/prices")).await.unwrap_err().contains("(15 min)"));
}

async fn futures<T, F: Future<Output = T>>(all: impl IntoIterator<Item = F>) -> Vec<T> {
    let mut all: Vec<_> = all.into_iter().map(|f| Some(Box::pin(f))).collect();
    let mut done: Vec<T> = Vec::new();
    std::future::poll_fn(|context| {
        for slot in &mut all {
            if let Some(work) = slot
                && let std::task::Poll::Ready(value) = work.as_mut().poll(context)
            {
                done.push(value);
                *slot = None;
            }
        }
        if all.iter().all(Option::is_none) { std::task::Poll::Ready(()) } else { std::task::Poll::Pending }
    })
    .await;
    done
}

#[tokio::test]
async fn sites_that_lead_to_each_other_do_not_block() {
    let ((_, one), (_, two)) = (site().await, site().await);
    let agent = Agent::new(rules(100), None, Duration::from_secs(5)).await;
    let page = |from: &str, to: &str| json!({"page": format!("{from}/to/{}", to.trim_start_matches("http://"))});
    let start = Instant::now();
    for result in futures([agent.use_("page", page(&one, &two)), agent.use_("page", page(&two, &one))]).await {
        assert!(result.unwrap().contains("Prices"));
    }
    assert!(start.elapsed() < Duration::from_secs(3), "{:?}", start.elapsed());
}

#[tokio::test]
async fn a_crawl_stays_inside_and_puts_the_best_first() {
    let (seen, base) = site().await;
    let agent = Agent::new(rules(0), None, LONG).await;
    let ask = json!({"url": format!("{base}/docs/"), "question": "export invoices as CSV"});
    let text = agent.use_("site", ask.clone()).await.unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].ends_with("/docs/: 5 pages read, 0 more known"), "{text}");
    assert!(lines[1].contains("/docs/export Export: How to export") && lines[2].contains("/docs/b Beta: You can export invoices as CSV."), "{text}");
    assert!(text.contains("Without these words: ") && text.contains("Skipped: 1 by robots.txt") && text.contains("Failed: /docs/gone"), "{text}");
    for path in ["/other", "/docs/hidden", "/docs/x.pdf"] {
        assert_eq!(count(&seen, path), 0, "{path}");
    }
    assert!(["/docs/", "/docs/a", "/docs/b"].iter().all(|path| count(&seen, path) == 1));
    let before = seen.lock().unwrap().len();
    assert_eq!(agent.use_("site", ask).await.unwrap(), text);
    let id = lines[1].split(' ').next().unwrap();
    assert!(agent.use_("page", json!({"page": id, "question": "CSV"})).await.unwrap().contains("How to export all invoices"));
    assert_eq!(seen.lock().unwrap().len(), before); // nothing is read twice

    let two = agent.use_("site", json!({"url": format!("{base}/docs/"), "pages": 2})).await.unwrap();
    assert!(two.contains(": 2 pages read"), "{two}");
    assert!(agent.use_("site", json!({"url": format!("{base}/secret/")})).await.unwrap_err().contains("robots.txt"));
}

#[tokio::test]
async fn a_long_crawl_answers_in_time_and_goes_on() {
    let (_, base) = site().await;
    let agent = Agent::new(rules(300), None, Duration::from_millis(700)).await;
    let ask = json!({"url": format!("{base}/docs/"), "question": "invoices"});
    let start = Instant::now();
    let first = agent.use_("site", ask.clone()).await.unwrap();
    assert!(start.elapsed() < Duration::from_secs(2) && first.contains("Repeat this call"), "{first}");
    let mut last = first;
    for _ in 0..20 {
        last = agent.use_("site", ask.clone()).await.unwrap();
        if !last.contains("Repeat this call") {
            break;
        }
    }
    assert!(last.contains(": 5 pages read"), "{last}");
}

#[tokio::test]
async fn private_addresses_and_unwanted_hosts_are_refused() {
    let (seen, base) = site().await;
    let (calls, inner) = crawl4ai().await;
    let tokens = || Some(Tokens::parse(HASH).unwrap());
    let agent = Agent::with(Fetcher::new(AGENT).unwrap(), rules(0), Some(&inner), Hosts::default(), LONG, tokens()).await;
    for url in [&base, "http://localhost/", "http://169.254.169.254/latest", "http://[::1]/"] {
        for browser in [false, true] {
            assert!(agent.use_("page", json!({"page": url, "browser": browser})).await.is_err(), "{url}");
        }
        assert!(agent.use_("site", json!({"url": url})).await.is_err(), "{url}");
    }
    let agent = Agent::with(Fetcher::allowing_private(AGENT).unwrap(), rules(0), None, Hosts::parse("example.org", ""), LONG, tokens()).await;
    assert!(agent.use_("page", json!({"page": base})).await.unwrap_err().contains("settings of this server"));
    assert!(seen.lock().unwrap().is_empty() && calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn only_a_known_token_gets_in_and_the_tools_stay_small() {
    let agent = Agent::new(rules(0), None, LONG).await;
    for token in ["", "Secret", HASH] {
        let answer = agent.client.post(format!("{}/mcp", agent.url)).bearer_auth(token).json(&json!({})).send().await.unwrap();
        assert_eq!(answer.status(), 401);
    }
    assert_eq!(agent.client.get(format!("{}/health", agent.url)).send().await.unwrap().status(), 200);
    let start = agent.send("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}})).await;
    assert_eq!(start["result"]["serverInfo"]["name"], "polecat");
    let tools = agent.send("tools/list", json!({})).await["result"]["tools"].clone();
    let names: Vec<&str> = tools.as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["page", "site"]);
    let size = tools.to_string().len();
    println!("{tools}");
    assert!(size < 1700, "every agent pays for these {size} characters in every session: {tools}");
}

#[tokio::test]
async fn other_host_names_work_with_tokens_only() {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}});
    for (tokens, expected) in [(Some(Tokens::parse(HASH).unwrap()), 200), (None, 403)] {
        let agent = Agent::with(Fetcher::new(AGENT).unwrap(), rules(0), None, Hosts::default(), LONG, tokens).await;
        let request = agent.client.post(format!("{}/mcp", agent.url)).bearer_auth(TOKEN).header("host", "polecat:8738");
        let request = request.header("accept", "application/json, text/event-stream").header("mcp-protocol-version", "2025-06-18");
        assert_eq!(request.json(&body).send().await.unwrap().status(), expected);
    }
}
