//! Pages that were read lately, in memory only: ids for addresses, and text until it is old or space runs out.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
};

use crate::page::Page;

/// Addresses keep their id for a long time, but not forever.
const IDS: usize = 50_000;

#[derive(Default)]
struct Inside {
    last: u64,
    urls: BTreeMap<u64, String>,
    ids: HashMap<String, u64>,
    pages: HashMap<String, (Arc<Page>, usize)>,
    bytes: usize,
}

pub struct Store {
    seconds: i64,
    most: usize,
    inside: Mutex<Inside>,
}

impl Inside {
    fn remove(&mut self, url: &str) {
        if let Some((_, size)) = self.pages.remove(url) {
            self.bytes -= size;
        }
    }
}

impl Store {
    pub fn new(seconds: i64, most: usize) -> Self {
        Self { seconds, most, inside: Mutex::default() }
    }

    pub fn id(&self, url: &str) -> u64 {
        let mut inside = self.inside.lock().unwrap();
        if let Some(id) = inside.ids.get(url) {
            return *id;
        }
        inside.last += 1;
        let id = inside.last;
        inside.urls.insert(id, url.into());
        inside.ids.insert(url.into(), id);
        if inside.urls.len() > IDS
            && let Some((_, old)) = inside.urls.pop_first()
        {
            inside.ids.remove(&old);
        }
        id
    }

    pub fn url(&self, id: u64) -> Option<String> {
        self.inside.lock().unwrap().urls.get(&id).cloned()
    }

    pub fn page(&self, url: &str, now: i64) -> Option<Arc<Page>> {
        let inside = self.inside.lock().unwrap();
        inside.pages.get(url).filter(|(page, _)| now - page.at < self.seconds.min(page.keep)).map(|(page, _)| page.clone())
    }

    /// Under the address that was asked and the one that answered.
    pub fn save(&self, asked: &str, page: &Arc<Page>, now: i64) {
        let mut inside = self.inside.lock().unwrap();
        for url in [asked, &page.url] {
            inside.remove(url); // an older copy, also when the new one may not be kept
        }
        if page.keep.min(self.seconds) == 0 {
            return;
        }
        let size = page.size();
        let old: Vec<String> = inside.pages.iter().filter(|(_, (page, _))| now - page.at >= self.seconds.min(page.keep)).map(|(url, _)| url.clone()).collect();
        old.iter().for_each(|url| inside.remove(url));
        for url in [asked, &page.url] {
            if !inside.pages.contains_key(url) {
                inside.pages.insert(url.into(), (page.clone(), size));
                inside.bytes += size;
            }
        }
        while inside.bytes > self.most {
            let Some(oldest) = inside.pages.iter().min_by_key(|(_, (page, _))| page.at).map(|(url, _)| url.clone()) else { break };
            inside.remove(&oldest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(url: &str, at: i64, keep: i64) -> Arc<Page> {
        Arc::new(Page { url: url.into(), text: "x".repeat(1000), at, keep, ..Default::default() })
    }

    #[test]
    fn pages_leave_when_old_or_when_space_runs_out() {
        let store = Store::new(100, 5000);
        store.save("a", &page("a2", 0, i64::MAX), 0);
        assert!(store.page("a", 99).is_some() && store.page("a2", 99).is_some() && store.page("a", 100).is_none());
        for at in 1..=10 {
            store.save(&at.to_string(), &page(&at.to_string(), at, i64::MAX), at);
        }
        assert!(store.page("a", 10).is_none() && store.page("10", 10).is_some());
        assert!(store.inside.lock().unwrap().bytes <= 5000);
        store.save("10", &page("10", 11, 0), 11); // the site now says no
        assert!(store.page("10", 11).is_none());
        store.save("b", &page("b", 20, 5), 20);
        assert!(store.page("b", 24).is_some() && store.page("b", 25).is_none());
        assert_eq!((store.id("a"), store.id("b"), store.id("a"), store.url(2)), (1, 2, 1, Some("b".into())));
    }
}
