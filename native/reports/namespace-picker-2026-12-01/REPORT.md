# Namespace picker · 2026-12-01

## Shared namespace scope

Reused the existing per-context scope fix. The TSX app test changed the scope
from Deployments, then added a second namespace from Widgets. The fixture
received scoped Widget and Deployment requests, and visiting Nodes preserved
both selections. AppKit on the local precursor also showed both selections
after navigating Pods, Deployments, Widgets, Nodes, and back to Pods.

## Picker order

Names sort alphabetically, with room for the exact typed name in capped results.
The regression reproduced the jump before the change. In the AppKit diagnostic
copy of the local precursor at 1440 × 900 points, `c2` stayed 30 points above
`c2-dev` at the same coordinates through check and uncheck in light and dark
appearance.

## Build and coverage

The embedded UI build, TypeScript, 20 picker tests, nine live-list tests,
formatting and strict Clippy passed on the branch based on the merged 0.1.2
updater.

The local precursor passed 987 workspace tests with 55 opt-in tests skipped,
along with its Apple silicon package audit. Native checks used a loopback
fixture and AppKit event injection. Live clusters, physical input, IME,
VoiceOver speech, Linux and Windows remain unverified for this change.
