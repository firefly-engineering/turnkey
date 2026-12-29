# rustix's build script picks its backend and OS-family aliases per target:
# raw syscalls on Linux, where cargo locks linux-raw-sys and no libc for it,
# and the libc backend elsewhere. The flags stand in for it.
#
# Reference: https://github.com/bytecodealliance/rustix/blob/main/build.rs
{ ... }:

{
  rust.rustix = {
    buildScript.skip = true;
    os.linux.rustcFlags = [
      "--cfg"
      "linux_raw_dep"
      "--cfg"
      "linux_raw"
      "--cfg"
      "linux_like"
      "--cfg"
      "linux_kernel"
    ];
    os.macos.rustcFlags = [
      "--cfg"
      "libc"
      "--cfg"
      "apple"
      "--cfg"
      "bsd"
    ];
  };
}
