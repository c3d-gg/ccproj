//! Index of Claude Code projects and sessions, built from `~/.claude/projects/*/*.jsonl`.
//!
//! Session files can be hundreds of MB, so only the head (cwd, branch, first prompt) and
//! the tail (title, last prompt, last activity) of each file are read. Results are cached
//! per file keyed on (size, mtime) so repeat runs only touch files that changed.

mod cache;
mod nested;
mod scan;

pub mod fuzzy;
pub mod launch;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub file: PathBuf,
    pub cwd: Option<String>,
    pub git_branch: Option<String>,
    /// Claude's generated title for the chat.
    pub ai_title: Option<String>,
    pub first_prompt: Option<String>,
    pub last_prompt: Option<String>,
    pub started: Option<DateTime<Utc>>,
    pub last_active: DateTime<Utc>,
    pub size: u64,
}

impl Session {
    /// Best human label: AI title, else first prompt, else last prompt.
    pub fn title(&self) -> &str {
        self.ai_title
            .as_deref()
            .or(self.first_prompt.as_deref())
            .or(self.last_prompt.as_deref())
            .unwrap_or("(untitled)")
    }

    /// A session with nothing typed into it (e.g. opened and closed straight away).
    pub fn is_empty(&self) -> bool {
        self.ai_title.is_none() && self.first_prompt.is_none() && self.last_prompt.is_none()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Project {
    /// Folder name under ~/.claude/projects.
    pub key: String,
    /// Real working directory, taken from the session records.
    pub path: PathBuf,
    /// False when `path` was guessed from the lossy folder name.
    pub path_known: bool,
    pub exists: bool,
    pub temp: bool,
    /// Newest first.
    pub sessions: Vec<Session>,
    /// Chats started in a parent folder (e.g. `dev`) that worked in this one. Newest first.
    pub via: Vec<Via>,
    /// Set for folders found inside a container project that have no chats of their own.
    pub nested_in: Option<PathBuf>,
    pub last_active: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Via {
    pub session: Session,
    /// The folder the chat was started in (where `claude --resume` has to run).
    pub from: PathBuf,
    /// How often the chat mentions paths in this project.
    pub hits: u32,
}

/// One row in a project's chat list: its own chat, or one started in a parent folder.
#[derive(Debug, Clone, Copy)]
pub struct Chat<'a> {
    pub session: &'a Session,
    /// Where to resume it.
    pub dir: &'a Path,
    /// Parent folder the chat belongs to, for "via" chats.
    pub via: Option<&'a Path>,
}

impl Chat<'_> {
    pub fn via_name(&self) -> Option<String> {
        self.via.map(|p| p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().into_owned())
    }
}

impl Project {
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.to_string_lossy().into_owned())
    }

    pub fn latest(&self) -> Option<&Session> {
        self.sessions.first()
    }

    /// Own chats and "via" chats, newest first.
    pub fn chats(&self) -> Vec<Chat<'_>> {
        let mut v: Vec<Chat> = self
            .sessions
            .iter()
            .map(|s| Chat { session: s, dir: &self.path, via: None })
            .chain(self.via.iter().map(|v| Chat { session: &v.session, dir: &v.from, via: Some(&v.from) }))
            .collect();
        v.sort_by(|a, b| b.session.last_active.cmp(&a.session.last_active));
        v
    }

    /// A folder found inside `dev`/`Documents` with no chats of its own.
    pub fn is_nested_only(&self) -> bool {
        self.nested_in.is_some() && self.sessions.is_empty()
    }

    /// What Enter does on the project: resume the newest chat (wherever it lives), else
    /// start one in the folder.
    pub fn default_launch(&self) -> (&Path, launch::Action) {
        match self.chats().first() {
            Some(c) => (c.dir, launch::Action::Resume(c.session.id.clone())),
            None => (&self.path, launch::Action::New),
        }
    }

    /// Where to run and what: `chat` is the selected chat, if any.
    pub fn launch_target(&self, chat: Option<Chat<'_>>, kind: launch::Kind) -> (PathBuf, launch::Action) {
        match kind {
            launch::Kind::New => (self.path.clone(), launch::Action::New),
            launch::Kind::Cd => (self.path.clone(), launch::Action::Cd),
            launch::Kind::Resume => match chat {
                Some(c) => (c.dir.to_path_buf(), launch::Action::Resume(c.session.id.clone())),
                None => {
                    let (d, a) = self.default_launch();
                    (d.to_path_buf(), a)
                }
            },
        }
    }

    pub fn parent_name(&self) -> Option<String> {
        self.nested_in.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned())
    }

    pub fn total_size(&self) -> u64 {
        self.sessions.iter().map(|s| s.size).sum()
    }
}

#[derive(Debug, Clone, Default)]
pub struct LoadOptions {
    /// Include temp/scratchpad projects and empty sessions.
    pub all: bool,
}

pub fn claude_projects_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("CLAUDE_CONFIG_DIR") {
        return PathBuf::from(dir).join("projects");
    }
    default_projects_dir()
}

pub(crate) fn default_projects_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_default().join(".claude").join("projects")
}

/// Scan everything and return projects, most recently active first.
pub fn load(opts: &LoadOptions) -> anyhow::Result<Vec<Project>> {
    load_from(&claude_projects_dir(), opts)
}

pub fn load_from(root: &Path, opts: &LoadOptions) -> anyhow::Result<Vec<Project>> {
    let mut cache = cache::Cache::load(root);
    let mut projects = scan::scan(root, &mut cache)?;
    nested::attach(&mut projects, &mut cache);
    cache.save();

    if !opts.all {
        projects.retain(|p| !p.temp);
        for p in &mut projects {
            p.sessions.retain(|s| !s.is_empty());
            p.via.retain(|v| !v.session.is_empty());
        }
        projects.retain(|p| !p.sessions.is_empty() || p.nested_in.is_some() || !p.via.is_empty());
    }
    for p in &mut projects {
        if let Some(c) = p.chats().first() {
            p.last_active = p.last_active.max(c.session.last_active);
        }
    }
    projects.sort_by(|a, b| b.last_active.cmp(&a.last_active));
    Ok(projects)
}

/// "3m", "5h", "2d", "6w", "1y".
pub fn ago(t: DateTime<Utc>) -> String {
    let secs = (Utc::now() - t).num_seconds().max(0);
    match secs {
        s if s < 60 => "now".into(),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86_400 => format!("{}h", s / 3600),
        s if s < 86_400 * 14 => format!("{}d", s / 86_400),
        s if s < 86_400 * 365 => format!("{}w", s / (86_400 * 7)),
        s => format!("{}y", s / (86_400 * 365)),
    }
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "K", "M", "G"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes}B")
    } else {
        format!("{v:.1}{}", UNITS[i])
    }
}

/// Ctrl+Backspace: drop trailing spaces, then the last word.
pub fn delete_word(s: &mut String) {
    let trimmed = s.trim_end().len();
    s.truncate(trimmed);
    let cut = s
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace() || matches!(c, '/' | '\\' | '-' | '_' | '.'))
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    s.truncate(cut);
}

/// Collapse whitespace and cut to `max` chars with an ellipsis.
pub fn one_line(s: &str, max: usize) -> String {
    let flat: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        flat
    } else {
        let mut out: String = flat.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn deletes_words() {
        let mut s = String::from("tile mmo  ");
        super::delete_word(&mut s);
        assert_eq!(s, "tile ");
        super::delete_word(&mut s);
        assert_eq!(s, "");
        let mut s = String::from("dev/tile-forge");
        super::delete_word(&mut s);
        assert_eq!(s, "dev/tile-");
    }
}
