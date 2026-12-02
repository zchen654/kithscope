# Desktop identity and installer · 2 December 2026

Changed the shared native launcher title to Kithscope. The macOS bundle identifier and update feed keep their existing values. The standard About panel and the cross-platform Settings page show the version, public project credit, GitHub repository and Apache 2.0 license. The selected Finder design uses an engraved harbor chart, a serif title and a dashed red route between two native drag targets. About keeps the version, author credit, GitHub and Apache 2.0 in one group.

| Check | Result |
|---|---|
| macOS 26.7.3, Apple silicon | On the external LG ULTRAGEAR, the native application menu, About, Hide, Quit and About icon had the production name. The standard About panel exposed the two expected HTTPS link destinations through Accessibility. Opened the compact Settings page and checked both visible controls on the same monitor. |
| macOS packaging | Local ad-hoc preview from the release profile. The package audit checked build inputs, notices, icon and credits. Finder opened the mounted image automatically. On the external monitor the 640 × 406 window showed both icon labels in full. The DMG check verified its background, Finder layout file, Applications link, signature of the enclosed app, architecture and a synthetic launch from the read-only volume. |
| Ubuntu 24.04 ARM64 | Ran the final UI in the OrbStack Linux VM using an Ubuntu container, GTK, Xvfb and Openbox. The window was titled Kithscope. Opened Settings → About through AT-SPI and activated both links. A fixture URI handler recorded the expected repository and license URLs. |
| Windows x64 | The final source and UI passed a GNU-target cross-check. A prior Windows MSVC CI job built and opened a synthetic workspace before these changes. This revision still needs an interactive Windows check. |
| Regression | Workspace suite on the first implementation passed 997 tests with 55 ignored. Re-ran both About and Settings navigation component tests against the final UI. Final macOS workspace Clippy passed with warnings denied. |

This local preview carries version 0.1.2 for comparison with the published build. Production signing, notarization, a published update, spoken VoiceOver/Narrator, Ubuntu amd64 distribution testing and physical Linux or Windows hardware were outside this run. The pinned NSH window model shows the application menu on macOS. Settings → About is the visible entry on Linux and Windows.
