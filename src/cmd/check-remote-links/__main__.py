#!/usr/bin/env python3
"""Check where links and shell scripts run with the build service on and off.

Builds the targets of this package against a throwaway REAPI executor on this
machine (buildbox, from the flake's nixpkgs), and reads from buck2's event log
where each action ran: links, archives, strips, the scripts that extract
symbols and SONAMEs, genrules (with a Python binary, an
sh_binary and a command_alias), and the
TypeScript, Clippy and Cargo build script actions, which run scripts:

- turnkey.build_service on: remotely, except the link of a target that asks
  for a local one (docs/specs/build-service.md, "Placement");
- off: locally.

buck2 builds a scratch project: this repo's .buckconfig and cells with this
package's sources, and a .buckconfig.local naming the executor. buck2 reads the
executor's address from config files only, and the repo's own daemon and
outputs stay out of it.

The executor's sandbox holds the Nix store, /bin/sh and the action's inputs,
and sets no PATH. An action that looks a tool up on PATH, or starts through
/usr/bin/env, fails there, and buck2 doesn't rerun it locally.

Usage (from the repo root, in the dev shell, on Linux):
    python3 src/cmd/check-remote-links/__main__.py

Exits 0 when every action ran where it should, 1 otherwise.
"""

import contextlib
import json
import os
import socket
import shutil
import subprocess
import sys
import tempfile
import time
from collections.abc import Iterator
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

PACKAGE = "root//src/cmd/check-remote-links"
TARGETS = [
    f"{PACKAGE}:{name}"
    for name in (
        "greeting[static]",
        "greeting[shared]",
        "cxx-binary",
        "cxx-binary-local",
        "rust-library[static][stripped]",
        "rust-binary",
        "rust-test",
        "link-group-binary",
        "merged-python-binary",
        "soname-binary",
        "genrule",
        "own-path-genrule",
        "python-binary-genrule",
        "sh-binary-genrule",
        "command-alias-genrule",
        "typescript-binary",
        "rust-binary[clippy.txt]",
        "build-script-run[out_dir]",
    )
]

# The anonymous targets that extract symbols, as buck2 names them
ANON_SYMBOLS = "_anon_extract_symbol_names_impl_rule"

# (target, action category): the actions that must be seen, all of which run
# remotely with the build service on, except ASKS_FOR_LOCAL
EXPECTED = {
    ("greeting", "archive"),
    ("greeting", "cxx_link"),
    ("greeting", "strip_debug"),
    ("cxx-binary", "cxx_link_executable"),
    ("cxx-binary-local", "cxx_link_executable"),
    ("rust-library", "strip_debug"),
    ("rust-binary", "rustc"),
    ("rust-test", "rustc"),
    ("link-group-binary", "link_groups_undefined_syms"),
    ("link-group-binary", "link_groups_global_syms"),
    ("link-group-binary", "link_groups_undefined_syms_args"),
    ("link-group-binary", "link_groups_dynamic_list"),
    ("merged-python-binary", "omnibus_global_symbol_flags"),
    (ANON_SYMBOLS, "omnibus_undefined_syms"),
    (ANON_SYMBOLS, "omnibus_global_syms"),
    ("merged-python-binary", "omnibus_undefined_symbols"),
    ("merged-python-binary", "omnibus_version_script"),
    ("prebuilt-greeting", "extract_soname"),
    ("genrule", "genrule"),
    ("own-path-genrule", "genrule"),
    ("python-binary-genrule", "genrule"),
    ("sh-binary-genrule", "genrule"),
    ("command-alias-genrule", "genrule"),
    ("typescript-binary", "typescript_compile"),
    ("rust-binary", "clippy"),
    ("build-script-run", "buildscript"),
}
ASKS_FOR_LOCAL = {("cxx-binary-local", "cxx_link_executable")}

REMOTE = "remotely"
LOCAL = "locally"


def nix_bin(package: str) -> Path:
    """The bin/ of a package from the flake's nixpkgs."""
    result = subprocess.run(
        ["nix", "build", "--quiet", "--no-link", "--print-out-paths"]
        + ["--inputs-from", ".", f"nixpkgs#{package}"],
        stdout=subprocess.PIPE,
        check=True,
        text=True,
    )
    return Path(result.stdout.strip()) / "bin"


def free_port() -> int:
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


