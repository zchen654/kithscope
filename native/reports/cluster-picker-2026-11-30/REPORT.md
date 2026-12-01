# Cluster picker · 2026-11-30

The picker presents one continuous list with the current context first and recently used contexts in order. It pairs context names with small provider labels, puts account and region on the next line, and gives the saved namespace scope its own line. A static cluster glyph identifies the trigger. The only row divider is above Manage connections.

- UI bytecode generation, TypeScript checking, strict workspace Clippy and 12 targeted app tests passed.
- The macOS preview built and its bundle audit passed. The native picker rendered its flat list in both appearances using a synthetic loopback API. Screenshots and the accessibility tree confirmed the current context, recency, inline badges, scope and footer divider. The native search field uses a text placeholder without the mockup’s magnifier.
- Live clusters and spoken VoiceOver were not tested.
