# Kithscope engineering guidance

Read README.md, docs/technical-specification.md, docs/implementation-plan.md and docs/decisions before implementation. The visual and interaction contract lives in docs/contributing/UI_DESIGN.md. Native code belongs in native/.

The repository holds the current state only. When a goal is finished, delete its goal file; its report and Git history are the record. Big visual changes start as a local HTML prototype in the ignored outputs/ directory for review; delete the prototype once it is built and UI_DESIGN.md describes it.

The product uses NSH TSX on the native macOS backend, with embedded QuickJS for presentation and a shared Rust Kubernetes core for later Linux/Windows (ADR 0006). Rust owns credentials, transport, persistence, workers, bounded buffers and target identity. No GPUI, WebView/DOM, Node production runtime, account/activation service or AI functionality.

Deliver runnable milestones and verify them, but keep the record light. Each milestone gets one short `native/reports/<name>-<date>/REPORT.md`: what changed, what was checked with results, and what remains unverified (failed or incomplete gates stay visible there). Delete reports that no longer describe the current state. Do not commit test captures, logs, JSON dumps or packages; run output belongs under the ignored `native/artifacts/` and is deleted once superseded. README media (curated screenshots, the hero animation) are product assets and live in `docs/media/`, made from synthetic fixtures only; the promo video stays out of Git. Reusable verification scripts live in `native/tools/` (`native/tools/visual-review/` for fixtures, composited captures and contrast), never inside a report. Never infer native rendering performance or accessibility from CPU/headless benchmarks; label targets separately from measurements.

Use native/scripts/cargo-local for the pinned toolchain. The ignored .tools installation is project-local and must not enter Git; keep only the toolchains the scripts use there. Pin NSH revisions, commit Cargo.lock and check production feature resolution. Keep test/dev dependencies out of release artifacts.

Never read or connect to a default kubeconfig on your own. Real-cluster work uses only an environment the user explicitly chose and authorized, within the scope they gave (for example read-only). Bound buffers/queues, keep expensive queries off the UI thread, use UID identities and reject asynchronous results for obsolete generations. Sessions retain their original cluster and target.

Run meaningful core/worker tests, actual component tests, clippy and release packaging as applicable. Native UI/IME/VoiceOver and platform support require real-platform checks. A locked Mac is not permission to bypass the lock; continue independent work and record which UI checks remain pending.

Local commits are authorized. No remote/public publishing is authorized. Preserve concurrent edits and scope subagent ownership explicitly.

UI copy is minimal: users know Kubernetes. Do not add explanatory or disclaimer notes; keep only text that changes what the user can do or warns about denied, truncated, stale or failed data. Background refreshes must not blank or flicker known values.
