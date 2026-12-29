# rustversion's build script writes out_dir/version.expr, the compiler's
# version as an expression the crate includes. The version is that of the
# rustc in the nixpkgs the cell is built with, the one turnkey's registry
# provides.
#
# shortcut: a registry with another rustc, or a beta or nightly one, gets
# the wrong version; pass the toolchain's rustc in the fixup context when a
# project needs one.
#
# Reference: https://github.com/dtolnay/rustversion/blob/master/build/build.rs
{ lib, ... }:

{
  rust.rustversion.buildScript.generate =
    ctx:
    let
      rustc = ctx.pkgs.rustc.version;
    in
    ''
      cat > "$OUT_DIR/version.expr" << 'RUSTVERSION_EXPR'
      crate::version::Version {
          minor: ${lib.versions.minor rustc},
          patch: ${lib.versions.patch rustc},
          channel: crate::version::Channel::Stable,
      }
      RUSTVERSION_EXPR
    '';
}
