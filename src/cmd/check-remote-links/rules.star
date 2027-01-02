load("@prelude//:rules.bzl", "command_alias", "cxx_binary", "cxx_library", "cxx_python_extension", "filegroup", "genrule", "prebuilt_cxx_library", "python_binary", "rust_binary", "rust_library", "rust_test", "sh_binary")
load("@prelude//rust:cargo_buildscript.bzl", "buildscript_run")
load("@prelude//typescript:typescript.bzl", "typescript_binary")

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

genrule(
    name = "genrule",
    srcs = ["greet.txt"],
    out = "greeting.txt",
    cmd = "mkdir -p $TMP/work && sed s/NAME/genrule/ $SRCS > $TMP/work/greeting && cp $TMP/work/greeting $OUT",
)

# Its PATH replaces the basic tools, for its own command only
genrule(
    name = "own-path-genrule",
    out = "greeting.txt",
    cmd = "echo $PATH > $OUT",
    env = {"PATH": "/nowhere"},
)

python_binary(
    name = "python-binary",
    main = "main.py",
)

genrule(
    name = "python-binary-genrule",
    out = "greeting.txt",
    cmd = "$(exe :python-binary) > $OUT",
)

sh_binary(
    name = "greet",
    main = "greet.sh",
    resources = ["greet.txt"],
)

genrule(
    name = "sh-binary-genrule",
    out = "greeting.txt",
    cmd = "$(exe :greet) > $OUT",
)

# With an env, it runs through its script
command_alias(
    name = "greet-alias",
    env = {"NAME": "alias"},
    exe = ":greet",
)

genrule(
    name = "command-alias-genrule",
    out = "greeting.txt",
    cmd = "$(exe :greet-alias) > $OUT",
)

# With npm dependencies, tsc runs from a script, and so does the layout of
# each package's node_modules
typescript_binary(
    name = "typescript-binary",
    srcs = ["main.ts"],
    main = "main.ts",
    npm_deps = [
        "jsdeps//:@types/lodash",
        "jsdeps//:lodash",
    ],
)

rust_binary(
    name = "build-script",
    srcs = ["build.rs"],
    crate_root = "build.rs",
)

filegroup(
    name = "build-script-manifest",
    srcs = ["build.rs"],
)

# Its build script runs the compiler shims
buildscript_run(
    name = "build-script-run",
    buildscript_rule = ":build-script",
    manifest_dir = ":build-script-manifest",
    package_name = "check-remote-links",
    version = "0.0.0",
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
