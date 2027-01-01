load("@prelude//:rules.bzl", "cxx_binary", "cxx_library", "cxx_python_extension", "prebuilt_cxx_library", "python_binary", "rust_binary", "rust_library", "rust_test")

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

# For the targets below: they rely on ELF, and only Linux has a remote executor
LINUX_ONLY = ["config//os:linux"]

# Extracts the symbols of the library's link group
cxx_binary(
    name = "link-group-binary",
    target_compatible_with = LINUX_ONLY,
    srcs = ["main.cpp"],
    auto_link_groups = True,
    link_group_map = [
        ("greeting", [(":greeting", "node", None)]),
    ],
    link_style = "static",
    # The prelude asks the executable for the link group's weak undefined
    # symbols too, and nothing defines the C runtime's
    linker_flags = ["-Wl,-z,undefs"],
    deps = [":greeting"],
)

cxx_python_extension(
    name = "extension",
    target_compatible_with = LINUX_ONLY,
    srcs = ["extension.cpp"],
    base_module = "",
    deps = [":greeting"],
)

# Extracts the symbols of the extension and its dependencies
python_binary(
    name = "merged-python-binary",
    target_compatible_with = LINUX_ONLY,
    main = "main.py",
    native_link_strategy = "merged",
    deps = [":extension"],
)

prebuilt_cxx_library(
    name = "prebuilt-greeting",
    target_compatible_with = LINUX_ONLY,
    exported_headers = ["greeting.h"],
    extract_soname = True,
    header_namespace = "",
    shared_lib = ":greeting[shared]",
)

cxx_binary(
    name = "soname-binary",
    target_compatible_with = LINUX_ONLY,
    srcs = ["main.cpp"],
    link_style = "shared",
    deps = [":prebuilt-greeting"],
)
