use std::{
    io::IsTerminal,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, ensure};
use clap::{ArgAction, Parser, value_parser};
use polecat_mcp::{
    browser::Browser,
    fetch::Fetcher,
    pace::{Pace, Rules},
    server::{Inner, Polecat, Shape, Tokens, router},
    site::Jobs,
    store::Store,
    web::{Hosts, Web},
};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

/// Reads web pages for AI agents over MCP. Every option can also be set with its environment variable.
#[derive(Parser)]
#[command(version)]
struct Options {
    /// Where to listen; the tools are at /mcp
    #[arg(long, env = "POLECAT_LISTEN", default_value = "127.0.0.1:8738")]
    listen: SocketAddr,

    /// The token that callers must send, at least 16 characters
    #[arg(long, env = "POLECAT_TOKEN", hide_env_values = true, default_value = "", hide_default_value = true)]
    token: String,
    /// For several callers: a file with one name:sha256-of-token per line
    #[arg(long, env = "POLECAT_TOKENS", default_value = "", hide_default_value = true)]
    tokens: String,
    /// No token: everybody who reaches the port may use it, on this host only
    #[arg(long, env = "POLECAT_OPEN")]
    open: bool,

    /// Crawl4AI, such as http://crawl4ai:11235. Without it, pages that need a browser stay empty
    #[arg(long, env = "POLECAT_CRAWL4AI", default_value = "", hide_default_value = true)]
    crawl4ai: String,
    /// The token of Crawl4AI
    #[arg(long, env = "POLECAT_CRAWL4AI_TOKEN", hide_env_values = true, default_value = "", hide_default_value = true)]
    crawl4ai_token: String,
    /// Pages open in the browser at the same moment
    #[arg(long, env = "POLECAT_BROWSERS", default_value_t = 4, value_parser = value_parser!(u8).range(1..=64))]
    browsers: u8,

    /// Least seconds between two requests to one site
    #[arg(long, env = "POLECAT_HOST_DELAY", default_value_t = 2.0, value_parser = seconds)]
    host_delay: f64,
    /// The most seconds that a site can stretch it to
    #[arg(long, env = "POLECAT_HOST_DELAY_MAX", default_value_t = 30.0, value_parser = seconds)]
    host_delay_max: f64,
    /// Minutes that a site is left alone after signs of blocking
    #[arg(long, env = "POLECAT_HOST_PAUSE", default_value_t = 15, value_parser = value_parser!(u32).range(1..=1440))]
    host_pause: u32,
    /// Requests a day to one site
    #[arg(long, env = "POLECAT_HOST_DAY", default_value_t = 200, value_parser = value_parser!(u32).range(1..=100_000))]
    host_day: u32,
    /// Requests an hour to all sites
    #[arg(long, env = "POLECAT_HOUR", default_value_t = 600, value_parser = value_parser!(u32).range(1..=1_000_000))]
    hour: u32,
    /// Requests at the same moment, to different sites
    #[arg(long, env = "POLECAT_FETCHES", default_value_t = 16, value_parser = value_parser!(u8).range(1..))]
    fetches: u8,
    /// Follow robots.txt. Turn it off only for sites that are yours
    #[arg(long, env = "POLECAT_ROBOTS", default_value_t = true, action = ArgAction::Set)]
    robots: bool,
    /// How this server introduces itself to sites. Empty: its name, version and home page
    #[arg(long, env = "POLECAT_USER_AGENT", default_value = "", hide_default_value = true)]
    user_agent: String,
    /// Only these sites and their subdomains, such as example.org,example.com. Empty: all
    #[arg(long, env = "POLECAT_ALLOW_HOSTS", default_value = "", hide_default_value = true)]
    allow_hosts: String,
    /// Never these sites
    #[arg(long, env = "POLECAT_DENY_HOSTS", default_value = "", hide_default_value = true)]
    deny_hosts: String,

    /// Sections that page shows
    #[arg(long, env = "POLECAT_PASSAGES", default_value_t = 4, value_parser = value_parser!(u8).range(1..=20))]
    passages: u8,
    /// Pages that site reads unless the caller says otherwise
    #[arg(long, env = "POLECAT_PAGES", default_value_t = 10, value_parser = value_parser!(u32).range(1..=1000))]
    pages: u32,
    /// The most pages that a caller can ask for
    #[arg(long, env = "POLECAT_PAGES_MAX", default_value_t = 50, value_parser = value_parser!(u32).range(1..=1000))]
    pages_max: u32,
    /// Seconds until a caller gets an answer, even if a crawl goes on
    #[arg(long, env = "POLECAT_ANSWER_SECONDS", default_value_t = 45, value_parser = value_parser!(u32).range(1..=600))]
    answer_seconds: u32,

