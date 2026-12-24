//! When a site may be asked again: one request at a time, a pause after each, longer ones when the site pushes back.

use std::{
    collections::{HashMap, VecDeque},
    fmt,
    hash::{BuildHasher, RandomState},
    sync::{Arc, Mutex},
    time::Duration,
};

use tokio::{
    sync::{OwnedMutexGuard, OwnedSemaphorePermit, Semaphore},
    time::Instant,
};

use crate::{date, now};

const HOUR: Duration = Duration::from_secs(3600);
const DAY: Duration = Duration::from_secs(86_400);

#[derive(Clone, Copy, Debug)]
pub struct Rules {
    /// Least time between two requests to one host.
    pub delay: Duration,
    /// The most that a site can stretch it to.
    pub delay_max: Duration,
    /// How long a host is left alone after signs of blocking.
    pub pause: Duration,
    /// Requests to one host in 24 hours.
    pub host_day: usize,
    /// Requests to all hosts in an hour.
    pub hour: usize,
    /// Requests at the same moment, to different hosts.
    pub fetches: usize,
}

/// What the answer of a site says about the pace.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Signal {
    Fine,
    /// "Too many requests" or "unavailable", with the wait it asks for.
    Slower(Option<Duration>),
    /// A refusal that looks like protection against programs.
    Blocked,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Wait {
    /// The site needs a rest, until this time.
    Paused { host: String, until: i64 },
    /// Others are waiting for the same site.
    Busy { host: String },
    /// A limit of this server.
    Limit(String),
}

impl fmt::Display for Wait {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Paused { host, until } => {
                let minutes = (until - now()).max(0) / 60 + 1;
                write!(f, "{host} pushed back; paused until {} UTC ({minutes} min). Use other sources meanwhile", date(*until))
            }
            Self::Busy { host } => write!(f, "{host} has other requests in line; try again in a minute"),
            Self::Limit(text) => f.write_str(text),
        }
    }
}

struct State {
    next: Instant,
    delay: Duration,
    paused: Option<Instant>,
    strikes: u8,
    day: VecDeque<Instant>,
}

#[derive(Clone)]
struct Host {
    line: Arc<tokio::sync::Mutex<()>>,
    state: Arc<Mutex<State>>,
}

pub struct Pace {
    rules: Rules,
    hosts: Mutex<HashMap<String, Host>>,
    hour: Mutex<VecDeque<Instant>>,
    fetches: Arc<Semaphore>,
    random: RandomState,
}

/// The right to send one request to a host. The pause starts when it is dropped.
pub struct Turn {
    name: String,
    state: Arc<Mutex<State>>,
    rules: Rules,
    jitter: f64,
    floor: Duration,
    _line: OwnedMutexGuard<()>,
    _fetch: OwnedSemaphorePermit,
}

fn recent(times: &mut VecDeque<Instant>, span: Duration) -> usize {
    while times.front().is_some_and(|at| at.elapsed() >= span) {
        times.pop_front();
    }
    times.len()
}

impl Pace {
    pub fn new(rules: Rules) -> Self {
        let fetches = Arc::new(Semaphore::new(rules.fetches));
        Self { rules, hosts: Mutex::default(), hour: Mutex::default(), fetches, random: RandomState::new() }
    }

    fn host(&self, name: &str) -> Host {
        let mut hosts = self.hosts.lock().unwrap();
        if hosts.len() > 4096 {
            hosts.retain(|_, host| {
                let mut state = host.state.lock().unwrap();
                recent(&mut state.day, DAY) > 0 || Arc::strong_count(&host.line) > 1
            });
        }
        let fresh = || State { next: Instant::now(), delay: self.rules.delay, paused: None, strikes: 0, day: VecDeque::new() };
        hosts.entry(name.into()).or_insert_with(|| Host { line: Arc::default(), state: Arc::new(Mutex::new(fresh())) }).clone()
    }

    /// Waits until the host may be asked, at most `patience`.
    pub async fn turn(&self, name: &str, patience: Duration) -> Result<Turn, Wait> {
        let host = self.host(name);
        let busy = || Wait::Busy { host: name.into() };
        let deadline = Instant::now() + patience;
        let start = |paused_only: bool| {
            let state = host.state.lock().unwrap();
            if let Some(end) = state.paused.filter(|end| *end > deadline) {
                return Err(Wait::Paused { host: name.into(), until: now() + (end - Instant::now()).as_secs() as i64 });
            }
            let start = state.next.max(state.paused.unwrap_or(state.next));
            if start > deadline && !paused_only { Err(busy()) } else { Ok(start) }
        };
        start(true)?; // no need to stand in line for a host that is paused
        let line = tokio::time::timeout_at(deadline, host.line.clone().lock_owned()).await.map_err(|_| busy())?;
        tokio::time::sleep_until(start(false)?).await;
        let fetch = tokio::time::timeout_at(deadline, self.fetches.clone().acquire_owned()).await.map_err(|_| busy())?.expect("never closed");
        {
            let (mut hour, mut state) = (self.hour.lock().unwrap(), host.state.lock().unwrap());
            if recent(&mut hour, HOUR) >= self.rules.hour {
                return Err(Wait::Limit(format!("limit reached: {} requests an hour", self.rules.hour)));
            }
            if recent(&mut state.day, DAY) >= self.rules.host_day {
                return Err(Wait::Limit(format!("limit reached: {} requests a day to {name}", self.rules.host_day)));
            }
            hour.push_back(Instant::now());
            state.day.push_back(Instant::now());
        }
        // Up to a quarter longer, never shorter.
        let jitter = 1.0 + (self.random.hash_one(Instant::now()) % 1000) as f64 / 4000.0;
        Ok(Turn { name: name.into(), state: host.state, rules: self.rules, jitter, floor: Duration::ZERO, _line: line, _fetch: fetch })
    }
}

