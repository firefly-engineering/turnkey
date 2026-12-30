load("@prelude//:rules.bzl", "python_binary")

python_binary(
    name = "check-execution-platform",
    main = "__main__.py",
    visibility = ["PUBLIC"],
)
