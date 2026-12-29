---
status: accepted
---

# One FUSE filesystem, on `fuser`, over a core that owns the rest

turnkey-composed had two FUSE implementations: a `fuser` filesystem on Linux and a hand-written libfuse3 FFI on macOS. They shared `FsCore` but used different halves of it, so each lacked what the other had, and a build could not start through the Linux mount ([#141](https://github.com/firefly-engineering/turnkey/issues/141#issuecomment-8039251920)). Since 0.20, `fuser` also mounts through macFUSE's FSKit backend, so one Rust implementation can serve both platforms. So there is one `fuser::Filesystem` implementation, on `fuser` 0.23 or later, and it only translates requests. `FsCore` owns everything that is not FUSE protocol: path resolution, virtual files, exclusions, output mounts and writes, access policy, and the edit overlay.

Linux comes first, since it needs no macFUSE. macOS moves next, and the FFI in `fuse/fuse_t/` is deleted only once a mount works there ([#279](https://github.com/firefly-engineering/turnkey/issues/279)). If `fuser`'s FSKit support fails that check, macOS keeps its FFI over the same core.

Decided in [One FUSE filesystem implementation for Linux and macOS, or two?](https://github.com/firefly-engineering/turnkey/issues/143).

## Considered options

- **The libfuse3 FFI on both platforms.** Rejected: it keeps the unsafe bindings and the libfuse patch, extends them to Linux's different struct layouts, and gives up a working Rust library there.
- **Keep two implementations.** Rejected: every behaviour is written twice, which is how the gaps between them appeared.

## Consequences

- **`FsCore`'s operations are addressed by path within the mount**, which the FFI uses directly. `fuse/inodes.rs` adds the inode numbers and handles that `fuser` needs on top, so an adapter holds neither.
- **Only output mounts and the edit overlay can be written.** Everything else answers `EROFS`, from `FsCore`, instead of from a read-only mount option.
- **The platforms serve cells differently.** Linux serves them as directories, so that the access policy and the edit overlay apply. The macOS FFI serves them as symlinks into the Nix store, which bypasses both. It is an option of `FsCore`, for [#279](https://github.com/firefly-engineering/turnkey/issues/279) to settle for macOS.
- **The macOS FFI keeps two workarounds of its own** until it goes: its `setattr` accepts changes without applying them, and its `rmdir` empties the directory first.
- **The FUSE backend will need macOS 27 and macFUSE 5.5.0** once macOS moves, because `fuser` does. macOS 26 users keep the symlink backend.
- **`fuser` no longer links libfuse**, so the Linux package needs neither it nor `pkg-config`. Mounting still needs `fusermount3`.
