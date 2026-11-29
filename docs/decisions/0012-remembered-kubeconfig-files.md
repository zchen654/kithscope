# ADR 0012: Remembered kubeconfig files

Date: 17 November 2026
Status: implemented; native visuals and a real multi-context kubeconfig remain unverified.

## Context

ADR 0005 saved one context per connection: choose a file, pick a context, save.
A kubeconfig with many clusters meant repeating that for each one. Users asked
for every context of their kubeconfig to be listed without that ceremony.

## Decision

- The user adds kubeconfig files (a multi-file picker or a pasted path). Kithscope
  remembers the paths and lists every context in them, grouped by file.
- `~/.kube/config` is read only after the user chooses Use ~/.kube/config. No
  other default location and no `KUBECONFIG` is read.
- Files are read again, off the UI thread, at start, when the Connections page or
  the sidebar picker opens, and on Reload. Reading never runs a credential
  plugin and never connects.
- Per-context preferences (name, namespaces, usage history, a flavour learned
  from the server's version) are saved only for contexts the user edited or
  connected. Contexts can be hidden per file.
- Connect stays explicit; `current-context` is never written; credentials are
  never copied (ADR 0005 otherwise stands).
- Saved connections from before this change bring their file into the list.

## Consequences

- The settings file gains `kubeconfigs` (path, hidden contexts) and
  `recentConnections`; at most 32 files and 256 contexts with preferences.
- Flavour badges are text in a provider tint, not vendor logos, which avoids
  trademark terms.
