# Prelude Extensions

This document covers how to add custom Buck2 rules to the prelude and the various customization approaches available.

## Overview

The Buck2 prelude is a collection of Starlark rules that provide build functionality for various languages (Go, Rust, Python, C++, etc.). It's the "standard library" of build rules that ships with Buck2.

Prelude extensions live in `nix/buck2/prelude-extensions/`. They're copied into the prelude during the Nix build.

## Directory Structure

```
nix/buck2/prelude-extensions/
└── mylang/
    ├── providers.bzl     # Provider definitions
    ├── toolchain.bzl     # Toolchain rule
    ├── mylang_library.bzl
    ├── mylang_binary.bzl
    └── mylang.bzl        # Convenience exports
```

## Creating an Extension

### 1. Create Provider

`providers.bzl`:

```python
MylangToolchainInfo = provider(
    doc = "Mylang toolchain information.",
    fields = {
        "compiler": provider_field(typing.Any, default = None),
    },
)

MylangLibraryInfo = provider(
    doc = "Information about a mylang library.",
    fields = {
        "output": provider_field(typing.Any, default = None),
    },
)
```

### 2. Create Toolchain Rule

`toolchain.bzl`:

```python
load(":providers.bzl", "MylangToolchainInfo")

def _system_mylang_toolchain_impl(ctx):
    compiler_path = ctx.attrs.compiler_path
    return [
        DefaultInfo(),
        MylangToolchainInfo(
            compiler = RunInfo(args = cmd_args(compiler_path)),
        ),
    ]

system_mylang_toolchain = rule(
    impl = _system_mylang_toolchain_impl,
    attrs = {
        "compiler_path": attrs.string(
            doc = "Path to the mylang compiler binary",
        ),
    },
    is_toolchain_rule = True,
    doc = "System-provided mylang toolchain.",
)
```

### 3. Create Build Rules

`mylang_binary.bzl`:

```python
load(":providers.bzl", "MylangToolchainInfo")

def _mylang_binary_impl(ctx):
    toolchain = ctx.attrs._toolchain[MylangToolchainInfo]
    out = ctx.actions.declare_output(ctx.label.name)

    ctx.actions.run(
        cmd_args(
            toolchain.compiler.args,
            ctx.attrs.srcs,
            "-o",
            out.as_output(),
        ),
        category = "mylang_compile",
        identifier = ctx.label.name,
    )

    return [
        DefaultInfo(default_output = out),
        RunInfo(args = cmd_args(out)),
    ]

mylang_binary = rule(
    impl = _mylang_binary_impl,
    attrs = {
        "srcs": attrs.list(
            attrs.source(),
            doc = "Source files to compile",
        ),
        "_toolchain": attrs.toolchain_dep(
            default = "toolchains//:mylang",
            providers = [MylangToolchainInfo],
        ),
    },
    doc = "Build a mylang executable.",
)
```

### 4. Export Rules

`mylang.bzl`:

```python
load(":mylang_binary.bzl", _mylang_binary = "mylang_binary")
load(":mylang_library.bzl", _mylang_library = "mylang_library")
load(":toolchain.bzl", _system_mylang_toolchain = "system_mylang_toolchain")
load(":providers.bzl", _MylangToolchainInfo = "MylangToolchainInfo")

mylang_binary = _mylang_binary
mylang_library = _mylang_library
system_mylang_toolchain = _system_mylang_toolchain
MylangToolchainInfo = _MylangToolchainInfo
```

### 5. Add Toolchain Mapping

Edit `nix/buck2/mappings.nix`:

```nix
mylang = {
  skip = false;
  targets = [{
    name = "mylang";
    rule = "system_mylang_toolchain";
    load = "@prelude//mylang:toolchain.bzl";
    visibility = [ "PUBLIC" ];
    dynamicAttrs = registry: {
      compiler_path = "${registry.mylang}/bin/mylang";
    };
  }];
  implicitDependencies = [ ];
  runtimeDependencies = [ ];
};
```

## Building

Extensions are included when you rebuild the prelude:

```bash
git add nix/buck2/prelude-extensions/mylang/
nix build .#turnkey-prelude
```

## Customization Approaches

### Approach 1: Extension Cell Pattern

Create a separate cell for custom rules alongside the standard prelude:

```
project/
├── prelude/           # Standard prelude (submodule or external)
├── prelude-custom/    # Custom extensions
│   ├── BUCK
│   ├── platforms/
│   ├── toolchains/
│   └── rules/
└── .buckconfig
```

```ini
[cells]
prelude = prelude
prelude-custom = prelude-custom

[external_cells]
prelude = bundled

[build]
execution_platforms = prelude-custom//platforms:default
```

