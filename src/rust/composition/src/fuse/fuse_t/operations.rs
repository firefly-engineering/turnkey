//! FUSE-T operation callbacks
//!
//! Each callback retrieves FsCore from a global pointer (see CORE_PTR),
//! converts C paths to Rust, delegates to FsCore, and converts results back.
//! What the view contains and what may be done with it is decided in FsCore,
//! but for two workarounds: `fuse_setattr`, which accepts changes without
//! applying them, and `rmdir_with_leftovers`.

#![cfg(target_os = "macos")]
#![allow(unsafe_op_in_unsafe_fn)]

use std::ffi::{CStr, CString, c_void};
use std::fs;
use std::io;
use std::os::raw::{c_char, c_int};
use std::path::Path;
use std::ptr;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use super::bindings;
use super::metrics;
use crate::fuse::fs_core::{AttrChanges, FsAttr, FsCore, OpenMode};
use crate::policy::OperationType;

/// Global pointer to the FsCore instance.
///
/// FUSE-T's `fuse_get_context()->private_data` does not reliably point to
/// our user_data, so we use a global instead. This is safe because only one
/// FUSE session runs per process.
static CORE_PTR: std::sync::atomic::AtomicPtr<FsCore> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

/// Set the global FsCore pointer. Must be called before fuse_loop.
pub(crate) fn set_core(core: *const FsCore) {
    CORE_PTR.store(core as *mut FsCore, std::sync::atomic::Ordering::Release);
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Retrieve `&FsCore` from the global pointer.
///
/// # Safety
/// Must only be called after `set_core` has been called with a valid pointer
/// that remains valid for the duration of the FUSE session.
unsafe fn get_core<'a>() -> &'a FsCore {
    &*CORE_PTR.load(std::sync::atomic::Ordering::Acquire)
}

/// Convert a C path pointer to a Rust path.
///
/// # Safety
/// `path` must be a valid null-terminated C string.
unsafe fn to_path<'a>(path: *const c_char) -> io::Result<&'a Path> {
    match CStr::from_ptr(path).to_str() {
        Ok(path) => Ok(Path::new(path)),
        Err(_) => Err(io::Error::from_raw_os_error(libc::EINVAL)),
    }
}

/// The callback result for an error: its negated errno
fn neg_errno(e: io::Error) -> c_int {
    -(e.raw_os_error().unwrap_or(libc::EIO))
}

/// The callback result for an operation that returns nothing
fn status(result: io::Result<()>) -> c_int {
    match result {
        Ok(()) => 0,
        Err(e) => neg_errno(e),
    }
}

/// Build a `fuse_darwin_timespec`
fn ts(time: SystemTime) -> bindings::fuse_darwin_timespec {
    let since_epoch = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    bindings::fuse_darwin_timespec {
        tv_sec: since_epoch.as_secs() as i64,
        tv_nsec: since_epoch.subsec_nanos() as _,
    }
}

/// Fill a `fuse_darwin_attr` buffer. Note macFUSE's attr struct has no `dev`
/// field (only `rdev`).
unsafe fn fill_attr(stbuf: *mut bindings::fuse_darwin_attr, attr: &FsAttr) {
    (*stbuf).ino = attr.ino;
    (*stbuf).mode = attr.mode as libc::mode_t;
    (*stbuf).nlink = attr.nlink as libc::nlink_t;
    (*stbuf).uid = attr.uid;
    (*stbuf).gid = attr.gid;
    (*stbuf).rdev = attr.rdev as libc::dev_t;
    (*stbuf).size = attr.size as libc::off_t;
    (*stbuf).blksize = attr.blksize as libc::blksize_t;
    (*stbuf).blocks = attr.blocks as libc::blkcnt_t;
    (*stbuf).atimespec = ts(attr.atime);
    (*stbuf).mtimespec = ts(attr.mtime);
    (*stbuf).ctimespec = ts(attr.ctime);
}

// ---------------------------------------------------------------------------
// Callbacks
// ---------------------------------------------------------------------------

/// Scope guard that records timing on drop.
struct TimedOp {
    start: Instant,
    op: fn(Instant),
}

impl Drop for TimedOp {
    fn drop(&mut self) {
        (self.op)(self.start);
    }
}

macro_rules! timed {
    ($op:ident) => {
        let _timer = TimedOp {
            start: Instant::now(),
            op: metrics::$op,
        };
    };
}

unsafe extern "C" fn fuse_getattr(
    path: *const c_char,
    stbuf: *mut bindings::fuse_darwin_attr,
    _fi: *mut bindings::fuse_file_info,
) -> c_int {
    timed!(getattr);
    let core = get_core();

    // Zero the stat buffer
    ptr::write_bytes(stbuf, 0, 1);

    match to_path(path).and_then(|path| core.getattr(path, OperationType::Getattr)) {
        Ok(attr) => {
            fill_attr(stbuf, &attr);
            0
        }
        Err(e) => neg_errno(e),
    }
}

unsafe extern "C" fn fuse_readdir(
    path: *const c_char,
    buf: *mut c_void,
    filler: bindings::fuse_fill_dir_t,
    _offset: libc::off_t,
    _fi: *mut bindings::fuse_file_info,
    _flags: bindings::fuse_readdir_flags,
) -> c_int {
    timed!(readdir);
    let core = get_core();
    // macFUSE's FSKit dispatcher can invoke readdir with a null filler
    // (the libfuse signature is `Option<fn>`). Bail out cleanly rather than
    // panicking on unwrap.
    let Some(filler_fn) = filler else {
        return 0;
    };
    let fill = |name: &str| {
        if let Ok(cname) = CString::new(name) {
            filler_fn(buf, cname.as_ptr(), ptr::null(), 0, 0);
        }
    };

    match to_path(path).and_then(|path| core.readdir(path)) {
        Ok(entries) => {
            fill(".");
            fill("..");
            for entry in entries {
                if let Some(name) = entry.name.to_str() {
                    fill(name);
                }
            }
            0
        }
        Err(e) => neg_errno(e),
    }
}

unsafe extern "C" fn fuse_open(_path: *const c_char, _fi: *mut bindings::fuse_file_info) -> c_int {
    timed!(open);
    0
}

unsafe extern "C" fn fuse_opendir(
    _path: *const c_char,
    _fi: *mut bindings::fuse_file_info,
) -> c_int {
    timed!(opendir);
    0
}

unsafe extern "C" fn fuse_releasedir(
    _path: *const c_char,
    _fi: *mut bindings::fuse_file_info,
) -> c_int {
    timed!(releasedir);
    0
}

unsafe extern "C" fn fuse_read(
    path: *const c_char,
    buf: *mut c_char,
    size: libc::size_t,
    offset: libc::off_t,
    _fi: *mut bindings::fuse_file_info,
) -> c_int {
    timed!(read);
    let core = get_core();
    let buf = std::slice::from_raw_parts_mut(buf as *mut u8, size);
    let open_mode = OpenMode {
        read: true,
        ..OpenMode::default()
    };
    let result = to_path(path)
        .and_then(|path| core.open(path, open_mode))
        .and_then(|file| core.read(&file, offset as u64, buf));
    match result {
        Ok(n) => n as c_int,
        Err(e) => neg_errno(e),
    }
}

/// Copy a symlink target into libfuse's caller buffer, NUL-terminating.
/// Returns the FUSE callback's int result (0 on success).
///
/// Saturates to the buffer's last byte so we never overrun. `size == 0`
/// is treated as a no-op success (libfuse should never pass it, but a
/// underflow on `size - 1` would otherwise trip the kernel stack canary
/// inside libfuse's PATH_MAX-sized linkname buffer).
unsafe fn copy_link_target(buf: *mut c_char, size: libc::size_t, target: &[u8]) -> c_int {
    if size == 0 {
        return 0;
    }
    let to_copy = target.len().min(size - 1);
    ptr::copy_nonoverlapping(target.as_ptr(), buf as *mut u8, to_copy);
    *buf.add(to_copy) = 0;
    0
}

unsafe extern "C" fn fuse_readlink(
    path: *const c_char,
    buf: *mut c_char,
    size: libc::size_t,
) -> c_int {
    timed!(readlink);
    let core = get_core();
    match to_path(path).and_then(|path| core.readlink(path)) {
        Ok(target) => copy_link_target(buf, size, target.as_os_str().as_encoded_bytes()),
        Err(e) => neg_errno(e),
    }
}

unsafe extern "C" fn fuse_statfs(_path: *const c_char, stbuf: *mut libc::statvfs) -> c_int {
    timed!(statfs);
    ptr::write_bytes(stbuf, 0, 1);
    (*stbuf).f_bsize = 512;
    (*stbuf).f_frsize = 512;
    (*stbuf).f_blocks = 0;
    (*stbuf).f_bfree = 0;
    (*stbuf).f_bavail = 0;
    (*stbuf).f_files = 0;
    (*stbuf).f_ffree = 0;
    (*stbuf).f_favail = 0;
    (*stbuf).f_namemax = 255;
    0
}

unsafe extern "C" fn fuse_init(
    _conn: *mut bindings::fuse_conn_info,
    cfg: *mut bindings::fuse_config,
) -> *mut c_void {
    // Set kernel cache timeouts to reduce NFS round-trips.
    // Source files and virtual configs don't change during a build,
    // so aggressive caching is safe.
    if !cfg.is_null() {
        (*cfg).entry_timeout = 300.0; // cache name lookups for 5 min
        (*cfg).attr_timeout = 300.0; // cache file attributes for 5 min
        // negative_timeout MUST be 0 on macFUSE FSKit. With a non-zero
        // value, libfuse converts ENOENT lookups into "negative entry"
        // replies with ino=0 (a Linux kernel convention for caching
        // negative dentries — see fuse_lib_lookup$DARWIN in macFUSE's
        // fuse.c around line 3255). FSKit doesn't honor that convention:
        // it treats ino=0 as a real node and follows up with a GETATTR
        // for nodeid=0, which makes libfuse's get_node() abort with
        // "fuse internal error: node 0 not found".
        (*cfg).negative_timeout = 0.0;
        (*cfg).kernel_cache = 1; // allow kernel to cache file contents
        (*cfg).auto_cache = 1; // invalidate cache when mtime changes
    }

    let ctx = bindings::fuse_get_context();
    (*ctx).private_data
}

unsafe extern "C" fn fuse_destroy(_private_data: *mut c_void) {
    metrics::report();
}

unsafe extern "C" fn fuse_mkdir(path: *const c_char, mode: libc::mode_t) -> c_int {
    timed!(mkdir);
    let core = get_core();
    status(to_path(path).and_then(|path| core.mkdir(path, mode as u32)))
}

unsafe extern "C" fn fuse_unlink(path: *const c_char) -> c_int {
    timed!(unlink);
    let core = get_core();
    status(to_path(path).and_then(|path| core.unlink(path)))
}

/// Remove a directory, along with stale entries that would keep it.
///
/// FUSE-T's NFS caching can leave entries behind (e.g., .DS_Store, ._
/// AppleDouble files), so a directory that isn't empty is emptied and retried.
fn rmdir_with_leftovers(core: &FsCore, path: &Path) -> io::Result<()> {
    match core.rmdir(path) {
        Err(e) if e.raw_os_error() == Some(libc::ENOTEMPTY) => {
            let real = core.writable_output(path, OperationType::Unlink)?;
            for entry in fs::read_dir(&real)?.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    fs::remove_dir_all(&p).ok();
                } else {
                    fs::remove_file(&p).ok();
                }
            }
            core.rmdir(path)
        }
        result => result,
    }
}

