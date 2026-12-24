//! robots.txt as RFC 9309 describes it, with the common additions Crawl-delay and Sitemap.

use std::time::Duration;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Robots {
    /// Allowed or not, and the path pattern.
    rules: Vec<(bool, String)>,
    pub delay: Option<Duration>,
    pub sitemaps: Vec<String>,
}

impl Robots {
    /// What a site means when it has no rules, or when it cannot say.
    pub fn all(allowed: bool) -> Self {
        Self { rules: if allowed { vec![] } else { vec![(false, "/".into())] }, ..Default::default() }
    }

    /// The rules for `agent`, a name such as "polecat-mcp", or else those for everybody.
    pub fn parse(text: &str, agent: &str) -> Self {
        let (mut own, mut any, mut found) = (Self::default(), Self::default(), false);
        let mut sitemaps = Vec::new();
        let (mut for_own, mut for_any, mut naming) = (false, false, false);
        for line in text.trim_start_matches('\u{feff}').lines() {
            let line = line.split('#').next().unwrap_or_default();
            let Some((key, value)) = line.split_once(':') else { continue };
            let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
            if key == "user-agent" {
                if !naming {
                    (for_own, for_any) = (false, false);
                }
                naming = true;
                for_any |= value == "*";
                let is_own = product(value).eq_ignore_ascii_case(agent) && !agent.is_empty();
                for_own |= is_own;
                found |= is_own;
                continue;
            }
            if key == "sitemap" {
                sitemaps.push(value.to_string()); // belongs to no group
                continue;
            }
            naming = false;
            for (applies, group) in [(for_own, &mut own), (for_any, &mut any)] {
                if !applies {
                    continue;
                }
                match key.as_str() {
                    "allow" | "disallow" if !value.is_empty() => group.rules.push((key == "allow", same(value))),
                    "crawl-delay" => group.delay = value.parse().ok().and_then(|s: f64| Duration::try_from_secs_f64(s).ok()),
                    _ => {}
                }
            }
        }
        Self { sitemaps, ..if found { own } else { any } }
    }

    /// Whether `path`, with its query, may be read: the longest matching rule decides, and Allow wins a tie.
    pub fn allows(&self, path: &str) -> bool {
        let path = same(path);
        self.rules.iter().filter(|(_, rule)| matches(rule, &path)).max_by_key(|(allowed, rule)| (rule.len(), *allowed)).is_none_or(|(allowed, _)| *allowed)
    }
}

/// The name in front of a version or comment.
pub fn product(agent: &str) -> &str {
    let end = agent.find(|c: char| !c.is_ascii_alphanumeric() && !"-_".contains(c)).unwrap_or(agent.len());
    &agent[..end]
}

/// One way to write a path: letters, digits and -._~ plain, other bytes that were or must be encoded as %XX.
fn same(path: &str) -> String {
    let (bytes, mut out, mut i) = (path.as_bytes(), String::new(), 0);
    while i < bytes.len() {
        let hex = |at: usize| bytes.get(at).and_then(|b| (*b as char).to_digit(16));
        match (bytes[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(a), Some(b)) => {
                let byte = (a * 16 + b) as u8;
                if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                    out.push(byte as char)
                } else {
                    out += &format!("%{byte:02X}")
                }
                i += 3;
            }
            (byte, ..) => {
                if byte.is_ascii_graphic() {
                    out.push(byte as char)
                } else {
                    out += &format!("%{byte:02X}")
                }
                i += 1;
            }
        }
    }
    out
}

/// `*` stands for anything and a final `$` for the end. Never goes back further than the last `*`, so it stays quick.
fn matches(rule: &str, path: &str) -> bool {
    let (rule, whole) = rule.strip_suffix('$').map_or((rule, false), |rule| (rule, true));
    let mut parts = rule.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = path.strip_prefix(first) else { return false };
    let mut parts: Vec<&str> = parts.collect();
    let last = if whole { parts.pop() } else { None };
    for part in parts {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    match last {
        Some(last) => rest.ends_with(last),
        None => !whole || rest.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_own_group_replaces_the_general_one() {
        let text = "\u{feff}User-agent: *\nDisallow: /\n\nUser-Agent: other\nUser-agent: Polecat-MCP/1.0 # us\nDisallow: /private\nAllow: /private/open\nCrawl-delay: 2.5\nSitemap: https://x/s.xml\n";
        let own = Robots::parse(text, "polecat-mcp");
        assert!(own.allows("/a") && own.allows("/private/open/1") && !own.allows("/private/x"));
        assert_eq!((own.delay, own.sitemaps.len()), (Some(Duration::from_millis(2500)), 1));
        assert!(!Robots::parse(text, "someone").allows("/a"));
    }

    #[test]
    fn patterns_follow_the_standard() {
        let robots = Robots::parse(
            "user-agent: *\ndisallow: /*.php$\ndisallow: /a*b*c\ndisallow: /caf%C3%A9\nallow: /same\ndisallow: /same\ndisallow:\ndisallow: /end$",
            "x",
        );
        for (path, allowed) in [
            ("/x.php", false),
            ("/x.php?y", true),
            ("/a1b2c3", false),
            ("/a1c", true),
            ("/café/x", false),
            ("/same", true),
            ("/end", false),
            ("/end/x", true),
            ("/", true),
        ] {
            assert_eq!(robots.allows(path), allowed, "{path}");
        }
        assert!(Robots::all(true).allows("/") && !Robots::all(false).allows("/"));
        assert!(Robots::parse("<html>not found</html>", "x").allows("/"));
        // Would take forever if it tried every way to match.
        let slow = Robots::parse(&format!("user-agent: *\ndisallow: /{}x$", "*a".repeat(2000)), "x");
        assert!(slow.allows(&format!("/{}", "a".repeat(5000))));
    }
}
