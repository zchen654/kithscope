# ADR 0014. Pin NSH 0.9.0

9 December 2026

Superseded on the evaluation branch by [ADR 0015](0015-nsh-0100-upgrade.md).

Kithscope pins the [NSH 0.9.0 release](https://github.com/longbridge/nsh/releases/tag/v0.9.0)
at `24aaed6cad66d4456cbaae5145694dd9c1aafae0`. Both Cargo workspaces
use the same verified 0.9 source and patch.
This supersedes [ADR 0013](0013-nsh-070-upgrade.md).

The upgrade brings upstream AppKit table and text rendering improvements
and reduces work on large layout updates. The compatibility patch keeps
Kithscope's log annotations and reading anchor, pooled table cells,
terminal bounds and input handling, and native accessibility labels.
NSH now includes the [lifted-input lifetime fix](https://github.com/longbridge/nsh/pull/4490)
and its own native regression test. The macOS placeholder path uses
upstream's composition-aware refresh.

The embedded TSX and the Rust application compile against the same
framework version. The macOS comparison uses paired local release builds
on synthetic fixtures and records the results in the
[milestone report](../../native/reports/nsh-090-comparison-2026-12-09/REPORT.md).
