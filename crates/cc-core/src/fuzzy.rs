//! Fuzzy ranking of projects and sessions.

use crate::{Project, Session};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

pub struct Fuzzy {
    matcher: Matcher,
    buf: Vec<char>,
}

impl Default for Fuzzy {
    fn default() -> Self {
        Self::new()
    }
}

impl Fuzzy {
    pub fn new() -> Self {
        Fuzzy { matcher: Matcher::new(Config::DEFAULT.match_paths()), buf: Vec::new() }
    }

    fn score(&mut self, pat: &Pattern, hay: &str) -> Option<u32> {
        pat.score(Utf32Str::new(hay, &mut self.buf), &mut self.matcher)
    }

    /// Indices of projects matching `query`, best first. Empty query keeps the given order
    /// and leaves out nested-only folders (they only show up when searching).
    /// The folder name counts most, then the full path, then chat titles.
    pub fn rank_projects(&mut self, projects: &[Project], query: &str) -> Vec<usize> {
        let q = query.trim();
        if q.is_empty() {
            return (0..projects.len()).filter(|&i| !projects[i].is_nested_only()).collect();
        }
        let pat = Pattern::parse(q, CaseMatching::Smart, Normalization::Smart);
        let sub = substring_pattern(q);
        let mut scored: Vec<(usize, u32)> = projects
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let name = self.score(&pat, &p.name()).map(|s| s * 3);
                let path = self.score(&pat, &p.path.to_string_lossy()).map(|s| s * 2);
                let titles = p
                    .sessions
                    .iter()
                    .chain(p.via.iter().map(|v| &v.session))
                    .take(40)
                    .filter_map(|s| self.score(&sub, s.title()))
                    .max();
                [name, path, titles].into_iter().flatten().max().map(|s| (i, s))
            })
            .collect();
        // Stable: ties keep recency order.
        scored.sort_by(|a, b| b.1.cmp(&a.1));
        scored.into_iter().map(|(i, _)| i).collect()
    }

    /// Indices of sessions matching `query` on title / prompts, best first.
    pub fn rank_sessions(&mut self, sessions: &[&Session], query: &str) -> Vec<usize> {
        let q = query.trim();
        if q.is_empty() {
            return (0..sessions.len()).collect();
        }
        let pat = substring_pattern(q);
        let mut scored: Vec<(usize, u32)> = sessions
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                [s.ai_title.as_deref(), s.first_prompt.as_deref(), s.last_prompt.as_deref()]
                    .into_iter()
                    .flatten()
                    .filter_map(|t| self.score(&pat, t))
                    .max()
                    .map(|sc| (i, sc))
            })
            .collect();
        scored.sort_by(|a, b| b.1.cmp(&a.1));
        scored.into_iter().map(|(i, _)| i).collect()
    }
}

/// Long free text fuzzy-matches nearly anything, so prose is matched word-by-word as
/// substrings (every word must appear, in any order).
fn substring_pattern(q: &str) -> Pattern {
    let words: Vec<String> = q
        .split_whitespace()
        .map(|w| if w.starts_with(['\'', '^', '!']) { w.to_string() } else { format!("'{w}") })
        .collect();
    Pattern::parse(&words.join(" "), CaseMatching::Smart, Normalization::Smart)
}
