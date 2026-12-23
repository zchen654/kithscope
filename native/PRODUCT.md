# Kithscope native product context

Kithscope is a compact native desktop Kubernetes client for investigating workloads.
The current target is macOS, using NSH 0.10.1 TSX presentation with embedded QuickJS and
a shared Rust Kubernetes core. Linux and Windows are planned, not verified.

The primary task is finding a failing Pod or Deployment, understanding its actual
readiness, conditions, termination history, Events and ownership, and reading its
current or previous logs. Explicit saved Connections select browsing scope; the
app never discovers or connects to a default kubeconfig automatically. Resource
pages, guarded YAML drafts and persistent log sessions retain their original
connection and UID when browsing changes. Rust owns credentials, transport,
persistence, workers, bounded data and privileged operations.

The app supports:

- Pods and Deployments with dedicated views, and every discovered resource type
  through one generic workflow;
- factual inspection and related pages;
- existing-resource YAML validation, review and guarded update, and New
  resource from YAML with a dry-run review;
- a native log reader in the dock and one Logs tab per source (a container, or
  a workload's Pods), up to four sessions;
- Pod shells and Attach;
- port forwarding from inspector Ports, with a Forwards page;
- reviewed resource operations, Node drain, Helm releases and GitOps (Argo CD,
  Flux);
- live usage and usage history where the cluster provides them;
- task help.

It excludes AI, accounts, activation, WebView/DOM and a Node production
runtime.

The [UI design guide](../docs/contributing/UI_DESIGN.md) describes Operate mode, a steady
compact shell, failure-first details, semantic themes, recognizable native
controls and restrained supporting motion.

Source tests,
native verification, independent review and user acceptance are distinct. Spoken
VoiceOver, a physical input method, other platforms and presented-frame timing
remain unverified; no acceptance follows from headless tests or screenshots
alone. Packages are local and ad-hoc signed; no
remote or public publishing is authorized.
