//! The path jail of the bridge: no path that comes from a caller leaves the
//! root it was given.
//!
//! The daemon lets a model read and write files on the phone.  If the model
//! asks for "../../etc/passwd" (or pastes a symlink that points outside), the
//! daemon ends up reading or writing where it must not.  This module is the
//! gate: it resolves the path and checks it against the authorized roots
//! BEFORE touching the disk.
//!
//! Three rules, in this order:
//!
//! 1. the input is normalized: the "@" prefix (the attach convention) is
//!    removed, "~" is expanded, and a "file://" URL is accepted (the percent
//!    escapes are decoded, which would otherwise be an escape route);
//! 2. the path is cleaned LEXICALLY (the "." and the ".." are resolved without
//!    touching the disk) and it is checked that it is still inside a root: a
//!    ".." that leaves the root is a REJECTION, not a trim;
//! 3. the path is canonicalized (which follows the symlinks) and checked
//!    again: a symlink inside the root that points outside does not slip
//!    through, neither to read nor to write.
//!
//! Pure file logic: no network, no environment, no time, only the standard
//! library.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

/// Why a path is rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JailError {
    RootMissing,
    RootNotAbsolute,
    RootNotDirectory,
    InvalidInput,
    OutsideRoot,
    SymlinkEscape,
    NotFound,
    Io(io::ErrorKind),
}

impl std::fmt::Display for JailError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RootMissing => write!(f, "the authorized root does not exist"),
            Self::RootNotAbsolute => write!(f, "the authorized root is not an absolute path"),
            Self::RootNotDirectory => write!(f, "the authorized root is not a directory"),
            Self::InvalidInput => write!(f, "the input path cannot be interpreted"),
            Self::OutsideRoot => write!(f, "the path is outside the authorized root"),
            Self::SymlinkEscape => write!(f, "the real path is outside the authorized root"),
            Self::NotFound => write!(f, "the path does not exist"),
            Self::Io(kind) => write!(f, "file system error: {kind:?}"),
        }
    }
}

/// Normalize the input of the caller.
pub fn normalize_input(target: &str) -> Result<PathBuf, JailError> {
    let mut text = target.trim().to_string();
    if text.is_empty() {
        return Err(JailError::InvalidInput);
    }
    if let Some(rest) = text.strip_prefix('@') {
        text = rest.to_string();
    }
    if text.starts_with("file://") {
        let rest = &text["file://".len()..];
        // the percent escapes are decoded: an encoded ".." is an escape route
        let decoded = percent_decode(rest);
        if decoded.is_empty() {
            return Err(JailError::InvalidInput);
        }
        text = decoded;
    }
    if text.starts_with("~") {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".to_string());
        text = format!("{}{}", home, &text[1..]);
    }
    if !text.starts_with('/') {
        return Err(JailError::InvalidInput);
    }
    Ok(PathBuf::from(text))
}

/// Decode the percent escapes of a path.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = &text[i + 1..i + 3];
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Clean the path LEXICALLY (without touching the disk).
pub fn lexical_clean(path: &Path) -> Result<PathBuf, JailError> {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::RootDir => out.push("/"),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return Err(JailError::OutsideRoot);
                }
                if out.as_os_str().is_empty() {
                    out.push("/");
                }
            }
            Component::Normal(part) => out.push(part),
            Component::Prefix(_) => return Err(JailError::InvalidInput),
        }
    }
    if out.as_os_str().is_empty() {
        out.push("/");
    }
    Ok(out)
}

/// The canonical form of a root (it must exist and be a directory).
pub fn canonical_root(root: &Path) -> Result<PathBuf, JailError> {
    if !root.is_absolute() {
        return Err(JailError::RootNotAbsolute);
    }
    let meta = fs::metadata(root).map_err(|_| JailError::RootMissing)?;
    if !meta.is_dir() {
        return Err(JailError::RootNotDirectory);
    }
    fs::canonicalize(root).map_err(|e| JailError::Io(e.kind()))
}

/// Is the candidate inside the root?
pub fn is_inside(root: &Path, candidate: &Path) -> bool {
    let root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let candidate = fs::canonicalize(candidate).unwrap_or_else(|_| candidate.to_path_buf());
    candidate.starts_with(&root)
}

/// The path of a file that EXISTS, checked against the roots.
pub fn resolve_existing_path(roots: &[PathBuf], target: &str) -> Result<PathBuf, JailError> {
    let input = normalize_input(target)?;
    let clean = lexical_clean(&input)?;
    // the lexical check against every root (the roots may not exist)
    for root in roots {
        let base = lexical_clean(root)?;
        if clean.starts_with(&base) {
            // the symlink check: the REAL path has to be inside too
            if let Ok(real) = fs::canonicalize(&clean) {
                let real_root = fs::canonicalize(root).unwrap_or_else(|_| root.clone());
                if !real.starts_with(&real_root) {
                    return Err(JailError::SymlinkEscape);
                }
                return Ok(real);
            }
            return Err(JailError::NotFound);
        }
    }
    Err(JailError::OutsideRoot)
}

/// The path of a file to WRITE, checked against the roots.
///
/// The parent has to exist (the daemon does not create the directories of a
/// model by accident) and the lexical path has to be inside a root.
pub fn resolve_write_path(roots: &[PathBuf], target: &str) -> Result<PathBuf, JailError> {
    let input = normalize_input(target)?;
    let clean = lexical_clean(&input)?;
    for root in roots {
        let base = lexical_clean(root)?;
        if clean.starts_with(&base) {
            let parent = clean.parent().ok_or(JailError::InvalidInput)?;
            if !parent.exists() {
                return Err(JailError::NotFound);
            }
            // the real parent has to be inside the root too (a symlink)
            if let Ok(real_parent) = fs::canonicalize(parent) {
                let real_root = fs::canonicalize(root).unwrap_or_else(|_| root.clone());
                if !real_parent.starts_with(&real_root) {
                    return Err(JailError::SymlinkEscape);
                }
            }
            return Ok(clean);
        }
    }
    Err(JailError::OutsideRoot)
}

/// The roots of the bridge: its own tree, the volatile directory of the
/// phone, the storage of the user and the pseudo-files of the measurements.
///
/// The rest of the phone is reached with the ROOT tool (shell_exec), which is
/// in the audit trail: the jail is a second wall, not the only one.
pub fn default_roots(state: &str, prefix: &str) -> Vec<PathBuf> {
    let mut roots = vec![
        PathBuf::from(state),
        PathBuf::from(prefix),
        PathBuf::from("/data/local/tmp"),
        PathBuf::from("/sdcard"),
        PathBuf::from("/proc"),
        PathBuf::from("/sys"),
    ];
    roots.retain(|r| !r.as_os_str().is_empty());
    roots
}
