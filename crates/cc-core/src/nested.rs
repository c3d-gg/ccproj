//! Projects nested inside "container" folders (like `Documents` or `dev`) that Claude was
//! started in.
//!
//! A container is a project folder that isn't a code project itself. For each one:
//! 1. its subfolders (2 levels) are checked for project markers, and
//! 2. its chats are scanned for paths under it, so a chat started in `dev` that spent its
//!    time in `dev\tile-forge` shows up under `tile-forge` too ("via dev").
//!
//! The path scan reads whole chat files, but only once: they only ever grow, so later runs
//! read just the new bytes (see `cache::Touched`).

use crate::cache::{Cache, Touched};
use crate::{Project, Session, Via};
use aho_corasick::AhoCorasick;
use rayon::prelude::*;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// A chat must mention a folder this many times before it's attributed to it; one-off
/// hits are usually directory listings or grep output.
const MIN_HITS: u32 = 4;
const MAX_KEYS: usize = 4000;
const MAX_DEPTH: usize = 2;
/// A folder only counts as a container (a place projects live in) with this many directly inside.
const MIN_NESTED: usize = 3;

/// Files whose presence makes a folder a code project.
const STRONG: &[&str] = &[
    ".git", "package.json", "Cargo.toml", "project.godot", "pyproject.toml", "go.mod",
    "pom.xml", "build.gradle", "build.gradle.kts", "CMakeLists.txt", "default.project.json",
    "deno.json", "requirements.txt", "Makefile", "composer.json", "Gemfile", "mix.exs",
    "pubspec.yaml", "manifest.json", "About", "ProjectSettings",
];
const STRONG_EXT: &[&str] = &["sln", "csproj", "uproject", "godot"];
/// Signs that Claude (or a person) treated the folder as a project.
const WEAK: &[&str] = &["CLAUDE.md", ".claude", "README.md"];
const SKIP: &[&str] = &[
    "node_modules", "target", "dist", "build", "bin", "obj", "__pycache__", "venv", ".venv",
    "Library", "Temp", "Logs", "My Music", "My Pictures", "My Videos",
];

#[derive(Default)]
struct Markers {
    strong: bool,
    weak: bool,
}

fn markers(dir: &Path) -> (Markers, Vec<PathBuf>) {
    let mut m = Markers::default();
    let mut subdirs = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return (m, subdirs) };
    for e in rd.filter_map(|e| e.ok()) {
        let name = e.file_name();
        let name = name.to_string_lossy();
        if STRONG.iter().any(|s| s.eq_ignore_ascii_case(&name))
            || Path::new(&*name)
                .extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| STRONG_EXT.iter().any(|s| s.eq_ignore_ascii_case(x)))
        {
            m.strong = true;
        } else if WEAK.iter().any(|s| s.eq_ignore_ascii_case(&name)) {
            m.weak = true;
        }
        if e.file_type().map(|t| t.is_dir()).unwrap_or(false)
            && !name.starts_with('.')
            && !name.starts_with('$')
            && !SKIP.iter().any(|s| s.eq_ignore_ascii_case(&name))
        {
            subdirs.push(e.path());
        }
    }
    (m, subdirs)
}

/// Project folders under `root`, not descending into projects.
fn discover(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let (_, children) = markers(root);
    let mut level = children;
    for depth in 1..=MAX_DEPTH {
        let results: Vec<(PathBuf, Markers, Vec<PathBuf>)> = level
            .into_par_iter()
            .map(|d| {
                let (m, subs) = markers(&d);
                (d, m, subs)
            })
            .collect();
        let mut next = Vec::new();
        for (d, m, subs) in results {
            if m.strong || m.weak {
                found.push(d);
            } else if depth < MAX_DEPTH {
                next.extend(subs);
            }
        }
        level = next;
    }
    found
}

fn is_container(dir: &Path) -> bool {
    dir.is_dir() && !markers(dir).0.strong
}

fn norm(p: &Path) -> String {
    p.to_string_lossy().trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase()
}

/// How `root` appears inside a JSONL file: JSON-escaped backslashes, forward slashes,
/// and Git Bash's `/c/...`.
fn needles(root: &Path) -> Vec<String> {
    let s = root.to_string_lossy().trim_end_matches(['\\', '/']).to_string();
    let mut v = vec![format!("{}\\\\", s.replace('\\', "\\\\")), format!("{}/", s.replace('\\', "/"))];
    let b = s.as_bytes();
    if b.len() >= 2 && b[1] == b':' {
        v.push(format!("/{}{}/", s[..1].to_lowercase(), s[2..].replace('\\', "/")));
    }
    v
}

