//! The FUSE filesystem, on the `fuser` crate
//!
//! This only translates: requests to [`FsCore`] calls, and their results to
//! replies. What the view contains and what may be done with it is decided in
//! `FsCore` (ADR 0019), so that belongs there and not here.

use fuser::{
    Errno, FileAttr, FileHandle, FileType, Filesystem, FopenFlags, Generation, INodeNo, LockOwner,
    Mode, OpenFlags, Owner, RenameFlags, ReplyAttr, ReplyCreate, ReplyData, ReplyDirectory,
    ReplyEmpty, ReplyEntry, ReplyOpen, ReplyStatfs, ReplyWrite, Request, SecurityContext, SetAttr,
    TimeOrNow, WriteFlags,
};
use log::debug;
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::UNIX_EPOCH;

use super::fs_core::{AttrChanges, FsAttr, FsCore, OpenMode, S_IFDIR, S_IFLNK, S_IFMT, SetTime};

// ---------------------------------------------------------------------------
// Type conversions: FsCore <-> fuser
// ---------------------------------------------------------------------------

/// The `fuser::FileType` of `st_mode` file type bits
fn to_file_type(mode: u32) -> FileType {
    match mode & S_IFMT {
        S_IFDIR => FileType::Directory,
        S_IFLNK => FileType::Symlink,
        libc::S_IFIFO => FileType::NamedPipe,
        libc::S_IFSOCK => FileType::Socket,
        libc::S_IFCHR => FileType::CharDevice,
        libc::S_IFBLK => FileType::BlockDevice,
        _ => FileType::RegularFile,
    }
}

fn to_file_attr(a: &FsAttr) -> FileAttr {
    FileAttr {
        ino: INodeNo(a.ino),
        size: a.size,
        blocks: a.blocks,
        atime: a.atime,
        mtime: a.mtime,
        ctime: a.ctime,
        crtime: UNIX_EPOCH,
        kind: to_file_type(a.mode),
        perm: (a.mode & 0o7777) as u16,
        nlink: a.nlink,
        uid: a.uid,
        gid: a.gid,
        rdev: a.rdev,
        blksize: a.blksize,
        flags: 0,
    }
}

fn to_set_time(time: TimeOrNow) -> SetTime {
    match time {
        TimeOrNow::SpecificTime(at) => SetTime::At(at),
        TimeOrNow::Now => SetTime::Now,
    }
}

/// The changes a `setattr` asks for, or `None` if it asks for one that has no
/// counterpart on the files behind the view
fn to_attr_changes(set: &SetAttr) -> Option<AttrChanges> {
    let unsupported = set.ctime.is_some()
        || set.crtime.is_some()
        || set.chgtime.is_some()
        || set.bkuptime.is_some()
        || set.flags.is_some();
    (!unsupported).then(|| AttrChanges {
        mode: set.mode.map(|mode| mode.bits().into()),
        uid: set.uid,
        gid: set.gid,
        size: set.size,
        atime: set.atime.map(to_set_time),
        mtime: set.mtime.map(to_set_time),
    })
}

/// The permission bits of a new entry
fn permissions(mode: Mode, umask: Mode) -> u32 {
    mode.difference(umask).bits().into()
}

/// The FUSE filesystem for composition views
pub struct CompositionFs {
    core: FsCore,
}

impl CompositionFs {
    pub(crate) fn new(core: FsCore) -> Self {
        Self { core }
    }

    fn reply_entry(&self, result: io::Result<FsAttr>, reply: ReplyEntry) {
        match result {
            Ok(attr) => reply.entry(&self.core.attr_ttl(), &to_file_attr(&attr), Generation(0)),
            Err(e) => reply.error(e.into()),
        }
    }

    fn reply_attr(&self, result: io::Result<FsAttr>, reply: ReplyAttr) {
        match result {
            Ok(attr) => reply.attr(&self.core.attr_ttl(), &to_file_attr(&attr)),
            Err(e) => reply.error(e.into()),
        }
    }
}

fn reply_empty(result: io::Result<()>, reply: ReplyEmpty) {
    match result {
        Ok(()) => reply.ok(),
        Err(e) => reply.error(e.into()),
    }
}

impl Filesystem for CompositionFs {
    fn statfs(&self, _req: &Request, _ino: INodeNo, reply: ReplyStatfs) {
        reply.statfs(0, 0, 0, 0, 0, 512, 255, 0);
    }

    fn lookup(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEntry) {
        debug!("lookup(parent={:?}, name={:?})", parent, name);
        self.reply_entry(self.core.lookup_at(parent.0, name), reply);
    }

    fn forget(&self, _req: &Request, ino: INodeNo, nlookup: u64) {
        self.core.forget(ino.0, nlookup);
    }

    fn getattr(&self, _req: &Request, ino: INodeNo, fh: Option<FileHandle>, reply: ReplyAttr) {
        debug!("getattr(ino={:?})", ino);
        self.reply_attr(self.core.getattr_ino(ino.0, fh.map(|fh| fh.0)), reply);
    }

    fn setattr(
        &self,
        _req: &Request,
        ino: INodeNo,
        changes: SetAttr,
        fh: Option<FileHandle>,
        _kill_suid_gid: bool,
        reply: ReplyAttr,
    ) {
        debug!("setattr(ino={:?}, changes={:?})", ino, changes);
        match to_attr_changes(&changes) {
            Some(changes) => {
                let result = self.core.setattr_ino(ino.0, fh.map(|fh| fh.0), &changes);
                self.reply_attr(result, reply);
            }
            None => reply.error(Errno::EOPNOTSUPP),
        }
    }

