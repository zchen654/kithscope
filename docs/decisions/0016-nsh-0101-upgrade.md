# ADR 0016. Pin NSH 0.10.1

23 December 2026

Kithscope pins [NSH 0.10.1](https://github.com/longbridge/nsh/releases/tag/v0.10.1)
at `b799cb02bf7b01ffec81b2d2df6b42fee56f9b74`. This supersedes
[ADR 0015](0015-nsh-0100-upgrade.md). The app and bytecode compiler share
the same [verified source tree](../../native/dependencies/nsh-0.10/README.md)
and QuickJS 0.15.1. The release manifest tool uses the same tag and revision.

The port retains signed archive checks, bounded terminal and annotated
Editor behavior, reactive table renderers and accessibility fixes.
The input properties follow the upstream split into `core/props.rs`.
Upstream now keeps component exceptions pending until the host handles them
and tests both detached-view cases. Remove those local overrides so the
native event batch follows the current framework.

See the [local checks](../../native/reports/nsh-0101-2026-12-23/REPORT.md).