unsafe extern "C" fn fuse_rmdir(path: *const c_char) -> c_int {
    timed!(rmdir);
    let core = get_core();
    status(to_path(path).and_then(|path| rmdir_with_leftovers(core, path)))
}

unsafe extern "C" fn fuse_create(
    path: *const c_char,
    mode: libc::mode_t,
    _fi: *mut bindings::fuse_file_info,
) -> c_int {
    timed!(create);
    let core = get_core();
    let open_mode = OpenMode {
        write: true,
        truncate: true,
        ..OpenMode::default()
    };
    let result = to_path(path).and_then(|path| core.create(path, mode as u32, open_mode));
    status(result.map(drop))
}

unsafe extern "C" fn fuse_write(
    path: *const c_char,
    buf: *const c_char,
    size: libc::size_t,
    offset: libc::off_t,
    _fi: *mut bindings::fuse_file_info,
) -> c_int {
    timed!(write);
    let core = get_core();
    let data = std::slice::from_raw_parts(buf as *const u8, size);
    let open_mode = OpenMode {
        write: true,
        ..OpenMode::default()
    };
    let result = to_path(path)
        .and_then(|path| core.open(path, open_mode))
        .and_then(|file| core.write(&file, offset as u64, data));
    match result {
        Ok(()) => size as c_int,
        Err(e) => neg_errno(e),
    }
}

