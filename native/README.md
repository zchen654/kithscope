# Kithscope native app

Kithscope runs its NSH 0.10 TSX workspace in embedded QuickJS. Rust owns
credentials, transport, persistence, workers, bounded buffers and target
identity. macOS uses AppKit. The experimental Linux and Windows source builds
use GTK 4 and Win32. PR checks build the desktop app and open and close a synthetic workspace on Apple silicon macOS, x86-64 Ubuntu and x64 Windows.
[Workspace architecture](../docs/decisions/0006-native-tsx-workspace.md) ·
[NSH pin](../docs/decisions/0015-nsh-0100-upgrade.md)

## Current state

- **Kithscope Glass UI.** Glass sidebar, tab capsule and menus, a neutral palette,
  status pills, a card Overview, inset inspectors and a two-column Pod page.
  The twelve themes share a [UI design guide](../docs/contributing/UI_DESIGN.md).
- **Pod shells.** A resizable bottom terminal or a retained work tab, bound to the
  original cluster, namespace and Pod UID. Closing a running shell asks first.
- **Port forwarding.** Ports rows in Pod, Deployment, StatefulSet and Service
  inspectors, ⌥⌘F and the row menu's "Forward port…". The Forwards page lists
  running, failed and recent forwards. At most 8 forwards, loopback only.
- **Backend.** The full local backend
  ([ADR 0008](../docs/decisions/0008-complete-local-kubernetes-backend.md)).
  Actions without UI are listed in [frontend-coverage.json](frontend-coverage.json).
- **Unverified:** spoken VoiceOver, a physical input method, presented-frame
  timing, shells and forwarding against a real cluster.

System glass appears only in composited window captures (`screencapture -l`);
in-process pictures draw it as white.

## Layout

| Path | Contents |
|---|---|
| `crates/kithscope-core` | Platform-free rows, queries, sorting, attention rules and bounded log buffers |
| `crates/kithscope-kube` | Kubernetes backend: auth, discovery, watches, inspection, relationships, guarded operations, sessions, metrics, ecosystem and Helm ([README](crates/kithscope-kube/README.md)) |
| `crates/kithscope-app` | The app: workers, shells, forwards, native Rust components, the TSX bridge and the test suites |
| `ui/` | TSX workspace (`Workspace.tsx`, `pages/`, `components/`, `themes/`) compiled ahead of time to `Workspace.qbc` ([README](ui/README.md)) |
| `tools/ui-build`, `tools/ui-compiler` | TSX binding generation and bytecode compilation |
| `tools/packaged-capture` | In-process capture, accessibility, keyboard and IME driver for diagnostic copies ([README](tools/packaged-capture/README.md)) |
| `tools/visual-review` | Loopback fixtures, composited captures, contrast and shell latency ([README](tools/visual-review/README.md)) |
| `scripts/` | `cargo-local`, `build-ui`, `prepare-nsh-0.10`, `package-tsx-macos`, `audit-package`, `verify-offline`, `collect-release-notices.py`, `sample-native-resources`, `kithscope-test-cluster` |
| `dependencies/nsh-0.10` | Pinned NSH provenance and the reviewed Kithscope patch ([README](dependencies/nsh-0.10/README.md)) |
| `third-party/release-notices` | Release notice collection ([README](third-party/release-notices/README.md)) |
| `test-api/`, `test-cluster/`, `non-ui-lab/` | Synthetic TLS API fixtures, the ownership-checked disposable kind cluster and the non-UI lab ([test-api](test-api/README.md), [test-cluster](test-cluster/README.md), [non-ui-lab](non-ui-lab/README.md)) |
| `artifacts/` | Ignored local packages, fixtures and run output |

Product and design contracts: [PRODUCT.md](PRODUCT.md), [UI design guide](../docs/contributing/UI_DESIGN.md).
Backend capabilities and their UI status:
[frontend-coverage.json](frontend-coverage.json).

## First build on Apple silicon

Install Xcode Command Line Tools, Python 3 and rustup. From the repository root,
install the toolchain in `native/rust-toolchain.toml`, then prepare the pinned
NSH source and TypeScript compiler. This one-time bootstrap needs network access
or equivalent files from an existing offline cache.

```sh
rustup toolchain install 1.99.1 --profile minimal --component rustfmt --component clippy
mkdir -p .tools
git clone https://github.com/longbridge/nsh.git .tools/nsh-upstream
git -C .tools/nsh-upstream checkout --detach 138a434c038b0d7604eb8eaf82719aeb882629b2
python3 native/scripts/prepare-nsh-0.10 --source .tools/nsh-upstream
python3 native/scripts/prepare-nsh-0.10 --verify

(
  set -eu
  archive=$(mktemp)
  trap 'rm -f "$archive"' EXIT
  curl -fL https://registry.npmjs.org/@typescript/typescript-darwin-arm64/-/typescript-darwin-arm64-7.0.2.tgz -o "$archive"
  expected='gowzar9MwS/aRWp6f3a4KUqzRjAZjOsmGNCM6LcTgXum+dBfgsBVMN+AgvOCCbguXyick6LJhpBszxMebJ8syA=='
  test "$(openssl dgst -sha512 -binary "$archive" | openssl base64 -A)" = "$expected"
  mkdir -p .tools/typescript-7.0.2
  tar -xzf "$archive" -C .tools/typescript-7.0.2
)
native/scripts/cargo-local fetch --locked
native/scripts/cargo-local fetch --locked --manifest-path tools/ui-compiler/Cargo.toml
```

