# The type of the registry options: registry, registryExtensions and
# tellerRegistry
#
# A version may throw, and must only fail the shell that selects it. So
# nothing here may be `anything` above the version level: it merges an
# attribute set by evaluating every value in it.
#
# An entry is versioned, { versions = { "<ver>" = <pkg>; }; default = "<ver>"; },
# or a flat package. Definitions in several modules still merge.
{ lib }:

let
  inherit (lib) types;
  # `default`, a string, or `versions`, merged one version at a time: a false
  # `mkIf` on a single version leaves its name, which throws when selected
  field = types.either types.str (types.lazyAttrsOf types.anything);
  # Not lazy, so a false `mkIf` on a field drops it. A flat package is not one
  # of these: defining an entry both ways stays an error.
  versioned = types.addCheck (types.attrsOf field) (entry: !lib.isDerivation entry);
in
types.lazyAttrsOf (types.either types.package versioned)