    /// Hours that the text of a page is kept in memory, at most a week. 0: not at all
    #[arg(long, env = "POLECAT_CACHE_HOURS", default_value_t = 24, value_parser = value_parser!(i64).range(0..=168))]
    cache_hours: i64,
    /// Memory for it, in MB
    #[arg(long, env = "POLECAT_CACHE_MB", default_value_t = 64, value_parser = value_parser!(u32).range(1..=4096))]
    cache_mb: u32,

    /// What to log: error, warn, info or debug
    #[arg(long, env = "POLECAT_LOG", default_value = "warn,polecat_mcp=info")]
    log: String,
    /// Ask the server that runs with these settings whether it is well, then stop. For health checks of containers
    #[arg(long)]
    health: bool,
}

fn seconds(text: &str) -> Result<f64, String> {
    text.parse().ok().filter(|s| (0.0..=3600.0).contains(s)).ok_or_else(|| "give 0 to 3600 seconds".into())
}

/// Exits with an error unless the running server answers.
async fn health(mut address: SocketAddr) -> anyhow::Result<()> {
    if address.ip().is_unspecified() {
        address.set_ip(if address.is_ipv4() { Ipv4Addr::LOCALHOST.into() } else { Ipv6Addr::LOCALHOST.into() });
    }
    let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(3)).build()?;
    client.get(format!("http://{address}/health")).send().await?.error_for_status()?;
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let options = Options::parse();
    if options.health {
        return health(options.listen).await;
    }
    let filter = tracing_subscriber::EnvFilter::try_new(&options.log).context("the log setting is not valid")?;
    tracing_subscriber::fmt().with_writer(std::io::stderr).with_ansi(std::io::stderr().is_terminal()).with_env_filter(filter).init();

    let mut tokens = Tokens::default();
    if !options.tokens.is_empty() {
        tokens = Tokens::parse(&read(&options.tokens)?)?;
    }
    if !options.token.is_empty() {
        tokens = tokens.with("default", &options.token)?;
    }
    if options.open {
        ensure!(tokens.is_empty(), "choose a token or --open, not both");
        ensure!(options.listen.ip().is_loopback(), "--open works only on a loopback address; set POLECAT_TOKEN instead");
    } else {
        ensure!(!tokens.is_empty(), "set POLECAT_TOKEN, or POLECAT_TOKENS for several callers, or use --open on this host only");
    }
    let browser = if options.crawl4ai.is_empty() {
        warn!("no Crawl4AI: pages that need a browser stay empty");
        None
    } else {
        Some(Browser::new(&options.crawl4ai, &options.crawl4ai_token, options.browsers.into()).context("the address of Crawl4AI is not valid")?)
    };
    let own = concat!("polecat-mcp/", env!("CARGO_PKG_VERSION"), " (+", env!("CARGO_PKG_REPOSITORY"), ")");
    let agent = if options.user_agent.is_empty() { own } else { &options.user_agent };
    let pace = Pace::new(Rules {
        delay: Duration::from_secs_f64(options.host_delay),
        delay_max: Duration::from_secs_f64(options.host_delay_max),
        pause: Duration::from_secs(u64::from(options.host_pause) * 60),
        host_day: options.host_day as usize,
        hour: options.hour as usize,
        fetches: options.fetches.into(),
    });
    let store = Store::new(options.cache_hours * 3600, (options.cache_mb as usize) << 20);
    let hosts = Hosts::parse(&options.allow_hosts, &options.deny_hosts);
    let web = Web::new(Fetcher::new(agent).context("the user agent is not valid")?, browser, pace, store, hosts, options.robots);
    let polecat = Polecat(Arc::new(Inner {
        shape: Shape {
            passages: options.passages.into(),
            pages: options.pages.min(options.pages_max) as usize,
            pages_max: options.pages_max as usize,
            patience: Duration::from_secs(options.answer_seconds.into()),
        },
        web: Arc::new(web),
        jobs: Jobs::default(),
    }));
    let stop = CancellationToken::new();
    let app = router(polecat, (!options.open).then_some(tokens), stop.child_token());
    let listener = TcpListener::bind(options.listen).await?;
    info!("listening on http://{}/mcp", listener.local_addr()?);
    let mut term = signal(SignalKind::terminate())?;
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            tokio::select! { _ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
            stop.cancel();
        })
        .await?;
    Ok(())
}

fn read(path: &str) -> anyhow::Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("cannot read {path}"))
}