fn is_term(c: u8) -> bool {
    matches!(
        c,
        b'"' | b'\'' | b'`' | b'\\' | b'/' | b':' | b'*' | b'?' | b'<' | b'>' | b'|' | b',' | b';'
            | b'(' | b')' | b'[' | b']' | b'{' | b'}' | b'=' | b'&'
    ) || c.is_ascii_whitespace()
}

/// One path component starting at `i`; returns it and the index after any separator.
fn component(b: &[u8], i: usize) -> Option<(&[u8], Option<usize>)> {
    let mut j = i;
    while j < b.len() && !is_term(b[j]) {
        j += 1;
    }
    let comp = &b[i..j];
    if comp.is_empty() || comp.len() > 120 || comp == b"." || comp == b".." {
        return None;
    }
    let next = if b[j..].starts_with(b"\\\\") {
        Some(j + 2)
    } else if b.get(j) == Some(&b'/') {
        Some(j + 1)
    } else {
        None
    };
    Some((comp, next))
}

fn count_chunk(chunk: &[u8], ac: &AhoCorasick, counts: &mut HashMap<String, u32>) {
    for m in ac.find_iter(chunk) {
        let Some((a, next)) = component(chunk, m.end()) else { continue };
        let mut key = String::from_utf8_lossy(a).to_lowercase();
        if let Some((b, _)) = next.and_then(|n| component(chunk, n)) {
            key.push('/');
            key.push_str(&String::from_utf8_lossy(b).to_lowercase());
        }
        if counts.len() < MAX_KEYS || counts.contains_key(&key) {
            *counts.entry(key).or_insert(0) += 1;
        }
    }
}

/// Count paths under `root` in `file`, continuing from a previous scan when possible.
fn scan_touched(file: &Path, size: u64, root: &Path, prev: Option<&Touched>) -> Touched {
    let root_key = norm(root);
    let mut t = match prev {
        Some(p) if p.root == root_key && p.scanned_to <= size => p.clone(),
        _ => Touched { root: root_key, ..Default::default() },
    };
    if t.scanned_to == size {
        return t;
    }
    let Ok(ac) = AhoCorasick::builder().ascii_case_insensitive(true).build(needles(root)) else { return t };
    let Ok(mut f) = File::open(file) else { return t };
    if f.seek(SeekFrom::Start(t.scanned_to)).is_err() {
        return t;
    }
    let mut buf = vec![0u8; 8 << 20];
    let mut carry: Vec<u8> = Vec::new();
    loop {
        let n = match f.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        carry.extend_from_slice(&buf[..n]);
        // Only whole lines: a half-written last line is picked up next time.
        if let Some(nl) = carry.iter().rposition(|&c| c == b'\n') {
            count_chunk(&carry[..=nl], &ac, &mut t.counts);
            t.scanned_to += nl as u64 + 1;
            carry.drain(..=nl);
        }
    }
    t
}