The preparer verifies the upstream commit, tree, patch and prepared files against
the release manifest. Keep that committed manifest for a first build.

## Experimental desktop source builds

The initial source-build targets are x86-64 Linux and Windows. The repository includes the
compiled TSX workspace. Building the desktop binary uses that bytecode directly.

| Host | Build prerequisites |
| --- | --- |
| Linux | GTK 4.14 or newer, a C/C++ build toolchain, pkg-config, clang and libclang. On Ubuntu 24.04 these include `build-essential pkg-config libgtk-4-dev clang libclang-dev`. Run a graphical session to open the window. |
| Windows | Git Bash, native Python 3.12+, rustup with the x64 MSVC host, Visual Studio C++ Build Tools, Windows SDK and LLVM. Set `LIBCLANG_PATH` to the LLVM `bin` directory if bindgen cannot locate it. |

From a clean checkout, install Rust 1.99.1, clone NSH at the exact revision
below and populate Cargo's cache once. These commands use Bash on Linux or Git
Bash on Windows. The preparer uses the local checkout of the pinned revision.

```sh
rustup toolchain install 1.99.1 --profile minimal --component rustfmt --component clippy
git clone https://github.com/longbridge/nsh.git .tools/nsh-upstream
git -C .tools/nsh-upstream checkout --detach 138a434c038b0d7604eb8eaf82719aeb882629b2
case "$(uname -s)" in MINGW*|MSYS*) py=python ;; *) py=python3 ;; esac
"$py" native/scripts/prepare-nsh-0.10 --source .tools/nsh-upstream
native/scripts/cargo-local fetch --locked
native/scripts/cargo-local build -p kithscope-app --bin kithscope-app --locked --offline
```

For a synthetic first launch, run this from the repository root. Open **Pods**
to see fixture rows. Add `-- --smoke` to close automatically after startup.

```sh
scratch=$(mktemp -d)
KITHSCOPE_SETTINGS_PATH="$scratch/settings.json" KUBECONFIG="$scratch/unused" \
  KITHSCOPE_DEVELOPER_FIXTURES=1 native/scripts/cargo-local run \
  -p kithscope-app --bin kithscope-app --locked --offline
```

## Build, test and package

Run from the repository root. `cargo-local` uses the pinned toolchain
(`rust-toolchain.toml`, project-local `.tools/` if present) and first prepares and
verifies the pinned NSH 0.10 tree plus its reviewed patch, offline.

```sh
# Prepare the macOS disk image builder before the offline build.
python3 -m venv .tools/dmg
.tools/dmg/bin/pip install --only-binary=:all: --require-hashes -r native/assets/macos/dmg-requirements.txt
export PATH="$PWD/.tools/dmg/bin:$PATH"
export CARGO_NET_OFFLINE=true
native/scripts/build-ui
native/scripts/cargo-local test --workspace --locked --offline
native/scripts/cargo-local clippy --workspace --all-targets --locked --offline -- -D warnings
native/scripts/cargo-local build --release --locked --offline -p kithscope-app
python3 native/scripts/package-tsx-macos --output-dir native/artifacts/NEW-NAME
native/scripts/package-dmg-macos --package native/artifacts/NEW-NAME --output native/artifacts/Kithscope.dmg
python3 native/scripts/verify-offline --output-dir native/artifacts/NEW-VERIFY --package native/artifacts/NEW-NAME
```

- `build-ui` regenerates `ui/native.d.ts` and `ui/Workspace.qbc`. Commit both; the
  verifier refuses generated files that differ from source.
- On this machine, timing-based app tests can time out at default parallelism.
  Recent reports use `cargo-local test -p kithscope-app -- --test-threads=3`.
- Packages go in a new directory; existing packages are never overwritten. The
  package records its build inputs, and `audit-package` checks the package
  against the working source.
- `verify-offline` runs bindings, formatting, the workspace tests, four explicit
  loopback cases, Clippy, production feature and notice checks, and the package
  audit. It needs committed source, and the source must not change while it runs.
- The packaged app uses bundle ID `local.kithscope.tsx-workspace` and its own
  settings folder. Signing is ad-hoc; nothing is notarized.

## macOS releases

The first updater-capable release is reserved as v0.1.2. Install its audited DMG
once to bootstrap updates. For a manual upgrade or recovery, quit Kithscope,
mount the current release DMG, and replace Kithscope in Applications. Settings
remain in Application Support.

Set up the GitHub Actions `release` environment under **Settings → Environments**.
Use a Developer ID Application identity from Neutron's Apple Developer team
and an App Store Connect **Team API Key** from the same account.