@contextlib.contextmanager
def executor(state: Path) -> Iterator[str]:
    """A REAPI cache and executor on this machine; yields its address."""
    buildbox = nix_bin("buildbox")
    port = free_port()
    server = subprocess.Popen(
        [
            buildbox / "buildbox-casd",
            f"--bind=127.0.0.1:{port}",
            f"--buildbox-run={buildbox / 'buildbox-run-bubblewrap'}",
            "--runner-arg=--ro-bind-mount=/nix/store:/nix/store",
            "--runner-arg=--ro-bind-mount=/bin/sh:/bin/sh",
            state,
        ],
        # What the runner itself needs; actions don't inherit it
        env={"PATH": str(nix_bin("bubblewrap"))},
    )
    try:
        for _ in range(100):
            if server.poll() is not None:
                raise RuntimeError(f"buildbox-casd exited with {server.returncode}")
            with contextlib.suppress(OSError):
                socket.create_connection(("127.0.0.1", port), timeout=1).close()
                break
            time.sleep(0.1)
        else:
            raise RuntimeError("buildbox-casd doesn't listen")
        yield f"grpc://127.0.0.1:{port}"
    finally:
        server.terminate()
        server.wait()


def make_project(root: Path, build_service: bool, address: str) -> None:
    """A project with this repo's Buck2 config and cells, and only PACKAGE."""
    for name in (".buckconfig", ".buckroot"):
        shutil.copyfile(name, root / name)
    (root / ".buckconfig.local").write_text(
        f"""
[turnkey]
    build_service = {"true" if build_service else "false"}
[buck2_re_client]
    engine_address = {address}
    action_cache_address = {address}
    cas_address = {address}
    tls = false
"""
    )
    (root / ".turnkey").mkdir()
    for cell in Path(".turnkey").iterdir():
        if cell.is_dir() and not cell.is_symlink():
            # tk materialized it, as links into the Nix store. A link to it
            # would take the sandbox through this repo, which it doesn't see.
            shutil.copytree(cell, root / cell, symlinks=True)
        else:
            (root / cell).symlink_to(cell.resolve())
    package = PACKAGE.removeprefix("root//")
    shutil.copytree(package, root / package)


def buck2(root: Path, *args: str) -> subprocess.CompletedProcess:
    # The isolation directory's default, not the dev shell's, which is .turnkey
    env = {k: v for k, v in os.environ.items() if k != "BUCK_ISOLATION_DIR"}
    return subprocess.run(
        ["buck2", *args], cwd=root, env=env, capture_output=True, text=True
    )


def build(root: Path) -> dict[tuple[str, str], set[str]]:
    """Build TARGETS in `root`: (target, category) -> where its actions ran."""
    try:
        result = buck2(root, "build", *TARGETS)
        if result.returncode != 0:
            raise RuntimeError(result.stderr)
        log = buck2(root, "log", "show")
        log.check_returncode()
    finally:
        buck2(root, "kill")

    places: dict[tuple[str, str], set[str]] = {}
    for line in log.stdout.splitlines():
        try:
            action = json.loads(line)["Event"]["data"]["SpanEnd"]["data"][
                "ActionExecution"
            ]
            owner = action["key"]["owner"]
            if "AnonTarget" in owner:
                label = owner["AnonTarget"]["name"]
            else:
                label = owner["TargetLabel"]["label"]
                if label["package"] != PACKAGE:
                    continue
        except (KeyError, TypeError):
            continue
        # One that fell back to local execution ran two commands
        for command in action["commands"]:
            kind = command["details"]["command_kind"]["command"]
            place = REMOTE if "RemoteCommand" in kind else LOCAL
            key = (label["name"], action["name"]["category"])
            places.setdefault(key, set()).add(place)
    return places


def mismatches(
    build_service: bool, places: dict[tuple[str, str], set[str]]
) -> list[str]:
    found = [
        f"{name}: no {category} action ran"
        for name, category in EXPECTED - places.keys()
    ]
    for (name, category), actual in places.items():
        remote = build_service and (name, category) not in ASKS_FOR_LOCAL
        expected = REMOTE if remote else LOCAL
        if actual != {expected}:
            ran = " and ".join(sorted(actual))
            found.append(f"{name}: {category} ran {ran}, expected {expected}")
    return sorted(found)


def check(build_service: bool) -> list[str]:
    mode = f"build_service {'on' if build_service else 'off'}"
    with tempfile.TemporaryDirectory(prefix="check-remote-links-") as scratch:
        state, project = Path(scratch, "executor"), Path(scratch, "project")
        project.mkdir()
        with executor(state) as address:
            make_project(project, build_service, address)
            try:
                found = mismatches(build_service, build(project))
            except RuntimeError as error:
                found = [str(error)]
    return [f"{mode}: {line}" for line in found]


def main() -> int:
    if sys.platform != "linux":
        print("check-remote-links: needs Linux, the only host with a remote executor")
        return 1
    with ThreadPoolExecutor() as pool:
        found = [line for lines in pool.map(check, (True, False)) for line in lines]
    for line in found:
        print(line)
    if found:
        print(f"check-remote-links: {len(found)} mismatch(es)")
        return 1
    print(f"check-remote-links: {len(EXPECTED)} kinds of action ran where they should")
    return 0


if __name__ == "__main__":
    sys.exit(main())
