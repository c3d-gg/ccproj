use crate::cache::{Cache, Stamp};
use crate::{one_line, Project, Session};
use chrono::{DateTime, Utc};
use rayon::prelude::*;
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Stop reading the head after this many bytes / lines.
const HEAD_BYTES: u64 = 8 * 1024 * 1024;
const HEAD_LINES: usize = 3000;
/// How much of the end of the file to read for title / last activity.
const TAIL_BYTES: u64 = 2 * 1024 * 1024;
/// Lines longer than this are image/tool dumps; never JSON-parse them.
const MAX_PARSE_LINE: usize = 1024 * 1024;

pub(crate) fn scan(root: &Path, cache: &mut Cache) -> anyhow::Result<Vec<Project>> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root)?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.path())
        .collect();
    dirs.sort();

    // (project dir index, file path, stamp)
    let mut files: Vec<(usize, PathBuf, Stamp)> = Vec::new();
    for (i, dir) in dirs.iter().enumerate() {
        let Ok(rd) = std::fs::read_dir(dir) else { continue };
        for e in rd.filter_map(|e| e.ok()) {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("jsonl") {
                continue;
            }
            let Ok(meta) = e.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            files.push((i, p, Stamp::of(&meta)));
        }
    }

    let cached: &Cache = cache;
    let sessions: Vec<(usize, Stamp, Session)> = files
        .into_par_iter()
        .filter_map(|(i, path, stamp)| {
            let s = match cached.get(&path, stamp) {
                Some(s) => s.clone(),
                None => parse_session(&path, stamp).ok()?,
            };
            Some((i, stamp, s))
        })
        .collect();

    let mut per_dir: Vec<Vec<Session>> = vec![Vec::new(); dirs.len()];
    for (i, stamp, s) in sessions {
        cache.put(&s.file.clone(), stamp, s.clone());
        per_dir[i].push(s);
    }

    let projects = dirs
        .into_iter()
        .zip(per_dir)
        .map(|(dir, mut sessions)| {
            sessions.sort_by(|a, b| b.last_active.cmp(&a.last_active));
            let key = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let known = sessions.iter().find_map(|s| s.cwd.clone());
            let path_known = known.is_some();
            let path = PathBuf::from(known.unwrap_or_else(|| decode_key(&key)));
            let last_active = sessions
                .first()
                .map(|s| s.last_active)
                .or_else(|| mtime(&dir))
                .unwrap_or_default();
            let lower = path.to_string_lossy().to_lowercase().replace('/', "\\");
            let temp = lower.contains("\\appdata\\local\\temp")
                || key.to_lowercase().contains("-appdata-local-temp-");
            Project {
                exists: path.is_dir(),
                key,
                path,
                path_known,
                temp,
                sessions,
                via: Vec::new(),
                nested_in: None,
                last_active,
            }
        })
        .collect();
    Ok(projects)
}

fn mtime(p: &Path) -> Option<DateTime<Utc>> {
    std::fs::metadata(p).ok()?.modified().ok().map(DateTime::<Utc>::from)
}

/// Best-effort inverse of Claude's folder naming (`C:\a\b-c` -> `C--a-b-c`). Lossy:
/// only used when no session recorded its cwd.
fn decode_key(key: &str) -> String {
    let b = key.as_bytes();
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && &key[1..3] == "--" {
        format!("{}:\\{}", &key[..1], key[3..].replace('-', "\\"))
    } else {
        key.replace('-', "/")
    }
}

fn parse_session(path: &Path, stamp: Stamp) -> anyhow::Result<Session> {
    let id = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let mut s = Session {
        id,
        file: path.to_path_buf(),
        cwd: None,
        git_branch: None,
        ai_title: None,
        first_prompt: None,
        last_prompt: None,
        started: None,
        last_active: stamp.modified(),
        size: stamp.size,
    };

    let mut f = File::open(path)?;
    read_head(&mut f, &mut s)?;
    read_tail(&mut f, stamp.size, &mut s)?;
    Ok(s)
}

fn read_head(f: &mut File, s: &mut Session) -> anyhow::Result<()> {
    let mut r = BufReader::with_capacity(256 * 1024, (&*f).take(HEAD_BYTES));
    let mut line = Vec::new();
    for _ in 0..HEAD_LINES {
        line.clear();
        if r.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        if line.len() > MAX_PARSE_LINE {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&line) else { continue };

        if s.cwd.is_none() {
            if let Some(c) = v.get("cwd").and_then(Value::as_str) {
                s.cwd = Some(c.to_string());
            }
        }
        if s.git_branch.is_none() {
            if let Some(b) = v.get("gitBranch").and_then(Value::as_str).filter(|b| !b.is_empty()) {
                s.git_branch = Some(b.to_string());
            }
        }
        if s.started.is_none() {
            s.started = timestamp(&v);
        }
        match v.get("type").and_then(Value::as_str) {
            Some("ai-title") => {
                if let Some(t) = v.get("aiTitle").and_then(Value::as_str) {
                    s.ai_title = Some(one_line(t, 120));
                }
            }
            Some("user") if s.first_prompt.is_none() => s.first_prompt = user_prompt(&v),
            _ => {}
        }
        // gitBranch rides on the same records as cwd, so these two are enough.
        if s.cwd.is_some() && s.first_prompt.is_some() {
            break;
        }
    }
    Ok(())
}

