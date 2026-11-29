# Usability audit fixes

The three local usability reviews covered change review, connection consent, recovery, and navigation. All verification uses synthetic data and explicitly selected loopback endpoints.

| Area | Changes and regression cases |
| --- | --- |
| Reviewed operations | Scale uses the server-admitted count and handles a missing count. Restart shows the consequence for paused Deployments. Parameterless actions open their dry-run review directly. Acceptance dismisses the sheet, while failures and uncertain outcomes remain visible. Target details include the UID. Menus use plain verbs and show the applicable direction for paired actions. An accepted toggle wakes the original list subscription so row and inspector health catch up even during watch backoff. |
| Rollback and CronJobs | History excludes the current revision and pages older revisions in descending numeric order. Review compares Pod templates, including changes with the same image. A manual Job name is validated, survives Back, and receives a fresh review after editing. |
| Editors | Built-in and generic editors distinguish clean, dirty, and reviewed states. Reload remains usable on successive clean reads. Leaving a tab and explicitly discarding a draft have separate tests. Inapplicable native editor controls are removed from the macOS accessibility tree. |
| Connections and permissions | First launch opens the kubeconfig picker. An empty approvals store hides Forget. Credential-plugin and provider approvals start unchecked and use separate commands. A watch denial keeps listed rows and exposes details on demand. |
| Overview and navigation | Connection and namespace changes invalidate cached summaries. Warnings match object UIDs, named issues are paged, Events opens a served version, and Pod investigation names its scope. Quick navigation distinguishes connections with the same display name. |
| Logs, Helm and forwarding | The log toolbar distinguishes no matches from no loaded records and offers to clear filters. Both Helm notes surfaces page long Unicode text. Stopping running forwards preserves failed entries and their retry actions. |

## Verification

At application commit `d2fbcc3`, both `native/scripts/cargo-local test --workspace --locked --offline` and its `--release` variant passed 983 tests each. Each run reported 55 configured ignores. Workspace Clippy passed for all targets with `--release --locked --offline`.

The arm64 macOS app and ZIP passed the independent package audit. It checked 292 source inputs, 315 bundle files and notices for 423 third-party packages. The native interaction runner used a separately signed diagnostic copy with byte-identical unsigned executable content. It operated native windows with simulated input and inspected screenshots and the macOS accessibility tree.

Seven packaged routes covered first launch, operations and editing, paired Node actions, Overview and logs, Helm, forwards, and EKS/ACK sign-in. Observed results included a request for 2 replicas admitted as 6, an actionable rollback with 41 revisions, preservation of an edited Job name, an unchecked native checkbox for each credential approval, and failed-forward recovery after Stop all. The Node row and details agreed after Uncordon despite a denied watch. The untouched YAML editor exposed no discard or apply buttons in the accessibility tree. A forward check initially missed a moving port button. The runner now waits for each forward to become active before causing the intentional bind failure.

Checks used isolated settings, synthetic kubeconfigs, local provider executables and loopback servers. Real clusters, real cloud sign-in, and spoken VoiceOver were outside this verification.
