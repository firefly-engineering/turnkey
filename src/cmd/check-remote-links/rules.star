load("@prelude//:rules.bzl", "cxx_binary", "cxx_library", "python_binary", "rust_binary", "rust_library", "rust_test")

python_binary(
    name = "check-remote-links",
    main = "__main__.py",
    visibility = ["PUBLIC"],
)

cxx_library(
    name = "greeting",
    srcs = ["greeting.cpp"],
    exported_headers = ["greeting.h"],
    header_namespace = "",
)

cxx_binary(
    name = "cxx-binary",
    srcs = ["main.cpp"],
    link_style = "static",
    # Runs the toolchain's strip on the library's objects
    prefer_stripped_objects = True,
    deps = [":greeting"],
)

# Asks for a local link, which it must still get with the build service on
cxx_binary(
    name = "cxx-binary-local",
    srcs = ["main.cpp"],
    link_execution_preference = "local",
    link_style = "static",
    deps = [":greeting"],
)

rust_library(
    name = "rust-library",
    srcs = ["lib.rs"],
)

rust_binary(
    name = "rust-binary",
    srcs = ["main.rs"],
)

rust_test(
    name = "rust-test",
    srcs = ["main.rs"],
)
