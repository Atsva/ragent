//! Synchronous, preparation-only API for a trusted runtime. No model tools.
//! Run filesystem operations off the async executor.
use super::{normalize, open, read_range};
use rustix::fs::{AtFlags, statat};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{File, Metadata},
    io::Read,
    os::unix::fs::MetadataExt,
    path::Path,
};

mod preview;
pub use preview::{Diff, Kind, Line};
#[cfg(test)]
mod tests;

pub const MAX_FILE: usize = 1024 * 1024;
pub const MAX_FIELD: usize = 64 * 1024;
const MAX_VERSIONS: usize = 256;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    identity: (u64, u64),
    size: u64,
    owner: (u32, u32),
    mode: u32,
    links: u64,
    changed: (i64, i64),
    modified: (i64, i64),
}
fn identity(m: &Metadata) -> (u64, u64) {
    (m.dev(), m.ino())
}
fn stamp(f: &File) -> Result<Stamp> {
    let m = f.metadata().map_err(|_| "cannot stat file")?;
    if !m.is_file() || m.len() > MAX_FILE as u64 {
        return Err("expected regular file up to 1 MiB");
    }
    Ok(Stamp {
        identity: identity(&m),
        size: m.len(),
        owner: (m.uid(), m.gid()),
        mode: m.mode(),
        links: m.nlink(),
        changed: (m.ctime(), m.ctime_nsec()),
        modified: (m.mtime(), m.mtime_nsec()),
    })
}

#[derive(Clone, PartialEq, Eq)]
struct Version {
    parent: (u64, u64),
    stamp: Stamp,
    digest: [u8; 32],
}
fn target(path: &str) -> Result<String> {
    if path.ends_with('/') || path.ends_with("/.") {
        return Err("expected file path");
    }
    let path = normalize(path).map_err(|_| "invalid workspace path")?;
    if path == "." {
        return Err("expected file path");
    }
    Ok(path)
}
fn parent<'a>(root: &File, path: &'a str) -> Result<(File, &'a str)> {
    let (dir, name) = path.rsplit_once('/').unwrap_or((".", path));
    Ok((
        open(root, dir, true).map_err(|_| "cannot open parent")?,
        name,
    ))
}
fn parent_id(dir: &File) -> Result<(u64, u64)> {
    Ok(identity(&dir.metadata().map_err(|_| "cannot stat parent")?))
}
fn absent(root: &File, path: &str) -> Result<(u64, u64)> {
    let (dir, name) = parent(root, path)?;
    match statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Err(rustix::io::Errno::NOENT) => parent_id(&dir),
        _ => Err("cannot establish target absence"),
    }
}
fn snapshot(root: &File, path: &str) -> Result<(String, Version)> {
    let (dir, name) = parent(root, path)?;
    let file = open(&dir, name, false).map_err(|_| "cannot open file")?;
    let before = stamp(&file)?;
    let mut text = String::new();
    (&file)
        .take(MAX_FILE as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|_| "expected UTF-8")?;
    if text.contains('\0') || text.len() as u64 != before.size || stamp(&file)? != before {
        return Err("binary or unstable file");
    }
    let version = Version {
        parent: parent_id(&dir)?,
        stamp: before,
        digest: Sha256::digest(text.as_bytes()).into(),
    };
    Ok((text, version))
}

enum Baseline {
    Existing(Version),
    Absent((u64, u64)),
}
/// Immutable, non-cloneable proposal. Render only the escaped diff.
pub struct Plan {
    path: String,
    baseline: Baseline,
    candidate: String,
    diff: Diff,
}
impl Plan {
    fn new(path: String, baseline: Baseline, original: &str, candidate: String) -> Result<Self> {
        if candidate.len() > MAX_FILE {
            return Err("candidate too large");
        }
        let diff = preview::build(
            &path,
            original,
            &candidate,
            matches!(baseline, Baseline::Absent(_)),
        )?;
        Ok(Self {
            path,
            baseline,
            candidate,
            diff,
        })
    }
    pub fn diff(&self) -> &Diff {
        &self.diff
    }
    pub fn candidate(&self) -> &str {
        &self.candidate
    }
}

