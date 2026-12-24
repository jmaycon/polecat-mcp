//! Reads web pages for AI agents: only the parts that matter, at a pace that sites accept.

pub mod browser;
pub mod fetch;
pub mod pace;
pub mod page;
pub mod rank;
pub mod robots;
pub mod server;
pub mod site;
pub mod store;
pub mod web;

use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since 1970.
pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// 2026-12-24 14:02, in UTC.
pub fn date(at: i64) -> String {
    // Days to a calendar date, after Howard Hinnant's civil_from_days.
    let z = at.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let (year, day) = (yoe + era * 400 + i64::from(month <= 2), doy - (153 * mp + 2) / 5 + 1);
    let minute = at.rem_euclid(86_400) / 60;
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}", minute / 60, minute % 60)
}

/// Cut to at most `max` characters, at a word where possible.
pub fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    let end = cut.rfind(' ').filter(|&i| i > cut.len() / 2).unwrap_or(cut.len());
    format!("{}…", cut[..end].trim_end())
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates_are_right() {
        for (at, text) in [(0, "1970-01-01 00:00"), (951_782_400, "2000-02-29 00:00"), (1_798_761_599, "2026-12-31 23:59")] {
            assert_eq!(super::date(at), text);
        }
    }
}