/// Find nested projects for every container project, attach "via" chats, and append
/// nested-only projects (folders with no chats of their own).
pub(crate) fn attach(projects: &mut Vec<Project>, cache: &mut Cache) {
    // 1. Containers: non-code project folders with several projects inside.
    let candidates: Vec<usize> = projects
        .iter()
        .enumerate()
        .filter(|(_, p)| p.exists && !p.temp && !p.sessions.is_empty() && is_container(&p.path))
        .map(|(i, _)| i)
        .collect();
    let discovered: Vec<(usize, Vec<PathBuf>)> = candidates
        .par_iter()
        .map(|&ci| (ci, discover(&projects[ci].path)))
        // Projects directly inside: `mods\A`, `mods\B` make a workspace, not a container.
        .filter(|(ci, found)| {
            found.iter().filter(|d| d.parent() == Some(projects[*ci].path.as_path())).count() >= MIN_NESTED
        })
        .collect();
    if discovered.is_empty() {
        return;
    }
    let containers: Vec<usize> = discovered.iter().map(|(ci, _)| *ci).collect();
    let known: HashMap<String, PathBuf> =
        discovered.iter().flat_map(|(_, f)| f.iter().map(|d| (norm(d), d.clone()))).collect();

    // 2. Path mentions per container chat (parallel, incremental).
    let jobs: Vec<(usize, &Session)> =
        containers.iter().flat_map(|&ci| projects[ci].sessions.iter().map(move |s| (ci, s))).collect();
    let cached: &Cache = cache;
    let scanned: Vec<(usize, Session, Touched)> = jobs
        .into_par_iter()
        .map(|(ci, s)| {
            let t = scan_touched(&s.file, s.size, &projects[ci].path, cached.get_touched(&s.file));
            (ci, s.clone(), t)
        })
        .collect();
    for (_, s, t) in &scanned {
        cache.put_touched(&s.file, t.clone());
    }

    // Target folder (normalised) -> (real path, container index, vias).
    let mut targets: HashMap<String, (PathBuf, usize, Vec<Via>)> = HashMap::new();
    // Prefer the deepest container (dev over Documents) as the parent.
    let claim = |path: PathBuf, ci: usize, targets: &mut HashMap<String, (PathBuf, usize, Vec<Via>)>| {
        let k = norm(&path);
        let entry = targets.entry(k.clone()).or_insert_with(|| (path, ci, Vec::new()));
        if projects[ci].path.as_os_str().len() > projects[entry.1].path.as_os_str().len() {
            entry.1 = ci;
        }
        k
    };
    for (ci, dirs) in discovered {
        for d in dirs {
            claim(d, ci, &mut targets);
        }
    }

    // 3. Attribute chats to the folders they worked in.
    for (ci, s, t) in scanned {
        let root = projects[ci].path.clone();
        let mut per_target: HashMap<String, (PathBuf, u32)> = HashMap::new();
        for (rel, hits) in &t.counts {
            if *hits < MIN_HITS {
                continue;
            }
            let Some(dir) = resolve(&root, rel, &known) else { continue };
            let e = per_target.entry(norm(&dir)).or_insert((dir, 0));
            e.1 += hits;
        }
        for (_, (dir, hits)) in per_target {
            if hits < MIN_HITS || norm(&dir) == norm(&root) {
                continue;
            }
            let k = claim(dir, ci, &mut targets);
            if let Some(entry) = targets.get_mut(&k) {
                entry.2.push(Via { session: s.clone(), from: root.clone(), hits });
            }
        }
    }

    // 4. Merge into existing projects or add nested-only ones.
    let mut by_path: HashMap<String, usize> =
        projects.iter().enumerate().map(|(i, p)| (norm(&p.path), i)).collect();
    for (k, (path, ci, mut vias)) in targets {
        vias.sort_by(|a, b| b.session.last_active.cmp(&a.session.last_active));
        match by_path.get(&k) {
            Some(&i) => {
                if !projects[i].temp {
                    projects[i].via.extend(vias);
                    projects[i].via.sort_by(|a, b| b.session.last_active.cmp(&a.session.last_active));
                }
            }
            None => {
                let last_active = vias
                    .first()
                    .map(|v| v.session.last_active)
                    .or_else(|| std::fs::metadata(&path).ok()?.modified().ok().map(Into::into))
                    .unwrap_or_default();
                let nested_in = Some(projects[ci].path.clone());
                projects.push(Project {
                    key: format!("nested:{k}"),
                    exists: true,
                    path_known: true,
                    temp: false,
                    sessions: Vec::new(),
                    via: vias,
                    nested_in,
                    last_active,
                    path,
                });
                by_path.insert(k, projects.len() - 1);
            }
        }
    }
}

/// `rel` is `a` or `a/b` under a container. Attribute it to a known nested project if
/// possible, else to the container's direct child folder (never deeper: subfolders of a
/// project aren't projects).
fn resolve(root: &Path, rel: &str, known: &HashMap<String, PathBuf>) -> Option<PathBuf> {
    let mut parts = rel.split('/');
    let a = parts.next()?;
    let one = root.join(a);
    if let Some(b) = parts.next() {
        if let Some(p) = known.get(&norm(&one.join(b))) {
            return Some(p.clone());
        }
    }
    if let Some(p) = known.get(&norm(&one)) {
        return Some(p.clone());
    }
    (one.is_dir() && !a.starts_with('.') && !SKIP.iter().any(|s| s.eq_ignore_ascii_case(a)))
        .then(|| real_case(&one))
}

/// Paths in chats are lower-cased for counting; get the on-disk spelling back.
fn real_case(p: &Path) -> PathBuf {
    match std::fs::canonicalize(p) {
        Ok(c) => {
            let s = c.to_string_lossy();
            PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s).to_string())
        }
        Err(_) => p.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_paths_in_all_spellings() {
        let root = Path::new(r"C:\Users\me\Documents");
        let ac = AhoCorasick::builder().ascii_case_insensitive(true).build(needles(root)).unwrap();
        let text = br#"{"file_path":"C:\\Users\\me\\Documents\\dev\\tile-forge\\src\\a.ts"}
{"command":"cd /c/Users/me/Documents/dev/tile-forge && ls"}
{"x":"c:/users/me/documents/Dev/Tile-Forge/README.md"}
{"x":"C:\\Users\\me\\Documents\\notes.txt\n"}"#;
        let mut counts = HashMap::new();
        count_chunk(text, &ac, &mut counts);
        assert_eq!(counts.get("dev/tile-forge"), Some(&3));
        assert_eq!(counts.get("notes.txt"), Some(&1));
    }
}