**Pros:**
- Clean separation of concerns
- Can still use bundled prelude for core rules
- Easy to track what's custom vs standard
- No fork maintenance burden

**Cons:**
- Two cells to manage
- Must understand which rules come from where

### Approach 2: Custom Rules Outside Prelude

Define rules anywhere in your project - they don't need to be in the prelude:

```python
# rules/my_rules.bzl
def my_custom_rule_impl(ctx):
    # Implementation
    pass

my_custom_rule = rule(
    impl = my_custom_rule_impl,
    attrs = {
        "src": attrs.source(),
        "deps": attrs.list(attrs.dep()),
    },
)
```

```python
# BUCK
load("//rules:my_rules.bzl", "my_custom_rule")

my_custom_rule(
    name = "my_target",
    src = "input.txt",
)
```

**Pros:**
- No prelude modification needed
- Explicit `load()` makes dependencies clear
- Rules live with the project

**Cons:**
- Must use explicit `load()` statements
- Not globally available like prelude rules

### Approach 3: Nix-Backed Prelude Cell (Recommended)

This is Turnkey's recommended approach. The prelude Nix derivation:

1. **Fetches upstream prelude** from buck2-prelude repository
2. **Applies turnkey patches** for customizations
3. **Adds custom rules** from `nix/buck2/prelude-extensions/`

```nix
# nix/buck2/prelude.nix
{ pkgs, lib }:

let
  upstreamPrelude = pkgs.fetchFromGitHub {
    owner = "facebook";
    repo = "buck2-prelude";
    rev = "...";  # Pinned commit
    hash = "sha256-...";
  };
in
pkgs.runCommand "turnkey-prelude" {} ''
  cp -r ${upstreamPrelude} $out
  chmod -R u+w $out

  # Apply turnkey patches
  patch -d $out -p1 < ${../patches/prelude/nix-integration.patch}

  # Add custom rules
  cp -r ${./prelude-extensions}/* $out/
''
```

**Advantages:**

| Aspect | Extension Cell | Nix-backed Prelude |
|--------|---------------|-------------------|
| Downstream repo size | Adds `prelude-custom/` dir | No additional files |
| Maintenance location | Each downstream repo | Centralized in turnkey |
| Update mechanism | Manual sync | Nix flake update |
| Consistency | Can diverge | All repos use same prelude |

### Approach 4: Forked Prelude

Maintain a fork of the Buck2 prelude with your modifications.

```ini
[external_cells]
prelude = git

[external_cell_prelude]
git_origin = https://github.com/your-org/buck2-prelude-fork.git
commit_hash = your-fork-commit-hash
```

**Pros:**
- Complete control over all rules
- Can modify any prelude behavior

**Cons:**
- Significant maintenance burden
- Must track upstream changes
- Risk of divergence from upstream

## Prelude Version Compatibility

The Buck2 binary and its prelude must be version-matched. Using a mismatched prelude can cause cryptic Starlark errors.

### Symptoms

| Error | Likely Cause |
|-------|--------------|
| "Unexpected parameter named `X`" | Prelude too new |
| "Missing named-only parameter `X`" | Prelude too old |

### How turnkey keeps them matched