    fn readlink(&self, _req: &Request, ino: INodeNo, reply: ReplyData) {
        debug!("readlink(ino={:?})", ino);
        match self.core.readlink_ino(ino.0) {
            Ok(target) => reply.data(target.as_os_str().as_bytes()),
            Err(e) => reply.error(e.into()),
        }
    }

    fn open(
        &self,
        _req: &Request,
        ino: INodeNo,
        flags: OpenFlags,
        _kill_suid_gid: bool,
        reply: ReplyOpen,
    ) {
        debug!("open(ino={:?}, flags={:#x})", ino, flags);
        match self.core.open_ino(ino.0, OpenMode::from_flags(flags.0)) {
            Ok(handle) => reply.opened(FileHandle(handle), FopenFlags::empty()),
            Err(e) => reply.error(e.into()),
        }
    }

    fn create(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        mode: Mode,
        umask: Mode,
        flags: OpenFlags,
        _kill_suid_gid: bool,
        _owner: Owner,
        _security_contexts: &[SecurityContext<'_>],
        reply: ReplyCreate,
    ) {
        debug!("create(parent={:?}, name={:?})", parent, name);
        let open_mode = OpenMode::from_flags(flags.0);
        match self
            .core
            .create_at(parent.0, name, permissions(mode, umask), open_mode)
        {
            Ok((attr, handle)) => reply.created(
                &self.core.attr_ttl(),
                &to_file_attr(&attr),
                Generation(0),
                FileHandle(handle),
                FopenFlags::empty(),
            ),
            Err(e) => reply.error(e.into()),
        }
    }

    fn read(
        &self,
        _req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        size: u32,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        reply: ReplyData,
    ) {
        debug!("read(ino={:?}, offset={}, size={})", ino, offset, size);
        match self.core.read_handle(fh.0, offset, size) {
            Ok(data) => reply.data(&data),
            Err(e) => reply.error(e.into()),
        }
    }

    fn write(
        &self,
        _req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        data: &[u8],
        _write_flags: WriteFlags,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        reply: ReplyWrite,
    ) {
        debug!("write(ino={:?}, offset={}, {})", ino, offset, data.len());
        match self.core.write_handle(fh.0, offset, data) {
            Ok(()) => reply.written(data.len() as u32),
            Err(e) => reply.error(e.into()),
        }
    }

    fn fsync(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        datasync: bool,
        reply: ReplyEmpty,
    ) {
        reply_empty(self.core.sync_handle(fh.0, datasync), reply);
    }

    fn release(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        _flush: bool,
        reply: ReplyEmpty,
    ) {
        self.core.release(fh.0);
        reply.ok();
    }

    fn mkdir(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        mode: Mode,
        umask: Mode,
        _owner: Owner,
        _security_contexts: &[SecurityContext<'_>],
        reply: ReplyEntry,
    ) {
        debug!("mkdir(parent={:?}, name={:?})", parent, name);
        let result = self.core.mkdir_at(parent.0, name, permissions(mode, umask));
        self.reply_entry(result, reply);
    }

    fn symlink(
        &self,
        _req: &Request,
        parent: INodeNo,
        link_name: &OsStr,
        target: &Path,
        _owner: Owner,
        _security_contexts: &[SecurityContext<'_>],
        reply: ReplyEntry,
    ) {
        debug!("symlink(parent={:?}, name={:?})", parent, link_name);
        self.reply_entry(self.core.symlink_at(parent.0, link_name, target), reply);
    }

    fn unlink(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEmpty) {
        debug!("unlink(parent={:?}, name={:?})", parent, name);
        reply_empty(self.core.unlink_at(parent.0, name), reply);
    }

    fn rmdir(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEmpty) {
        debug!("rmdir(parent={:?}, name={:?})", parent, name);
        reply_empty(self.core.rmdir_at(parent.0, name), reply);
    }

    fn rename(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        newparent: INodeNo,
        newname: &OsStr,
        flags: RenameFlags,
        _owner: Option<Owner>,
        reply: ReplyEmpty,
    ) {
        debug!(
            "rename({:?}/{:?} -> {:?}/{:?})",
            parent, name, newparent, newname
        );
        // Callers of renameat2 take EINVAL for "not supported here"
        if !flags.is_empty() {
            reply.error(Errno::EINVAL);
            return;
        }
        let result = self.core.rename_at(parent.0, name, newparent.0, newname);
        reply_empty(result, reply);
    }

    fn opendir(&self, _req: &Request, ino: INodeNo, _flags: OpenFlags, reply: ReplyOpen) {
        debug!("opendir(ino={:?})", ino);
        reply.opened(FileHandle(self.core.opendir()), FopenFlags::empty());
    }

    fn readdir(
        &self,
        _req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        mut reply: ReplyDirectory,
    ) {
        debug!("readdir(ino={:?}, offset={})", ino, offset);
        let entries = match self.core.readdir_handle(ino.0, fh.0, offset) {
            Ok(entries) => entries,
            Err(e) => {
                reply.error(e.into());
                return;
            }
        };
        for (i, entry) in entries.iter().enumerate().skip(offset as usize) {
            let next = i as u64 + 1;
            if reply.add(
                INodeNo(entry.ino),
                next,
                to_file_type(entry.kind),
                &entry.name,
            ) {
                break;
            }
        }
        reply.ok();
    }

    fn releasedir(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        _flags: OpenFlags,
        reply: ReplyEmpty,
    ) {
        self.core.releasedir(fh.0);
        reply.ok();
    }
}