fn read_tail(f: &mut File, size: u64, s: &mut Session) -> anyhow::Result<()> {
    let start = size.saturating_sub(TAIL_BYTES);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::with_capacity((size - start) as usize);
    f.read_to_end(&mut buf)?;

    let mut lines: Vec<&[u8]> = buf.split(|&c| c == b'\n').collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0); // partial line
    }

    let (mut title, mut last_prompt, mut last_ts) = (None, None, None);
    for line in lines.iter().rev() {
        if title.is_some() && last_prompt.is_some() && last_ts.is_some() {
            break;
        }
        if line.is_empty() || line.len() > MAX_PARSE_LINE {
            continue;
        }
        // Cheap pre-filter before paying for a JSON parse.
        let wants_ts = last_ts.is_none() && contains(line, b"\"timestamp\":\"");
        let wants_title = title.is_none() && contains(line, b"\"ai-title\"");
        let wants_prompt = last_prompt.is_none() && contains(line, b"\"last-prompt\"");
        if !(wants_ts || wants_title || wants_prompt) {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else { continue };
        if wants_ts {
            last_ts = timestamp(&v);
        }
        match v.get("type").and_then(Value::as_str) {
            Some("ai-title") if wants_title => {
                title = v.get("aiTitle").and_then(Value::as_str).map(|t| one_line(t, 120));
            }
            Some("last-prompt") if wants_prompt => {
                last_prompt = v.get("lastPrompt").and_then(Value::as_str).and_then(clean_prompt);
            }
            _ => {}
        }
    }

    if title.is_some() {
        s.ai_title = title;
    }
    if last_prompt.is_some() {
        s.last_prompt = last_prompt;
    }
    if let Some(t) = last_ts {
        s.last_active = t;
    }
    Ok(())
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn timestamp(v: &Value) -> Option<DateTime<Utc>> {
    v.get("timestamp")?.as_str()?.parse().ok()
}

/// The text a person typed, from a top-level `user` record; None for tool results,
/// meta records, sidechains and slash-command plumbing.
fn user_prompt(v: &Value) -> Option<String> {
    if v.get("isMeta").and_then(Value::as_bool) == Some(true)
        || v.get("isSidechain").and_then(Value::as_bool) == Some(true)
    {
        return None;
    }
    let content = v.get("message")?.get("content")?;
    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|p| p.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(" "),
        _ => return None,
    };
    clean_prompt(&text)
}

const NOISE_TAGS: &[&str] = &[
    "local-command-caveat",
    "local-command-stdout",
    "local-command-stderr",
    "command-name",
    "command-message",
    "command-args",
    "system-reminder",
    "bash-input",
    "bash-stdout",
    "bash-stderr",
    "task-notification",
];

pub(crate) fn clean_prompt(text: &str) -> Option<String> {
    let mut t = text.to_string();
    // Pasted blocks collapse to a marker; keep the words around them.
    t = replace_tag(&t, "pasted_content", "[paste]");
    for tag in NOISE_TAGS {
        t = replace_tag(&t, tag, "");
    }
    let t = one_line(&t, 300);
    let meaningful = t.replace("[paste]", "");
    if meaningful.trim().is_empty() {
        return if t.contains("[paste]") { Some("[paste]".into()) } else { None };
    }
    if t.starts_with("[Request interrupted") || t.starts_with("Caveat:") {
        return None;
    }
    Some(t)
}

/// Replace every `<tag ...>...</tag>` (or an unclosed `<tag ...>...` to the end) with `with`.
fn replace_tag(s: &str, tag: &str, with: &str) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(&open) {
        // Make sure it's this tag and not a longer one sharing the prefix.
        let after = rest[i + open.len()..].chars().next();
        if !matches!(after, Some('>') | Some(' ') | Some('\n') | Some('\t')) {
            out.push_str(&rest[..i + open.len()]);
            rest = &rest[i + open.len()..];
            continue;
        }
        out.push_str(&rest[..i]);
        out.push_str(with);
        match rest[i..].find(&close) {
            Some(j) => rest = &rest[i + j + close.len()..],
            None => {
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_prompts() {
        assert_eq!(clean_prompt("<local-command-caveat>x</local-command-caveat>"), None);
        assert_eq!(
            clean_prompt("\n\n<pasted_content id=\"a\">lots\nof text</pasted_content>\nfix this").as_deref(),
            Some("[paste] fix this")
        );
        assert_eq!(clean_prompt("<pasted_content id=\"a\">x</pasted_content>").as_deref(), Some("[paste]"));
        assert_eq!(clean_prompt("hello   world").as_deref(), Some("hello world"));
    }

    #[test]
    fn decodes_keys() {
        assert_eq!(decode_key("C--Users-me-dev"), "C:\\Users\\me\\dev");
    }
}