Turnkey ships one pinned buck2 release
([ADR 0002](https://github.com/firefly-engineering/turnkey/blob/main/docs/adr/0002-turnkey-owns-the-buck2-version.md)). Its record in
`nix/buck2/buck2-source.nix` names the release date, which is the version key of
both toolbox's `buck2` and `buck2-prelude`. It also holds the prelude commit
the release was built with, taken from the release's `prelude_hash` asset.
Evaluation fails if toolbox's prelude for that date is a different commit, so a
mismatched pair can't be built. Fix a wrong entry in toolbox, not in turnkey.

The binary, the prelude and turnkey's patches for it (`nix/patches/prelude/*.patch`)
move together, in the change that bumps the pin.

## Existing Extensions

Turnkey includes these prelude extensions:

- `typescript/` - TypeScript compiler integration
- `mdbook/` - Documentation builder
- `jsonnet/` - Jsonnet rules
- `solidity/` - Solidity rules
- `test_caching/` - What a test rule calls to have its results reused
- `turnkey/platforms/` - turnkey's execution platform (below)

### The execution platform

`prelude//turnkey/platforms:host` is the generated `.buckconfig`'s
`build.execution_platforms`. It is upstream's `prelude//platforms:default` with
another executor config, chosen by one buckconfig value,
`turnkey.build_service`:

| `turnkey.build_service` | Linux host | macOS host |
|---|---|---|
| `false` (default) | local only, no remote cache | the same |
| `true` | remote execution, and local when the service can't run the action; remote cache read and written | local execution; remote cache read and written |

- **Fallback, not racing.** An action runs locally only if remote execution
  hit an infrastructure error, or if its rule or target keeps it local
  (`local_only`, `prefer_local`). An action that ran remotely and failed has
  failed.
- **Links and archives run remotely too.** Upstream's `system_cxx_toolchain`
  keeps C and C++ links and archives, and the `rustc` action that links a Rust
  binary, on the client; a prelude patch leaves them to the platform. A C++
  target gets a local link with `link_execution_preference = "local"`.
- **Genrules and rule scripts use store paths.** This covers the rules
  turnkey's toolchains serve, not upstream's for other languages, such as
  JavaScript bundles. The genrule and C++ toolchains each have a `bash` and a `script_path`, from the registry's `bash`,
  `coreutils`, `diffutils`, `findutils`, `gawk`, `gnugrep` and `gnused`. An
  action that runs bash itself declares `script_path` as its `PATH`. A script
  launched by its own path names that bash in its first line, and puts
  `script_path` ahead of the `PATH` it inherits. A rule that writes a script
  adds `script_shell_attrs()` to its attributes and starts the script with
  `get_rule_script_shell(ctx).header`, both from
  `@prelude//utils:script_shell.bzl`; never with `#!/usr/bin/env bash`.
- **The switch is explicit.** `[buck2_re_client]` says where a service is, not
  that builds use it: the test result cache writes that section too.
- **The output paths don't change.** The platform keeps upstream's label and
  configuration, because buck2 puts their hash in the output paths of every
  tool built to run in an action.
- **Two platform properties.** `remote_execution_properties` are `turnkey-os`
  and `turnkey-arch`, the host's kernel and CPU as Nix names them (`linux`,
  `aarch64`), and nothing else
  ([ADR 0014](https://github.com/firefly-engineering/turnkey/blob/main/docs/adr/0014-the-build-environment-stays-out-of-action-keys.md)).
  With the switch on, they are part of every build action's key, so an action
  that names no store path still gets a key of its own on each OS and CPU.
  (Cached tests run on an executor of their own, without the properties; their
  pinned `PATH` holds store paths, which differ per system.) The values come from
  `turnkey/platforms/nix_host.bzl`, which `nix/buck2/prelude.nix` generates
  from `stdenv.hostPlatform`; without that file nothing builds.
- **With the switch off, buck2 drops the properties**, so the action digests it
  reports lack them and differ from those with the switch on. That loses no
  result: buck2 stores none under those digests, and while its daemon runs it
  finds what it already built by command line and inputs.
- **Uploads need two settings.** The platform allows them, and
  `buck2.default_allow_cache_upload`, which the generated `.buckconfig` sets
  with turnkey's prelude, makes them the default for actions that don't say.
  With the switch off the platform allows none. An action that says
  `allow_cache_upload = False` is never uploaded when it ran locally:
  upstream's rules do so for C and C++ compiles, for genrules that aren't
  `local_only` or `prefer_local`, for Python binaries and for clippy.

A prelude of the consumer's own (`buck2.prelude.path`) doesn't have the
target, so it keeps `prelude//platforms:default`. The FUSE composition layout
(`src/rust/composition/src/layout.rs`) looks for the target in the prelude it
serves, and does the same.

After changing the platform, compare what buck2 sees with this table:

```bash
python3 src/cmd/check-execution-platform/__main__.py
```

To see where links, archives, strips, genrules and the rules' shell scripts
really run, build a few targets against a throwaway executor on this machine
(Linux only). Its sandbox has no `PATH` and no `/usr/bin/env`, so it also
catches a tool that isn't named by store path:

```bash
python3 src/cmd/check-remote-links/__main__.py
```

## When to Customize

Consider prelude customization when:

1. **Built-in rules don't support your workflow** - e.g., Nix-specific build patterns
2. **You need enhanced toolchain control** - beyond what system toolchains provide
3. **Platform definitions need modification** - custom constraint values
4. **You're integrating with external systems** - CI/CD, remote execution

## References

- [Buck2 External Cells Documentation](https://buck2.build/docs/users/advanced/external_cells/)
- [Buck2 Writing Rules](https://buck2.build/docs/rule_authors/writing_rules/)
- [Buck2 Writing Toolchains](https://buck2.build/docs/rule_authors/writing_toolchains/)
- [Buck2 Prelude Repository](https://github.com/facebook/buck2-prelude)
