//! Inode-addressed access to [`FsCore`]
//!
//! A low-level FUSE API (the `fuser` crate) names files by inode number and
//! open files by handle, where `FsCore`'s operations take paths. This module
//! keeps both tables and implements each request in those terms.
//!
//! An inode number stands for a path within the mount, not for a file on disk:
//! it follows the entry when that is renamed, and when the entry is removed it
//! only reaches the file through the handles still open on it. A number is
//! never reused, so the kernel can't take one file for another.

// The libfuse3 FFI, which macOS still uses, is path-based.
#![cfg_attr(target_os = "macos", allow(dead_code))]

use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::fs_core::{AttrChanges, FsAttr, FsCore, OpenFile, OpenMode, S_IFDIR};
use crate::policy::OperationType;

/// The inode number FUSE gives the mount root
pub(crate) const ROOT_INO: u64 = 1;

/// Reported for a listed entry the kernel hasn't looked up. Giving it a number
/// would leak it: the kernel only forgets what it has looked up.
const UNKNOWN_INO: u64 = 0xffff_ffff;

/// An entry of an open directory
#[derive(Debug, Clone)]
pub(crate) struct DirEntry {
    pub ino: u64,
    /// File type bits, as in `st_mode`
    pub kind: u32,
    pub name: OsString,
}

struct Inode {
    /// `None` once the entry has been removed
    path: Option<PathBuf>,
    /// How many times the kernel has been given this number
    lookups: u64,
}

struct Table {
    by_ino: HashMap<u64, Inode>,
    /// Ordered, so that a directory's subtree is one range
    by_path: BTreeMap<PathBuf, u64>,
    next: u64,
}

impl Table {
    fn known(&self, path: &Path) -> Option<u64> {
        self.by_path.get(path).copied()
    }

    /// Count one more lookup of `path`, giving it a number if it has none
    fn look_up(&mut self, path: &Path) -> u64 {
        let ino = self.known(path).unwrap_or_else(|| {
            let ino = self.next;
            self.next += 1;
            self.by_path.insert(path.to_path_buf(), ino);
            self.by_ino.insert(
                ino,
                Inode {
                    path: Some(path.to_path_buf()),
                    lookups: 0,
                },
            );
            ino
        });
        if let Some(inode) = self.by_ino.get_mut(&ino) {
            inode.lookups += 1;
        }
        ino
    }

    fn forget(&mut self, ino: u64, count: u64) {
        let Some(inode) = self.by_ino.get_mut(&ino) else {
            return;
        };
        inode.lookups = inode.lookups.saturating_sub(count);
        if inode.lookups == 0 && ino != ROOT_INO {
            if let Some(path) = self.by_ino.remove(&ino).and_then(|inode| inode.path) {
                self.by_path.remove(&path);
            }
        }
    }

    /// Take `path` and everything under it out of the path index
    fn take_subtree(&mut self, path: &Path) -> Vec<(PathBuf, u64)> {
        let entries: Vec<(PathBuf, u64)> = self
            .by_path
            .range(path.to_path_buf()..)
            .take_while(|(p, _)| p.starts_with(path))
            .map(|(p, &ino)| (p.clone(), ino))
            .collect();
        for (p, _) in &entries {
            self.by_path.remove(p);
        }
        entries
    }

    fn remove(&mut self, path: &Path) {
        for (_, ino) in self.take_subtree(path) {
            if let Some(inode) = self.by_ino.get_mut(&ino) {
                inode.path = None;
            }
        }
    }

    fn rename(&mut self, from: &Path, to: &Path) {
        if from == to {
            return;
        }
        let moved = self.take_subtree(from);
        self.remove(to);
        for (path, ino) in moved {
            let new = match path.strip_prefix(from) {
                Ok(rest) if !rest.as_os_str().is_empty() => to.join(rest),
                _ => to.to_path_buf(),
            };
            if let Some(inode) = self.by_ino.get_mut(&ino) {
                inode.path = Some(new.clone());
            }
            self.by_path.insert(new, ino);
        }
    }
}

