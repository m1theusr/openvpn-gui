//! Finds OpenVPN profiles sitting in the user's Downloads folder.

use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct FoundFile {
    pub path: PathBuf,
    pub name: String,
    pub modified: i64,
}

const MAX_RESULTS: usize = 25;

pub fn is_profile_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("ovpn"))
}

/// `.ovpn` files directly inside `dir`, newest first.
pub fn scan(dir: &Path) -> Vec<FoundFile> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<FoundFile> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_profile_file(p))
        .map(|path| {
            let modified = fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or_default();
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            FoundFile {
                path,
                name,
                modified,
            }
        })
        .collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.modified));
    found.truncate(MAX_RESULTS);
    found
}
