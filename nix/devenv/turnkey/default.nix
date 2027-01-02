{
  lib,
  config,
  pkgs,
  ...
}:

let
  cfg = config.turnkey;

  # Generate the direnv library script
  direnvLib = import ./direnv-lib.nix { inherit lib pkgs config; };

  # Teller lib for registry resolution (injected via flake-parts module)
  turnkeyLib = cfg.tellerLib;

  registryType = import ../../lib/registry-type.nix { inherit lib; };
in
{
  # Import the Buck2 generation sub-module and its pre-commit hooks
  imports = [
    ./buck2.nix
    ./git-hooks.nix
  ];
  options.turnkey = {
    enable = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = "Enable turnkey toolchain management for this shell";
    };

    declarationFile = lib.mkOption {
      type = lib.types.nullOr lib.types.path;
      default = null;
      description = "Path to toolchain.toml declaration file for this shell";
    };

    # registry and tellerLib are the flake-level ones: the flake-parts module
    # builds the toolchains cell from those, so a shell can't have its own.
    # readOnly, and no default (which would count as a definition), make
    # defining either on a shell an error.
    registry = lib.mkOption {
      type = registryType;
      readOnly = true;
      internal = true;
      description = ''
        Versioned registry mapping toolchain names to version sets, set by the
        flake-parts module. Configure it with turnkey.toolchains.registry,
        registryExtensions or tellerRegistry.
      '';
    };

    tellerLib = lib.mkOption {
      type = lib.types.anything;
      readOnly = true;
      internal = true;
      description = ''
        Teller library, set by the flake-parts module. Configure it with
        turnkey.toolchains.tellerLib.
      '';
    };

    turnkeySources = lib.mkOption {
      type = lib.types.listOf (
        lib.types.submodule {
          options = {
            file = lib.mkOption {
              type = lib.types.str;
              description = "The source file, relative to the project root.";
            };
            hash = lib.mkOption {
              type = lib.types.str;
              description = "The SHA-256 of its content.";
            };
          };
        }
      );
      default = [ ];
      internal = true;
      description = ''
        turnkey's Nix sources the shell was built from, with their content
        hashes (deps-freshness.nix's sourceEntries). The flake-parts module
        sets them in turnkey's own repository only, for use_turnkey to
        re-evaluate the flake when one changed on disk. Empty in a consumer
        project, where turnkey's sources come from the flake input.
      '';
    };
  };

  config = lib.mkIf (cfg.enable && cfg.declarationFile != null) {
    packages = (import ../../lib/toolchain-declaration.nix { inherit lib; }).resolve {
      tellerLib = turnkeyLib;
      inherit (cfg) registry declarationFile;
    };

    # Export direnv library path
    env.TURNKEY_DIRENV_LIB = "${direnvLib}";

    # Redirect Python bytecode cache to .turnkey to keep source tree clean
    # Must be set in enterShell with $PWD since env vars are set at build time
    enterShell = ''
      export PYTHONPYCACHEPREFIX="$PWD/.turnkey/pycache"
    '';
  };
}