/// The inode numbers and handles the kernel holds
pub(super) struct Inodes {
    table: Mutex<Table>,
    files: Mutex<HashMap<u64, (u64, Arc<OpenFile>)>>,
    dirs: Mutex<HashMap<u64, Arc<Vec<DirEntry>>>>,
    next_handle: AtomicU64,
}

impl Inodes {
    pub fn new() -> Self {
        let root = PathBuf::from("/");
        Self {
            table: Mutex::new(Table {
                by_ino: HashMap::from([(
                    ROOT_INO,
                    Inode {
                        path: Some(root.clone()),
                        lookups: 1,
                    },
                )]),
                by_path: BTreeMap::from([(root, ROOT_INO)]),
                next: ROOT_INO + 1,
            }),
            files: Mutex::new(HashMap::new()),
            dirs: Mutex::new(HashMap::new()),
            next_handle: AtomicU64::new(1),
        }
    }

    /// The path of an entry, or `None` if it has been removed
    fn path(&self, ino: u64) -> Option<PathBuf> {
        self.table.lock().unwrap().by_ino.get(&ino)?.path.clone()
    }

    fn existing_path(&self, ino: u64) -> io::Result<PathBuf> {
        self.path(ino)
            .ok_or_else(|| io::Error::from_raw_os_error(libc::ENOENT))
    }

    fn child(&self, parent: u64, name: &OsStr) -> io::Result<PathBuf> {
        Ok(self.existing_path(parent)?.join(name))
    }

    fn add_file(&self, ino: u64, file: OpenFile) -> u64 {
        let handle = self.next_handle.fetch_add(1, Ordering::Relaxed);
        let mut files = self.files.lock().unwrap();
        files.insert(handle, (ino, Arc::new(file)));
        handle
    }

    fn file(&self, handle: u64) -> io::Result<Arc<OpenFile>> {
        match self.files.lock().unwrap().get(&handle) {
            Some((_, file)) => Ok(Arc::clone(file)),
            None => Err(io::Error::from_raw_os_error(libc::EBADF)),
        }
    }

    /// The file behind `handle`, or else any file open on `ino`
    fn file_of(&self, ino: u64, handle: Option<u64>) -> Option<Arc<OpenFile>> {
        let files = self.files.lock().unwrap();
        handle
            .and_then(|handle| files.get(&handle))
            .or_else(|| files.values().find(|(of, _)| *of == ino))
            .map(|(_, file)| Arc::clone(file))
    }
}

impl FsCore {
    /// Get the attributes of an entry and count a lookup of it
    fn look_up_path(&self, path: &Path) -> io::Result<FsAttr> {
        let mut attr = self.getattr(path, OperationType::Lookup)?;
        attr.ino = self.inodes.table.lock().unwrap().look_up(path);
        Ok(attr)
    }

    pub fn lookup_at(&self, parent: u64, name: &OsStr) -> io::Result<FsAttr> {
        self.look_up_path(&self.inodes.child(parent, name)?)
    }

    /// Drop `count` of the lookups the kernel holds on an inode
    pub fn forget(&self, ino: u64, count: u64) {
        self.inodes.table.lock().unwrap().forget(ino, count);
    }

    pub fn getattr_ino(&self, ino: u64, handle: Option<u64>) -> io::Result<FsAttr> {
        let mut attr = match self.inodes.path(ino) {
            Some(path) => self.getattr(&path, OperationType::Getattr)?,
            // Removed, but maybe still open
            None => self
                .inodes
                .file_of(ino, handle)
                .and_then(|file| self.getattr_open(&file))
                .unwrap_or_else(|| Err(io::Error::from_raw_os_error(libc::ENOENT)))?,
        };
        attr.ino = ino;
        Ok(attr)
    }

