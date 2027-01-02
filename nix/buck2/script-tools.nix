# The registry entries genrules and the rules' own shell scripts run on, by
# store path: the toolchains cell puts them in the genrule and C++ toolchains
# (mappings.nix), and the flake-parts module adds them to the registry. The user
# manual lists them as the tools a genrule command can call by name
# (docs/user-manual/src/workflows/building.md).
[
  "bash"
  "coreutils"
  "diffutils"
  "findutils"
  "gawk"
  "gnugrep"
  "gnused"
]
