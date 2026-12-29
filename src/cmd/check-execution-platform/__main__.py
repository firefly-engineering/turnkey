#!/usr/bin/env python3
"""Check what turnkey's execution platform tells buck2 on each kind of host.

Analyses the platform `.buckconfig` names (build.execution_platforms) with
`turnkey.build_service` unset, on and off, as a Linux and as a macOS host
(buck2's --fake-host), through check.bxl, and compares it with the rules in
docs/specs/build-service.md ("Executor contract", placement):

- off: upstream's platform exactly, local only;
- on, Linux: remote execution, falling back to local only when the
  infrastructure fails; the remote cache is read and written;
- on, macOS: local execution; the remote cache is read and written;
- on: the platform properties are turnkey-os and turnkey-arch alone, the two
  halves of the host's Nix system. They come from the prelude, which Nix built
  for this machine, so --fake-host doesn't change them. Off, buck2 keeps no
  properties, so there are none to compare;
- always: upstream's configuration, so the switch and turnkey's platform
  change no output path.

A value that isn't a bool must fail rather than leave the service off, and
actions must upload by default, which the platform alone can't ask for.

This tests nix/buck2/prelude-extensions/turnkey/platforms through the
providers buck2 reads.

Usage (from the repo root, in the dev shell):
    python3 src/cmd/check-execution-platform/__main__.py

Exits 0 when every case matches, 1 otherwise.
"""

import json
import subprocess
import sys

BXL = "//src/cmd/check-execution-platform/check.bxl:main"
UPSTREAM = "prelude//platforms:default"

# (host, turnkey.build_service) -> the executor's kind in check.bxl
EXPECTED: dict[tuple[str, str | None], str] = {
    ("linux", None): "upstream",
    ("linux", "false"): "upstream",
    ("linux", "true"): "fallback",
    ("macos", None): "upstream",
    ("macos", "false"): "upstream",
    ("macos", "true"): "local-cached",
}


def config(key: str) -> str | None:
    """A value of the repo's .buckconfig."""
    result = subprocess.run(
        ["buck2", "audit", "config", "--style", "json", key],
        stdout=subprocess.PIPE,
        check=True,
        text=True,
    )
    return next(iter(json.loads(result.stdout).values()), None)


def nix_system() -> tuple[str, str]:
    """The CPU and kernel of the Nix system this machine runs."""
    result = subprocess.run(
        ["nix", "eval", "--impure", "--raw", "--expr", "builtins.currentSystem"],
        stdout=subprocess.PIPE,
        check=True,
        text=True,
    )
    arch, os = result.stdout.split("-")
    return arch, os


def analyse(
    platform: str, system: tuple[str, str], host: str, build_service: str | None
) -> subprocess.CompletedProcess:
    arch, os = system
    switch = (
        []
        if build_service is None
        else ["-c", f"turnkey.build_service={build_service}"]
    )
    return subprocess.run(
        [
            "buck2",
            "bxl",
            "--fake-host",
            host,
            *switch,
            BXL,
            "--",
            "--platform",
            platform,
            "--upstream",
            UPSTREAM,
            "--arch",
            arch,
            "--os",
            os,
        ],
        capture_output=True,
        text=True,
    )


def main() -> int:
    found = []

    platform = config("build.execution_platforms")
    if platform is None or platform == UPSTREAM:
        found.append(f"build.execution_platforms is {platform}, not turnkey's")
    if config("buck2.default_allow_cache_upload") != "true":
        found.append("buck2.default_allow_cache_upload isn't true: most actions don't upload")

    if not found:
        system = nix_system()
        for (host, build_service), executor in EXPECTED.items():
            case = f"{host}, build_service {build_service or 'unset'}"
            result = analyse(platform, system, host, build_service)
            if result.returncode != 0:
                found.append(f"{case}: {result.stderr}")
                continue
            actual = json.loads(result.stdout)
            expected = {
                "executor": executor,
                "same_configuration": True,
                "registered": True,
            }
            for name, value in expected.items():
                if actual[name] != value:
                    found.append(f"{case}: {name} is {actual[name]}, expected {value}")

        if analyse(platform, system, "linux", "yes").returncode == 0:
            found.append("build_service yes: accepted, expected an error")

    for line in found:
        print(line)
    if found:
        print(f"check-execution-platform: {len(found)} mismatch(es)")
        return 1
    print(f"check-execution-platform: {platform} matches in {len(EXPECTED)} cases")
    return 0


if __name__ == "__main__":
    sys.exit(main())