    pub fn setattr_ino(
        &self,
        ino: u64,
        handle: Option<u64>,
        changes: &AttrChanges,
    ) -> io::Result<FsAttr> {
        let path = self.inodes.path(ino);
        // Prefer the open file when the request names one, or when nothing
        // else is left: it can be truncated whatever its permissions are now
        let open = match (handle, &path) {
            (None, Some(_)) => None,
            _ => self.inodes.file_of(ino, handle),
        };
        match open.and_then(|file| self.setattr_open(&file, changes)) {
            Some(result) => result?,
            None => match &path {
                Some(path) => self.setattr(path, changes)?,
                None => return Err(io::Error::from_raw_os_error(libc::ENOENT)),
            },
        }
        self.getattr_ino(ino, handle)
    }

    pub fn readlink_ino(&self, ino: u64) -> io::Result<PathBuf> {
        self.readlink(&self.inodes.existing_path(ino)?)
    }

    pub fn open_ino(&self, ino: u64, mode: OpenMode) -> io::Result<u64> {
        let file = self.open(&self.inodes.existing_path(ino)?, mode)?;
        Ok(self.inodes.add_file(ino, file))
    }

    /// Create a file, returning its attributes and a handle open on it
    pub fn create_at(
        &self,
        parent: u64,
        name: &OsStr,
        permissions: u32,
        mode: OpenMode,
    ) -> io::Result<(FsAttr, u64)> {
        let path = self.inodes.child(parent, name)?;
        let file = self.create(&path, permissions, mode)?;
        let attr = self.look_up_path(&path)?;
        let handle = self.inodes.add_file(attr.ino, file);
        Ok((attr, handle))
    }

    pub fn read_handle(&self, handle: u64, offset: u64, size: u32) -> io::Result<Vec<u8>> {
        let file = self.inodes.file(handle)?;
        let mut buf = vec![0; size as usize];
        let n = self.read(&file, offset, &mut buf)?;
        buf.truncate(n);
        Ok(buf)
    }

    pub fn write_handle(&self, handle: u64, offset: u64, data: &[u8]) -> io::Result<()> {
        self.write(&*self.inodes.file(handle)?, offset, data)
    }

    pub fn sync_handle(&self, handle: u64, data_only: bool) -> io::Result<()> {
        self.sync(&*self.inodes.file(handle)?, data_only)
    }

    pub fn release(&self, handle: u64) {
        self.inodes.files.lock().unwrap().remove(&handle);
    }

    pub fn mkdir_at(&self, parent: u64, name: &OsStr, permissions: u32) -> io::Result<FsAttr> {
        let path = self.inodes.child(parent, name)?;
        self.mkdir(&path, permissions)?;
        self.look_up_path(&path)
    }

    pub fn symlink_at(&self, parent: u64, name: &OsStr, target: &Path) -> io::Result<FsAttr> {
        let path = self.inodes.child(parent, name)?;
        self.symlink(target, &path)?;
        self.look_up_path(&path)
    }

    pub fn unlink_at(&self, parent: u64, name: &OsStr) -> io::Result<()> {
        let path = self.inodes.child(parent, name)?;
        self.unlink(&path)?;
        self.inodes.table.lock().unwrap().remove(&path);
        Ok(())
    }

    pub fn rmdir_at(&self, parent: u64, name: &OsStr) -> io::Result<()> {
        let path = self.inodes.child(parent, name)?;
        self.rmdir(&path)?;
        self.inodes.table.lock().unwrap().remove(&path);
        Ok(())
    }

    pub fn rename_at(
        &self,
        parent: u64,
        name: &OsStr,
        new_parent: u64,
        new_name: &OsStr,
    ) -> io::Result<()> {
        let from = self.inodes.child(parent, name)?;
        let to = self.inodes.child(new_parent, new_name)?;
        self.rename(&from, &to)?;
        self.inodes.table.lock().unwrap().rename(&from, &to);
        Ok(())
    }