unsafe extern "C" fn fuse_truncate(
    path: *const c_char,
    size: libc::off_t,
    _fi: *mut bindings::fuse_file_info,
) -> c_int {
    timed!(truncate);
    let core = get_core();
    let changes = AttrChanges::size(size as u64);
    status(to_path(path).and_then(|path| core.setattr(path, &changes)))
}

unsafe extern "C" fn fuse_chmod(
    path: *const c_char,
    mode: libc::mode_t,
    _fi: *mut bindings::fuse_file_info,
) -> c_int {
    timed!(chmod);
    let core = get_core();
    let changes = AttrChanges {
        mode: Some(mode as u32),
        ..AttrChanges::default()
    };
    status(to_path(path).and_then(|path| core.setattr(path, &changes)))
}

unsafe extern "C" fn fuse_rename(
    from: *const c_char,
    to: *const c_char,
    _flags: libc::c_uint,
) -> c_int {
    timed!(rename);
    let core = get_core();
    status(to_path(from).and_then(|from| core.rename(from, to_path(to)?)))
}

unsafe extern "C" fn fuse_symlink(from: *const c_char, to: *const c_char) -> c_int {
    timed!(symlink);
    let core = get_core();
    status(to_path(from).and_then(|target| core.symlink(target, to_path(to)?)))
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

unsafe extern "C" fn fuse_access(_path: *const c_char, _mask: c_int) -> c_int {
    timed!(access);
    0 // Allow all access
}

/// Permissive setattr: lets clients (e.g. Buck2) issue chmod/utimens on
/// writable output paths without us forcing libfuse to break the request
/// into individual handlers.
///
/// macFUSE's `fuse_lib_setattr$DARWIN` (fuse.c:3501) tries `op.setattr`
/// first, falls back to per-attr handlers (chmod / chown / truncate /
/// utimens / chflags) on -ENOSYS. We only implement chmod, so a setattr
/// that bundles e.g. mode+utimens crashes the chain at utimens with
/// ENOSYS — which then surfaces to userspace and fails things like
/// Buck2's CACHEDIR.TAG creation. Returning 0 here ("setattr handled it")
/// causes libfuse to skip the per-attr fan-out; libfuse re-reads attrs
/// via getattr afterwards.
unsafe extern "C" fn fuse_setattr(
    _path: *const c_char,
    _attr: *mut bindings::fuse_darwin_attr,
    _to_set: c_int,
    _fi: *mut bindings::fuse_file_info,
) -> c_int {
    0
}

/// Build a `fuse_operations` struct populated with the implemented callbacks.
///
/// `register_readdir = false` leaves the readdir slot null, forcing libfuse
/// (and its FSKit shim) to enumerate directories via LOOKUP-per-entry plus
/// our `getattr`. This is the workaround for the macFUSE-FSKit `readdir`
/// crash tracked in turnkey-4vl.6: under FSKit the filler argument arrives
/// as an opaque token rather than a function pointer, so calling it
/// segfaults regardless of signature. Cache TTLs in `fuse_init`
/// (entry_timeout=300, attr_timeout=300) keep the LOOKUP cost amortized.
pub fn build_operations(register_readdir: bool) -> bindings::fuse_operations {
    let mut ops = bindings::fuse_operations::zeroed();
    ops.getattr = Some(fuse_getattr);
    ops.setattr = Some(fuse_setattr);
    if register_readdir {
        ops.readdir = Some(fuse_readdir);
    }
    ops.open = Some(fuse_open);
    ops.opendir = Some(fuse_opendir);
    ops.releasedir = Some(fuse_releasedir);
    ops.read = Some(fuse_read);
    ops.readlink = Some(fuse_readlink);
    ops.statfs = Some(fuse_statfs);
    ops.access = Some(fuse_access);
    ops.init = Some(fuse_init);
    ops.destroy = Some(fuse_destroy);
    // Write operations (only output mounts are writable, others return EROFS)
    ops.mkdir = Some(fuse_mkdir);
    ops.unlink = Some(fuse_unlink);
    ops.rmdir = Some(fuse_rmdir);
    ops.create = Some(fuse_create);
    ops.write = Some(fuse_write);
    ops.truncate = Some(fuse_truncate);
    ops.chmod = Some(fuse_chmod);
    ops.rename = Some(fuse_rename);
    ops.symlink = Some(fuse_symlink);
    ops
}
