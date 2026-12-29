# fuser's build script picks the mount implementation for the target OS. On
# Linux, the only one that depends on it here, that is the pure-Rust one. That
# cfg is all it produces, so the flag stands in for it.
#
# Reference: https://github.com/cberner/fuser/blob/main/build.rs
{ ... }:

{
  rust.fuser.buildScript.skip = true;
  rust.fuser.rustcFlags = [
    "--cfg"
    ''fuser_mount_impl="pure-rust"''
  ];
}