    fn list(&self, ino: u64) -> io::Result<Vec<DirEntry>> {
        let path = self.inodes.existing_path(ino)?;
        let listed = self.readdir(&path)?;
        let table = self.inodes.table.lock().unwrap();
        let parent = path.parent().and_then(|p| table.known(p)).unwrap_or(ino);
        let dots = [(ino, "."), (parent, "..")].map(|(ino, name)| DirEntry {
            ino,
            kind: S_IFDIR,
            name: name.into(),
        });
        let entries = listed.into_iter().map(|entry| DirEntry {
            ino: table.known(&path.join(&entry.name)).unwrap_or(UNKNOWN_INO),
            kind: entry.kind,
            name: entry.name,
        });
        Ok(dots.into_iter().chain(entries).collect())
    }

    /// Open a directory. The first `readdir_handle` lists it.
    pub fn opendir(&self) -> u64 {
        let handle = self.inodes.next_handle.fetch_add(1, Ordering::Relaxed);
        let mut dirs = self.inodes.dirs.lock().unwrap();
        dirs.insert(handle, Arc::default());
        handle
    }

    /// The listing of an open directory, for a read that starts at `offset`.
    ///
    /// The listing is kept between reads, so that removing entries while
    /// reading (`rm -r`) doesn't shift the ones still to come. Starting over
    /// (`rewinddir`) reads the directory again.
    pub fn readdir_handle(
        &self,
        ino: u64,
        handle: u64,
        offset: u64,
    ) -> io::Result<Arc<Vec<DirEntry>>> {
        if offset == 0 {
            let entries = Arc::new(self.list(ino)?);
            let mut dirs = self.inodes.dirs.lock().unwrap();
            dirs.insert(handle, Arc::clone(&entries));
            return Ok(entries);
        }
        match self.inodes.dirs.lock().unwrap().get(&handle) {
            Some(entries) => Ok(Arc::clone(entries)),
            None => Err(io::Error::from_raw_os_error(libc::EBADF)),
        }
    }

    pub fn releasedir(&self, handle: u64) {
        self.inodes.dirs.lock().unwrap().remove(&handle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> Table {
        Table {
            by_ino: HashMap::new(),
            by_path: BTreeMap::new(),
            next: ROOT_INO + 1,
        }
    }

    fn path_of(table: &Table, ino: u64) -> Option<&Path> {
        table.by_ino.get(&ino)?.path.as_deref()
    }

    #[test]
    fn test_inode_is_kept_until_every_lookup_is_forgotten() {
        let mut t = table();
        let ino = t.look_up(Path::new("/a"));
        assert_eq!(t.look_up(Path::new("/a")), ino);
        t.forget(ino, 1);
        assert_eq!(t.known(Path::new("/a")), Some(ino));
        t.forget(ino, 1);
        assert_eq!(t.known(Path::new("/a")), None);
        assert!(t.by_ino.is_empty());
        assert_ne!(t.look_up(Path::new("/a")), ino);
    }

    #[test]
    fn test_rename_moves_the_subtree_and_nothing_else() {
        let mut t = table();
        let [dir, child, sibling, replaced] =
            ["/dir", "/dir/sub/file", "/dir-2", "/new"].map(|p| t.look_up(Path::new(p)));
        t.rename(Path::new("/dir"), Path::new("/new"));

        assert_eq!(path_of(&t, dir), Some(Path::new("/new")));
        assert_eq!(path_of(&t, child), Some(Path::new("/new/sub/file")));
        assert_eq!(path_of(&t, sibling), Some(Path::new("/dir-2")));
        assert_eq!(path_of(&t, replaced), None);
        assert_eq!(t.known(Path::new("/new")), Some(dir));

        // Forgetting the replaced entry leaves the one that took its path
        t.forget(replaced, 1);
        assert_eq!(t.known(Path::new("/new")), Some(dir));
    }

    #[test]
    fn test_removed_path_gets_a_new_inode() {
        let mut t = table();
        let old = t.look_up(Path::new("/a"));
        t.remove(Path::new("/a"));
        assert_eq!(path_of(&t, old), None);
        assert_ne!(t.look_up(Path::new("/a")), old);
    }
}
