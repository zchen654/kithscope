# Contributing to Kithscope

Start with the [macOS build guide](native/README.md#first-build-on-apple-silicon) or the
[experimental Linux and Windows build guide](native/README.md#experimental-desktop-source-builds).
Once the pinned dependencies are installed, run the workspace tests from the
repository root:

```sh
native/scripts/cargo-local test --workspace --locked --offline
```

Pull requests build the desktop application on standard GitHub-hosted macOS,
Windows and Linux runners with synthetic fixtures. The macOS job also checks
the committed UI bundle and runs the workspace tests.

## Where to make a change

| Area | Where to start |
| --- | --- |
| Screens and controls | [TSX workspace](native/ui/README.md) and [UI design guide](docs/contributing/UI_DESIGN.md) |
| Authentication, watches, sessions, and Kubernetes writes | [Kubernetes backend](native/crates/kithscope-kube/README.md) |
| Resource rows, sorting, filtering, and log buffers | [Shared Rust core](native/crates/kithscope-core/src/) |
| App state, workers, and native components | [Desktop app](native/crates/kithscope-app/src/) |

Use [synthetic fixtures](native/tools/visual-review/README.md) for screenshots
and regressions. A test should never need a contributor’s personal kubeconfig.
For changes to credentials, sessions, or writes, check the
[architecture decisions](docs/decisions/) for the approval and target identity
rules those features rely on.

After changing the UI, regenerate its bindings and bytecode with
`CARGO_NET_OFFLINE=true native/scripts/build-ui`. The
[verification guide](native/README.md#build-test-and-package) covers Clippy,
packaging, and the offline checks.
