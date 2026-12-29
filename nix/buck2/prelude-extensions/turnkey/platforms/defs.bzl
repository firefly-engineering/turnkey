# Copyright (c) Firefly Engineering and affiliates.
#
# This source code is licensed under the MIT license found in the
# LICENSE file in the root directory of this source tree.

"""turnkey's execution platform: where build actions run.

The generated .buckconfig's `build.execution_platforms` names the `host`
target, in place of upstream's `prelude//platforms:default`. The one switch is
`turnkey.build_service`: off (the default), actions run locally and no cache
is involved, exactly as on upstream's platform; on, they use the build service
under the placement rules of docs/specs/build-service.md ("Executor
contract"). `[buck2_re_client]` alone turns nothing on, since the test result
cache writes it too (test_caching.bzl).
"""

def _executor_config(build_service: bool, has_executor: bool) -> CommandExecutorConfig:
    # Every field but the three that enable something is the same with the
    # switch on and off. In particular, remote_execution_properties enters
    # action keys, so it must never depend on the switch. buck2 itself drops
    # the properties when neither remote execution nor the remote cache is
    # enabled: once they aren't empty, the digests it reports with the switch
    # off lack them.
    return CommandExecutorConfig(
        local_enabled = True,
        remote_enabled = build_service and has_executor,
        remote_cache_enabled = build_service,
        # Which results others may read is the service's business, not a
        # client's setting (docs/adr/0016-clients-never-write-results-that-anyone-else-reads.md)
        allow_cache_uploads = build_service,
        remote_execution_properties = {},
        # buck2's own default, which it requires spelled out for remote
        # execution
        remote_execution_use_case = "buck2-default",
        # Together: remote first, and local only after remote execution
        # failed to run the action. buck2's other hybrid levels either race
        # the two or never fall back.
        use_limited_hybrid = True,
        allow_limited_hybrid_fallbacks = True,
        # An action that ran and failed has failed: rerunning it locally
        # would hide what it does wrong remotely
        allow_hybrid_fallbacks_on_failure = False,
    )

def _execution_platform_impl(ctx: AnalysisContext) -> list[Provider]:
    base = ctx.attrs.base[ExecutionPlatformInfo]
    registration = ctx.attrs.base[ExecutionPlatformRegistrationInfo]

    # Only the executor config is turnkey's. buck2 hashes the label, the constraints
    # and the marker into the execution configuration, which is part of the
    # output path, and so of the action key, of everything built to run in an
    # action. The label is therefore upstream's too, although buck2 then
    # names upstream's target in its messages.
    platform = ExecutionPlatformInfo(
        label = base.label,
        configuration = base.configuration,
        executor_config = _executor_config(ctx.attrs.build_service, ctx.attrs.has_executor),
    )

    return [
        DefaultInfo(),
        platform,
        ExecutionPlatformRegistrationInfo(
            platforms = [platform],
            exec_marker_constraint = registration.exec_marker_constraint,
        ),
    ]

execution_platform = rule(
    impl = _execution_platform_impl,
    attrs = {
        "base": attrs.dep(
            providers = [ExecutionPlatformInfo, ExecutionPlatformRegistrationInfo],
            doc = "The platform to run on, whose executor config is replaced",
        ),
        "build_service": attrs.bool(doc = "Whether to use the build service"),
        "has_executor": attrs.bool(doc = "Whether the build service has an executor for this platform"),
    },
    doc = "An execution platform that uses the build service when it is on.",
)

def build_service_enabled() -> bool:
    """Whether this repo's builds use the build service (`turnkey.build_service`)."""
    value = read_root_config("turnkey", "build_service", "false")
    if value not in ("true", "false"):
        fail("turnkey.build_service must be true or false, not `{}`".format(value))
    return value == "true"
