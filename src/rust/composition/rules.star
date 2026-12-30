# composition - CompositionBackend trait for FUSE and symlink backends
load("@prelude//:rules.bzl", "rust_library", "rust_test")

# Base library without optional features
rust_library(
    name = "composition",
    srcs = glob(["src/**/*.rs"]),
    edition = "2024",
    deps = [
        "//src/rust/nix-eval:nix-eval",
        "rustdeps//vendor/dirs:dirs",
        "rustdeps//vendor/libc:libc",
        "rustdeps//vendor/log:log",
        "rustdeps//vendor/serde:serde",
        "rustdeps//vendor/serde_json:serde_json",
        "rustdeps//vendor/sha2:sha2",
        "rustdeps//vendor/thiserror:thiserror",
        "rustdeps//vendor/toml:toml",
    ],
    visibility = ["PUBLIC"],
)

# Full-featured library with FUSE and watcher support
# - Linux: uses fuser crate (feature="fuse")
# - macOS: uses direct libfuse3 FFI (feature="fuse-t")
# Sync writes the features and deps these Cargo features expand to.
rust_library(
    name = "composition-full",
    crate = "composition",  # Keep the original crate name for imports
    srcs = glob(["src/**/*.rs"]),
    edition = "2024",
    cargo_features = ["watcher"] + select({
        "config//os:linux": ["fuse"],
        "config//os:macos": ["fuse-t"],
    }),
    exported_linker_flags = select({
        "config//os:linux": [],
        "config//os:macos": [
            "-L/usr/local/lib",
            "-lfuse3",
        ],
    }),
    # notify is pinned to the version notify-debouncer-mini depends on
    deps = [
        "//src/rust/nix-eval:nix-eval",
        "rustdeps//vendor/dirs:dirs",
        "rustdeps//vendor/libc:libc",
        "rustdeps//vendor/log:log",
        "rustdeps//vendor/notify-debouncer-mini:notify-debouncer-mini",
        "rustdeps//vendor/notify@8.2.0:notify",
        "rustdeps//vendor/serde:serde",
        "rustdeps//vendor/serde_json:serde_json",
        "rustdeps//vendor/sha2:sha2",
        "rustdeps//vendor/thiserror:thiserror",
        "rustdeps//vendor/toml:toml",
    ] + select({
        "config//os:linux": ["rustdeps//vendor/fuser:fuser"],
        "config//os:macos": [],
    }),
    visibility = ["PUBLIC"],
    features = ["watcher"] + select({
        "config//os:linux": ["fuse"],
        "config//os:macos": ["fuse-t"],
    }),
)

rust_test(
    name = "composition-test",
    srcs = glob(["src/**/*.rs"]),
    edition = "2024",
    deps = [
        "//src/rust/nix-eval:nix-eval",
        "rustdeps//vendor/dirs:dirs",
        "rustdeps//vendor/libc:libc",
        "rustdeps//vendor/log:log",
        "rustdeps//vendor/serde:serde",
        "rustdeps//vendor/serde_json:serde_json",
        "rustdeps//vendor/sha2:sha2",
        "rustdeps//vendor/thiserror:thiserror",
        "rustdeps//vendor/toml:toml",
        "rustdeps//vendor/tempfile:tempfile",
    ],
)

# The same tests with the FUSE backend and the watcher compiled in
rust_test(
    name = "composition-full-test",
    srcs = glob(["src/**/*.rs"]),
    edition = "2024",
    cargo_features = ["watcher"] + select({
        "config//os:linux": ["fuse"],
        "config//os:macos": ["fuse-t"],
    }),
    linker_flags = select({
        "config//os:linux": [],
        "config//os:macos": [
            "-L/usr/local/lib",
            "-lfuse3",
            # libfuse3's install name is @rpath/libfuse3.4.dylib
            "-Wl,-rpath,/usr/local/lib",
        ],
    }),
    deps = [
        "//src/rust/nix-eval:nix-eval",
        "rustdeps//vendor/dirs:dirs",
        "rustdeps//vendor/libc:libc",
        "rustdeps//vendor/log:log",
        "rustdeps//vendor/notify-debouncer-mini:notify-debouncer-mini",
        "rustdeps//vendor/notify@8.2.0:notify",
        "rustdeps//vendor/serde:serde",
        "rustdeps//vendor/serde_json:serde_json",
        "rustdeps//vendor/sha2:sha2",
        "rustdeps//vendor/thiserror:thiserror",
        "rustdeps//vendor/toml:toml",
        "rustdeps//vendor/tempfile:tempfile",
    ] + select({
        "config//os:linux": ["rustdeps//vendor/fuser:fuser"],
        "config//os:macos": [],
    }),
    features = ["watcher"] + select({
        "config//os:linux": ["fuse"],
        "config//os:macos": ["fuse-t"],
    }),
)

# Integration tests
rust_test(
    name = "integration-tests",
    srcs = ["tests/integration_tests.rs"],
    edition = "2024",
    deps = [
        ":composition",
        "rustdeps//vendor/tempfile:tempfile",
    ],
)

# Tests through a real FUSE mount. They have nothing to test on macOS.
rust_test(
    name = "fuse-mount-tests",
    srcs = ["tests/fuse_mount.rs"],
    crate_root = "tests/fuse_mount.rs",
    edition = "2024",
    cargo_features = select({
        "config//os:linux": ["fuse"],
        "config//os:macos": [],
    }),
    # They pass without testing anything where FUSE is missing, which isn't
    # part of a result key
    labels = ["no-test-cache"],
    deps = [
        ":composition-full",
        "rustdeps//vendor/tempfile:tempfile",
    ],
    features = select({
        "config//os:linux": ["fuse"],
        "config//os:macos": [],
    }),
)
