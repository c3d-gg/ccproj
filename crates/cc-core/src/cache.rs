use crate::Session;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const VERSION: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Stamp {
    pub size: u64,
    pub mtime_ms: i64,
}

impl Stamp {
    pub fn of(meta: &Metadata) -> Self {
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        Stamp { size: meta.len(), mtime_ms }
    }

    pub fn modified(&self) -> DateTime<Utc> {
        DateTime::from_timestamp_millis(self.mtime_ms).unwrap_or_default()
    }
}

#[derive(Serialize, Deserialize)]
struct Entry {
    stamp: Stamp,
    session: Session,
}

/// Paths under `root` mentioned in a chat file, counted up to byte `scanned_to`.
/// Chat files only ever grow, so the next scan resumes from there.
#[derive(Serialize, Deserialize, Clone, Default)]
pub(crate) struct Touched {
    pub root: String,
    pub scanned_to: u64,
    /// Lower-cased `a` or `a/b`, relative to root.
    pub counts: HashMap<String, u32>,
}

#[derive(Serialize, Deserialize, Default)]
struct Disk {
    version: u32,
    entries: HashMap<String, Entry>,
    #[serde(default)]
    touched: HashMap<String, Touched>,
}

/// Per-file parse results. Only entries touched this run are written back, so deleted
/// sessions fall out on their own.
pub(crate) struct Cache {
    old: HashMap<String, Entry>,
    new: HashMap<String, Entry>,
    old_touched: HashMap<String, Touched>,
    new_touched: HashMap<String, Touched>,
    file: Option<PathBuf>,
}

/// One cache per projects folder: the default one is `index.json`, others (a
/// `CLAUDE_CONFIG_DIR`, demo data) get their own file so they don't evict each other.
fn cache_file(root: &Path) -> Option<PathBuf> {
    let dir = dirs::cache_dir()?.join("ccproj");
    if root == crate::default_projects_dir() {
        return Some(dir.join("index.json"));
    }
    // FNV-1a: stable across runs, unlike std's hasher.
    let h = root.to_string_lossy().bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    Some(dir.join(format!("index-{h:016x}.json")))
}

fn key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

impl Cache {
    pub fn load(root: &Path) -> Self {
        let file = cache_file(root);
        let disk = file
            .clone()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<Disk>(&b).ok())
            .filter(|d| d.version == VERSION)
            .unwrap_or_default();
        Cache {
            old: disk.entries,
            new: HashMap::new(),
            old_touched: disk.touched,
            new_touched: HashMap::new(),
            file,
        }
    }

    pub fn get(&self, path: &Path, stamp: Stamp) -> Option<&Session> {
        self.old.get(&key(path)).filter(|e| e.stamp == stamp).map(|e| &e.session)
    }

    pub fn put(&mut self, path: &Path, stamp: Stamp, session: Session) {
        self.new.insert(key(path), Entry { stamp, session });
    }

    pub fn get_touched(&self, path: &Path) -> Option<&Touched> {
        self.old_touched.get(&key(path))
    }

    pub fn put_touched(&mut self, path: &Path, t: Touched) {
        self.new_touched.insert(key(path), t);
    }

    pub fn save(self) {
        let Some(p) = self.file.clone() else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let disk = Disk { version: VERSION, entries: self.new, touched: self.new_touched };
        if let Ok(bytes) = serde_json::to_vec(&disk) {
            let tmp = p.with_extension(format!("json.{}.tmp", std::process::id()));
            if std::fs::write(&tmp, bytes).is_ok() && std::fs::rename(&tmp, &p).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }
}