impl Turn {
    pub fn host(&self) -> &str {
        &self.name
    }

    /// The pause that the site asks for in its robots.txt.
    pub fn at_least(&mut self, delay: Duration) {
        self.floor = delay.min(self.rules.delay_max);
    }

    pub fn report(&self, signal: Signal) {
        let (mut state, rules) = (self.state.lock().unwrap(), &self.rules);
        let mut rest = None;
        match signal {
            Signal::Fine => {
                state.strikes = 0;
                state.delay = state.delay.mul_f64(0.75).max(rules.delay);
                return;
            }
            Signal::Slower(wait) => {
                state.delay = (state.delay * 2).clamp(Duration::from_secs(1), rules.delay_max.max(rules.delay));
                rest = wait.map(|wait| wait.min(DAY));
            }
            Signal::Blocked => {}
        }
        state.strikes += 1;
        if state.strikes >= 2 {
            state.strikes = 0;
            rest = Some(rest.unwrap_or_default().max(rules.pause));
        }
        if let Some(rest) = rest {
            state.paused = Some(Instant::now() + rest);
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut state = self.state.lock().unwrap();
        state.next = Instant::now() + state.delay.max(self.floor).mul_f64(self.jitter);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: fn(u64) -> Duration = Duration::from_secs;

    fn pace() -> Pace {
        Pace::new(Rules { delay: S(2), delay_max: S(30), pause: S(900), host_day: 5, hour: 7, fetches: 2 })
    }

    #[tokio::test(start_paused = true)]
    async fn one_host_waits_and_another_does_not() {
        let (pace, start) = (pace(), Instant::now());
        drop(pace.turn("a", S(60)).await.unwrap());
        drop(pace.turn("b", S(60)).await.unwrap());
        assert_eq!(start.elapsed(), S(0));
        let mut turn = pace.turn("a", S(60)).await.unwrap();
        assert!(start.elapsed() >= S(2) && start.elapsed() <= S(3), "{:?}", start.elapsed());
        turn.at_least(S(100)); // Crawl-delay, but not without end
        assert_eq!(pace.turn("a", S(1)).await.err(), Some(Wait::Busy { host: "a".into() })); // one at a time
        drop(turn);
        let start = Instant::now();
        drop(pace.turn("a", S(60)).await.unwrap());
        assert!(start.elapsed() >= S(30) && start.elapsed() <= S(38), "{:?}", start.elapsed());
    }

    #[tokio::test(start_paused = true)]
    async fn a_site_that_pushes_back_gets_a_rest() {
        let pace = pace();
        pace.turn("a", S(60)).await.unwrap().report(Signal::Slower(Some(S(120))));
        assert!(matches!(pace.turn("a", S(60)).await, Err(Wait::Paused { .. })));
        let start = Instant::now();
        pace.turn("a", S(200)).await.unwrap().report(Signal::Fine); // patient enough
        assert!(start.elapsed() >= S(119));
        pace.turn("a", S(60)).await.unwrap().report(Signal::Blocked); // one refusal can be about one page
        pace.turn("a", S(60)).await.unwrap().report(Signal::Blocked);
        let refused = pace.turn("a", S(60)).await.err().unwrap();
        assert!(refused.to_string().contains("(15 min)") || refused.to_string().contains("(16 min)"), "{refused}");
    }

    #[tokio::test(start_paused = true)]
    async fn limits_hold_and_end() {
        let pace = pace();
        for _ in 0..5 {
            drop(pace.turn("a", S(60)).await.unwrap());
        }
        assert!(pace.turn("a", S(60)).await.err().unwrap().to_string().contains("5 requests a day to a"));
        drop(pace.turn("b", S(60)).await.unwrap());
        drop(pace.turn("c", S(60)).await.unwrap());
        assert!(pace.turn("d", S(60)).await.err().unwrap().to_string().contains("7 requests an hour"));
        tokio::time::advance(S(3600)).await;
        drop(pace.turn("d", S(60)).await.unwrap());
        assert!(pace.turn("a", S(60)).await.is_err());
        tokio::time::advance(S(86_400)).await;
        drop(pace.turn("a", S(60)).await.unwrap());
    }
}
