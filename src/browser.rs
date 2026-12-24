//! Crawl4AI as the browser, for pages that build themselves with JavaScript.

use std::time::Duration;

use reqwest::{Client, StatusCode, redirect::Policy};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::Semaphore;
use url::Url;

/// An answer has the page several times, in several forms.
const MAX_BYTES: usize = 40 << 20;

pub struct Browser {
    client: Client,
    url: Url,
    token: String,
    tabs: Semaphore,
}

#[derive(Debug)]
pub struct Rendered {
    pub url: String,
    pub html: String,
    pub status: u16,
    pub headers: Map<String, Value>,
    /// Crawl4AI recognised a page that refuses programs.
    pub blocked: bool,
}

#[derive(Deserialize)]
struct Answer {
    results: Vec<One>,
}

#[derive(Deserialize)]
struct One {
    #[serde(default)]
    success: bool,
    html: Option<String>,
    error_message: Option<String>,
    status_code: Option<u16>,
    redirected_status_code: Option<u16>,
    redirected_url: Option<String>,
    response_headers: Option<Map<String, Value>>,
}

impl Browser {
    pub fn new(url: &str, token: &str, tabs: usize) -> anyhow::Result<Self> {
        let url = Url::parse(&format!("{}/crawl", url.trim_end_matches('/')))?;
        anyhow::ensure!(matches!(url.scheme(), "http" | "https"), "the address of Crawl4AI must start with http");
        let client = Client::builder().redirect(Policy::none()).no_proxy().timeout(Duration::from_secs(60)).build()?;
        Ok(Self { client, url, token: token.into(), tabs: Semaphore::new(tabs) })
    }

    /// Opens one address as `agent`, honestly: nothing here pretends to be a person.
    pub async fn open(&self, page: &Url, agent: &str) -> Result<Rendered, String> {
        let _tab = self.tabs.acquire().await.map_err(|_| "stopping")?;
        let body = json!({
            "urls": [page.as_str()],
            "browser_config": {"type": "BrowserConfig", "params": {"headless": true, "text_mode": true, "user_agent": agent}},
            "crawler_config": {"type": "CrawlerRunConfig", "params": {
                "cache_mode": "bypass", "wait_until": "load", "page_timeout": 30000, "delay_before_return_html": 1.5, "max_retries": 0
            }},
        });
        let mut request = self.client.post(self.url.clone()).json(&body);
        if !self.token.is_empty() {
            request = request.bearer_auth(&self.token);
        }
        let failed = |error: reqwest::Error| {
            tracing::warn!("Crawl4AI: {error:#}");
            if error.is_timeout() { "the browser took too long".to_string() } else { "the browser service does not answer".into() }
        };
        let mut response = request.send().await.map_err(failed)?;
        match response.status() {
            StatusCode::OK => {}
            StatusCode::BAD_REQUEST => return Err("the browser service refused the address".into()),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                tracing::warn!("Crawl4AI does not accept the token");
                return Err("the browser service does not accept this server".into());
            }
            status => return Err(format!("the browser service answered {}", status.as_u16())),
        }
        let mut bytes = Vec::new();
        while let Some(part) = response.chunk().await.map_err(failed)? {
            if bytes.len() + part.len() > MAX_BYTES {
                return Err("the page is too large".into());
            }
            bytes.extend_from_slice(&part);
        }
        let answer: Answer = serde_json::from_slice(&bytes).map_err(|error| {
            tracing::warn!("Crawl4AI: {error}");
            "the browser service gave an unusable answer"
        })?;
        let one = answer.results.into_iter().next().ok_or("the browser service gave no page")?;
        let status = one.redirected_status_code.or(one.status_code).unwrap_or(if one.success { 200 } else { 0 });
        let why = one.error_message.unwrap_or_default();
        let blocked = why.to_ascii_lowercase().contains("blocked by");
        if !one.success && !blocked && status < 400 {
            tracing::warn!("Crawl4AI: {}", crate::shorten(&why, 300));
            return Err("the browser could not open the page".into());
        }
        Ok(Rendered {
            url: one.redirected_url.unwrap_or_else(|| page.to_string()),
            html: one.html.unwrap_or_default(),
            status,
            headers: one.response_headers.unwrap_or_default(),
            blocked,
        })
    }
}