type Versions = BTreeMap<String, Version>;
/// One workspace per session. Drop on reset.
pub struct Planner {
    root: File,
    committed: Versions,
}
impl Planner {
    pub fn new(root: &Path) -> Result<Self> {
        let root = File::open(root).map_err(|_| "cannot open workspace")?;
        if !root.metadata().is_ok_and(|m| m.is_dir()) {
            return Err("expected directory");
        }
        Ok(Self {
            root,
            committed: Versions::new(),
        })
    }
    pub fn turn(&mut self) -> Turn<'_> {
        Turn {
            visible: self.committed.clone(),
            pending: Versions::new(),
            planner: self,
        }
    }
}

/// Dropping an incomplete turn discards reads but never undoes invalidations.
pub struct Turn<'a> {
    planner: &'a mut Planner,
    visible: Versions,
    pending: Versions,
}
fn remember(map: &mut Versions, path: String, v: Version) {
    if map.len() == MAX_VERSIONS && !map.contains_key(&path) {
        map.pop_first();
    }
    map.insert(path, v);
}
impl Turn<'_> {
    /// Only call when the next model request includes the preceding batch results.
    pub fn next_request(&mut self) {
        for (path, v) in std::mem::take(&mut self.pending) {
            remember(&mut self.visible, path, v)
        }
    }
    pub fn complete(self) {
        self.planner.committed = self.visible;
    }

    pub fn read_file(&mut self, path: &str, start: usize, limit: usize) -> Result<String> {
        if start == 0 || !(1..=crate::READ_LIMIT as usize).contains(&limit) {
            return Err("invalid range");
        }
        let path = target(path)?;
        let (text, v) = snapshot(&self.planner.root, &path)?;
        let result = read_range(&text, start, limit as i64);
        if !result.is_empty() {
            remember(&mut self.pending, path, v);
        }
        Ok(result)
    }
    fn forget(&mut self, path: &str) {
        self.visible.remove(path);
        self.pending.remove(path);
        self.planner.committed.remove(path);
    }
    /// Consume after a confirmed or uncertain write.
    pub fn invalidate(&mut self, plan: Plan) {
        self.forget(&plan.path);
    }

    pub fn edit_file(&mut self, path: &str, old: &str, new: &str) -> Result<Plan> {
        let path = target(path)?;
        field(old)?;
        field(new)?;
        if old.is_empty() || old == new {
            return Err("empty match or unchanged edit");
        }
        let known = self.visible.get(&path).ok_or("read file before editing")?;
        let (text, v) = match snapshot(&self.planner.root, &path) {
            Ok(pair) if &pair.1 == known => pair,
            _ => {
                self.forget(&path);
                return Err("file changed, read again");
            }
        };
        if v.stamp.links != 1 || v.stamp.mode & 0o7000 != 0 {
            return Err("unsafe file metadata");
        }
        let pos = text.find(old).ok_or("no match")?;
        // Advance one scalar, not the entire match, to detect overlapping occurrences.
        if text[pos + old.chars().next().unwrap().len_utf8()..].contains(old) {
            return Err("ambiguous match");
        }
        let mut candidate = text.clone();
        candidate.replace_range(pos..pos + old.len(), new);
        Plan::new(path, Baseline::Existing(v), &text, candidate)
    }
    pub fn create_file(&self, path: &str, content: &str) -> Result<Plan> {
        field(content)?;
        let path = target(path)?;
        let dir = absent(&self.planner.root, &path)?;
        Plan::new(path, Baseline::Absent(dir), "", content.into())
    }
    /// Advisory check only. A future committer must check again at publication.
    pub fn revalidate(&mut self, plan: &Plan) -> Result<()> {
        let root = &self.planner.root;
        let ok = match &plan.baseline {
            Baseline::Existing(v) => snapshot(root, &plan.path).is_ok_and(|(_, now)| now == *v),
            Baseline::Absent(id) => absent(root, &plan.path) == Ok(*id),
        };
        if !ok {
            self.forget(&plan.path);
            return Err("target changed");
        }
        Ok(())
    }
}
fn field(s: &str) -> Result<()> {
    if s.len() > MAX_FIELD || s.contains('\0') {
        return Err("binary or oversized argument");
    }
    Ok(())
}
