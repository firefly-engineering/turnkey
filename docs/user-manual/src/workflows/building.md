# Building Projects

Turnkey integrates with Buck2 for building projects.

## The tk Command

Use `tk` instead of `buck2` directly. It provides:

- Automatic dependency sync before builds
- A daemon restart when a symlinked cell changed
  ([Symlinked Cells and Plain buck2](../configuration/turnkey-directory.md#symlinked-cells-and-plain-buck2))
- Consistent behavior across the team

```bash
tk build //path/to:target
```

## Common Build Commands

```bash
# Build a specific target
tk build //src/examples/go-hello:go-hello

# Build all targets
tk build //...

# Build with verbose output
tk build //... -v

# Build in release mode
tk build //... -c release
```

## Build Outputs

Build outputs are placed in `buck-out/.turnkey/`:

```
buck-out/
└── .turnkey/
    ├── gen/
    │   └── root/
    │       └── path/to/target/
    └── tmp/
        └── ...
```

**Why `.turnkey`?** The isolation directory starts with a dot so that language tools ignore it:
- Go skips directories starting with `.` when scanning for packages
- Cargo ignores dot-directories
- pytest ignores dot-directories by default

This prevents errors like Go trying to parse generated `.go` files in build outputs, or pytest collecting test files from there.

To find the output path for a specific target:

```bash
tk build //path/to:target --show-output
```

## Tools a genrule Can Call

A `genrule` command runs in bash with a fixed `PATH`, the same on every machine
and on the remote executor. It can call these by name:

| Package | For example |
|---|---|
| bash | `bash` |
| coreutils | `cp`, `mkdir`, `cat`, `sort`, `sha256sum` |
| diffutils | `diff`, `cmp` |
| findutils | `find`, `xargs` |
| gawk | `awk` |
| gnugrep | `grep` |
| gnused | `sed` |

These are the GNU versions on macOS too. Nothing else from the dev shell is on
the `PATH`, `python3`, `jq`, `tar` and `git` included. Name another tool as a
target, which also makes it an input:

```python
genrule(
    name = "config",
    srcs = ["config.in"],
    out = "config.json",
    cmd = "$(exe //tools:render) $SRCS > $OUT",
)
```

A target can replace the `PATH` with its own `env = {"PATH": "..."}`. The
command then finds only what that `PATH` has, without the tools above, and its
directories must be store paths, or a remote build won't have them.

The scripts that `sh_binary` and `command_alias` write put the same tools ahead
of the `PATH` they inherit, so under `tk run` your script still finds yours. The
first line of your own script is yours: `#!/usr/bin/env bash` works locally but
not on the remote executor, which has `/bin/sh` only.

## Skipping Sync

If you know dependencies haven't changed:

```bash
tk --no-sync build //...
```

## Troubleshooting

### Missing Toolchain

If you see "toolchain not found", ensure:
1. The toolchain is declared in `toolchain.toml`
2. You've re-entered the shell after adding it

### Stale Dependencies

If builds fail with missing dependencies:
```bash
tk sync
tk build //...
```
