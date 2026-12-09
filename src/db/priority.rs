//! `Debconf::Priority` — low/medium/high/critical = 0-3.

use super::config;

fn priorities() -> [(&'static str, i32); 4] {
    [("low", 0), ("medium", 1), ("high", 2), ("critical", 3)]
}

/// `priority` config value → numeric level; unknown → None (perl: not
/// in %priorities → `high_enough` returns 1).
pub fn level(p: &str) -> Option<i32> {
    priorities().iter().find(|(k, _)| *k == p).map(|(_, v)| *v)
}

/// `Debconf::Priority::priority` — the numeric priority of a name.
/// Question::priority returns the CONFIG STRING though; keep both.
pub fn map(name: &str) -> String {
    // Question stores priority as the config string; Debconf::Priority
    // only ranks. Return canonical lowercase.
    name.to_ascii_lowercase()
}

/// `high_enough($priority)` — 1 if priority unknown or >= config level.
pub fn high_enough(priority: &str) -> bool {
    match level(priority) {
        None => true,
        Some(p) => {
            let cfg = config::priority_value();
            match level(&cfg) {
                Some(c) => p >= c,
                None => true, // config priority unknown → not in hash → 1
            }
        }
    }
}

/// `priority_valid`.
pub fn valid(priority: &str) -> bool {
    level(priority).is_some()
}

/// `priority_list` — sorted by level.
pub fn list() -> Vec<&'static str> {
    vec!["low", "medium", "high", "critical"]
}
