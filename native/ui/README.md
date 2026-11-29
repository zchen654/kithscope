# Native TSX workspace

NSH TSX is compiled ahead of time for the native macOS host. Rust owns transport,
credentials, saved references, guarded drafts, target identity and retained logs.
`Workspace.qbc` is trusted application-owned bytecode embedded in the executable;
never substitute downloaded/user-supplied bytecode. The VM declares only clipboard,
picker and http(s) open-URL capabilities; Kubernetes networking, files and
processes remain in Rust.
The bundle also carries the separate application ID for its engine data/cache scope.

The workspace is:

- `Workspace.tsx`: shell, tabs, sidebar, menus;
- `pages/`: Overview, resource page, generic resource workflow, Pod shell,
  Forwards, Helm (`HelmPage.tsx`), and Settings with Help;
- `components/`: the shared control system (`Controls.tsx`: text styles, motion,
  `Inert`, section tabs, notices, status text, scope header), plus detail, tree,
  schema and resource-operation components, Connections (`Connections.tsx`),
  Go to (`GoTo.tsx`) and the credential sign-in sheet (`SignIn.tsx`);
- `themes/`: theme data.

Visual rules live in the [UI design guide](../../docs/contributing/UI_DESIGN.md). Spoken VoiceOver, a physical input method
and presented-frame timing remain unverified.

Build with `native/scripts/build-ui`, then `native/scripts/cargo-local build
--release --locked -p kithscope-app`. Package in a new directory using
`python3 native/scripts/package-tsx-macos --output-dir native/artifacts/NEW-NAME`.
The candidate uses bundle ID `local.kithscope.tsx-workspace` and its own
`Library/Application Support/Kithscope TSX Workspace/settings.json`. No preferences
or connection references are automatically migrated and Connect stays explicit.

`pages/ResourceWorkflow.tsx` composes bounded facts and commands under a retained
Rust `ResourceWorkflowHost`; native DataTable/Editor/DiffView keep rows and complete
text outside QuickJS. Rust owns accepted connections, target generations, explicit
sensitive values, retained drafts, single-use reviews and original-target
observation. Existing Pods/Deployments/log paths remain available. Provider and
other backend-only features are tracked separately in
[frontend coverage](../frontend-coverage.json), not implied by sidebar navigation.

The build uses two tools because the pinned YAML parser needs smallvec <1.16,
while the full NSH bundler needs >=1.16. `tools/ui-build` describes Rust exports
with declaration text enabled only for tooling. `tools/ui-compiler` has its own
locked dependency workspace, seeded from NSH 0.5.0's release lockfile so all
rolldown 1.2.13 crates agree. It bundles, compiles bytecode and writes declarations
under ignored `.nsh/`. The app's runtime dependency graph contains neither tool.

Type checking uses NSH 0.5.0's native TypeScript compiler pin (no Node runtime).
Install `@typescript/typescript-darwin-arm64` 7.0.2's official npm tarball into
`.tools/typescript-7.0.2/`, retaining its `package/` directory. Verify the tarball
before extraction against the SHA512 below (also in the release's
`crates/nsh-cli/src/check.rs`):

```
gowzar9MwS/aRWp6f3a4KUqzRjAZjOsmGNCM6LcTgXum+dBfgsBVMN+AgvOCCbguXyick6LJhpBszxMebJ8syA==
```

Tarball: https://registry.npmjs.org/@typescript/typescript-darwin-arm64/-/typescript-darwin-arm64-7.0.2.tgz

The author's `nsh` and `nsh-design-guides` skills are installed locally. They
postdate 0.5.0; the pinned source and generated types decide exact APIs.
