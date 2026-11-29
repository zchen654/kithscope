# ADR 0006: Native NSH TSX workspace

Date: 5 November 2026
Status: accepted and implemented; this is the app's architecture.

TSX owns the workspace presentation on NSH's macOS backend. Embedded QuickJS is
intentional. The following are not authorized:

- DOM, WebView or Electron;
- GPUI;
- a Node production runtime;
- accounts or AI functionality.

[ADR 0013](0013-nsh-070-upgrade.md) records the NSH pin and how the patched source is verified. TSX is compiled ahead of
time with separate tools (`native/scripts/build-ui`); the compiler and dev
tooling never enter the release package.

Rust retains:

- Kubernetes transport and credentials;
- saved connection references and settings;
- identity and generation guards;
- workers, bounded caches and log buffers;
- guarded edits and operations.

Use typed native components and modules with small bounded read models. Keep
native Rust widgets where they are proven: tables, the code editor, the log
reader and the terminal. Never publish retained logs or whole Kubernetes objects
on each TSX render.

The development package uses its own bundle ID and settings path, with no
automatic migration or connection.

Verify bridge, component and worker safety, release dependency resolution and
package integrity independently of desktop availability. Native captures,
keyboard, selection, IME/VoiceOver and performance require the real platform;
headless results cannot pass them. A locked desktop defers only those checks.