| Scope | Name | Value |
| --- | --- | --- |
| Release secret | `APPLE_DEVELOPER_ID_P12_BASE64` | Base64-encoded password-protected PKCS#12 export containing the Developer ID Application certificate and its private key. |
| Release secret | `APPLE_DEVELOPER_ID_P12_PASSWORD` | Password for that PKCS#12 export. |
| Release secret | `APPLE_NOTARY_PRIVATE_KEY` | Contents of the App Store Connect Team API Key `.p8` file. |
| Release variable | `APPLE_TEAM_ID` | Neutron's 10-character Apple Developer Team ID. |
| Release variable | `APPLE_NOTARY_KEY_ID` | Key ID for the App Store Connect Team API Key. |
| Release variable | `APPLE_NOTARY_ISSUER_ID` | Issuer ID from App Store Connect. |
| Release secret | `KITHSCOPE_UPDATE_PRIVATE_KEY` | Contents of the Kithscope NSH manifest signing `.secret` file. |
| Repository variable | `KITHSCOPE_UPDATE_PUBLIC_KEY` | Matching NSH manifest signing `.pub` value. |

Keep the public key fixed across releases installed through this updater. A key
change requires a new DMG bootstrap for users trusting the previous key. Keep
the signing key in the release environment and use a disposable `nsh keygen`
key for local verification.

The desktop release workflow uses the version in `native/Cargo.toml`. It signs the app
with Hardened Runtime and a secure timestamp, signs the DMG that contains it,
and submits the DMG once. The runner passes the API key to `notarytool`
from a private temporary file that it deletes after packaging. Apple issues a
ticket for both the image and the enclosed app. The workflow staples the image
and the identical app used for the updater archive. It smoke-tests the mounted DMG and uses `audit-package --dmg
PATH --update-dist PATH` to verify the staples on the final image and the app
extracted from the updater archive.

The same tag builds an unsigned Windows x64 ZIP on Windows and an Ubuntu
24.04 amd64 Debian package on Ubuntu. On fresh runners, CI extracts the ZIP or
installs the Debian package and opens a synthetic workspace from the shipped binary.
The draft waits for all three platforms and includes the DMG, macOS updater archive,
signed macOS update manifest, Windows ZIP, Ubuntu package and combined SHA-256
checksums. Review the complete draft before publishing
it as the latest release. The signed manifest points to the version-specific
archive. To verify it with a prior installation’s trust, add
`--bootstrap-app PATH` to the audit. The archive audit needs OpenSSL 3 or later.

Normal local packages skip update checks. To verify a disposable upgrade, use
`package-tsx-macos --update-fixture 90.0.0 http://127.0.0.1:PORT/latest.json`
and build a second package with a higher fixture version. Supply the disposable
public key through `KITHSCOPE_UPDATE_PUBLIC_KEY`. Launch with an explicit
synthetic `KITHSCOPE_SETTINGS_PATH` and point the loopback feed at the output
from `package-update-macos`.

## Connections and safety

- The app never reads a default kubeconfig or `KUBECONFIG`. A saved connection
  is a remembered kubeconfig file, offering every context in it
  ([ADR 0012](../docs/decisions/0012-remembered-kubeconfig-files.md)); no
  credentials are copied. Connect is always explicit.
- Real-cluster work uses only an environment the user explicitly chose and
  authorized, within the scope they gave (for example read-only). Automated
  writes use the [test cluster](test-cluster/README.md) or the
  [synthetic API](test-api/README.md). Opt-in real-cluster tests are `#[ignore]`:
  owned-cluster tests require `KITHSCOPE_TEST_CLUSTER_UUID`, and read-only tests
  `KITHSCOPE_REAL_READONLY` naming an authorized saved connection.
- Edits use a guarded draft → server dry-run → reviewed Apply flow that rechecks
  UID and resourceVersion ([ADR 0005](../docs/decisions/0005-daily-use-connections-and-edits.md)).
- Sessions and pages keep their original connection, namespace, kind and UID when
  browsing changes. Asynchronous results for obsolete generations are rejected.

## Developer switches

`KITHSCOPE_DEVELOPER_FIXTURES` enables explicit fixture data. `KITHSCOPE_SETTINGS_PATH`
selects an isolated settings file. `KITHSCOPE_FIXTURE_ROWS`, `_NAMESPACES`,
`_PROFILE` and `_WORKLOAD` shape fixture load. `--trace`, `--benchmark`,
`--hydration-probe`, `--client-probe` and `--oversized-log-probe` are diagnostic
entry points. None of them establish native rendering, input or accessibility
behaviour.

## Evidence and limits

- In-process captures are pictures of packaged diagnostic copies against
  synthetic loopback fixtures (`tools/packaged-capture`). Motion and latency
  figures are in-process samples, not presented frames.
- Upstream NSH limits remain: DataTable rows have no accessibility label hook and
  no top content inset, and hidden buttons stay in the key loop (worked around
  with an `Inert` context). Kithscope's NSH fixes are carried as a reviewed patch.
