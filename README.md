<p align="center">
  <img src="native/assets/app-icon/Kithscope.png" width="112" alt="Kithscope app icon">
</p>

<h1 align="center">Kithscope</h1>

<p align="center">
  <strong>A native Kubernetes desktop client.</strong><br>
  Find a failing workload, follow its logs, and review changes before applying them.
</p>

<p align="center">
  macOS · Windows and Ubuntu (experimental) · <a href="https://zchen654.github.io/kithscope/">Website</a> · <a href="#install">Install</a> · <a href="LICENSE">Apache-2.0</a>
</p>

<p align="center">
  <img src="docs/media/hero.webp" width="880" alt="Kithscope on a synthetic cluster of 10,000 Pods: rows updating live, a failing Pod's inspector explaining why it crashes, and a log stream searched while it runs">
</p>

## Install

Choose a package from [GitHub Releases](https://github.com/zchen654/kithscope/releases).

| Platform | Install |
| --- | --- |
| macOS 14+, Apple silicon | Open the DMG and drag Kithscope into Applications. See the release notes for the build's signing and notarization status. |
| Windows x64 · experimental | Extract the ZIP, then open `Kithscope.exe`. The executable is unsigned. |
| Ubuntu 24.04 amd64 · experimental | Install the downloaded package with `sudo apt install ./Kithscope-*-ubuntu24.04-amd64.deb`, then launch Kithscope from the applications menu. |

On macOS, open **Settings → About** to check for updates. Download the
update and choose **Restart to update** when ready. You can also install the
latest DMG over an earlier version.

### Build from source

Linux and Windows have [experimental source builds](native/README.md#experimental-desktop-source-builds).
For macOS, use the steps below.

Follow the [first-build setup](native/README.md#first-build-on-apple-silicon)
once to install the pinned dependencies. Then run from the repository root:

```sh
CARGO_NET_OFFLINE=true python3 native/scripts/package-tsx-macos --output-dir native/artifacts/my-build
open native/artifacts/my-build/Kithscope.app
```

## Connect to a cluster

In **Clusters**, choose **Import kubeconfig** (⌘O on macOS), drop a file,
or choose **Connect to cloud**. Search with ⌘K, use ↑ and ↓ to check the
connection details, then press Return to connect.

- A self-contained certificate or token file works without a CLI. A file with
  an `exec` entry needs the named helper. Review the command before it runs.
- Use an existing AWS, Azure, Google, Tencent, Alibaba, Oracle or DigitalOcean
  CLI to find a cluster. Review the discovery and credential commands separately.
- [Browser sign-in](docs/decisions/0017-cloud-connections.md) is experimental.
  Google and Microsoft require your own desktop client registration. DigitalOcean
  supports public client registration for token-based DOKS clusters.

Open the cluster switcher in the sidebar to change connections. Choose
**All clusters** for the full list or **Manage connections** to edit sources.
Open **Cluster** to browse nodes, namespaces and other cluster-wide resources.

## Working with a cluster

The overview shows readiness, resource usage, and recent warnings. Open a Pod
to see which container is waiting or restarting, then follow its logs without
losing your place in the list. The demo above uses 10,000 synthetic Pods
across 120 namespaces.

Click **Memory**, **CPU** or **Restarts** to put the highest values first
across the filtered list. Click again to reverse the order and a third time
to reset it. Drag a column divider to resize it.

The Mac app uses AppKit and a Rust Kubernetes core. It connects directly to your
API server and requires no Kithscope account.

Lists mark stale, incomplete, or permission-denied data. When you edit a resource,
Kithscope shows the API server’s dry-run result for review. Logs, shells, and
port forwards keep their original target as you browse.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/media/overview-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="docs/media/overview-light.png">
  <img src="docs/media/overview-dark.png" width="100%" alt="Overview of a synthetic 10,000-Pod cluster: nodes, Pods, Deployments, what needs attention and recent warnings">
</picture>

## What it does

<table>
  <tr>
    <td width="50%"><img src="docs/media/inspector.png" alt="The inspector beside the Pods list, explaining that a container keeps crashing"></td>
    <td width="50%"><img src="docs/media/logs.png" alt="The log reader streaming a Pod's logs"></td>
  </tr>
  <tr>
    <td><strong>Inspect.</strong> Pods, workloads and every discovered resource
    type, with the reason a Pod needs attention, Events, YAML and relationships,
    beside the list.</td>
    <td><strong>Logs.</strong> Current and previous runs, several containers or a
    workload's Pods in one reader. Search with regex while it streams, filter
    levels, pause, export.</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/media/resource-page.png" alt="A Pod's own page with its containers, usage, relationships and events"></td>
    <td width="50%"><img src="docs/media/sign-in.png" alt="The sign-in sheet for an EKS cluster showing a device code"></td>
  </tr>
  <tr>
    <td><strong>Resource pages.</strong> Any resource opens as a page of its own: status,
    containers, usage, owners and related objects. Edit, scale, restart, roll
    back, cordon and drain from there, each reviewed against a dry-run.</td>
    <td><strong>Cloud sign-in.</strong> EKS, ACK and other credential plugins run
    only after you approve them. The sign-in sheet shows device codes and browser prompts.</td>
  </tr>
</table>

<table>
  <tr>
    <td width="50%" valign="top">

- Pod shells in a dock or a tab
- Port forwarding on loopback
- Helm releases: inspect, install, upgrade, roll back
- Argo CD and Flux views

</td>
    <td width="50%" valign="top">

- Usage history from an existing Prometheus
- Go to (⌘P) and New resource (⌘N)
- Open Terminal on the connection's context
- Twelve themes, light and dark

</td>
  </tr>
</table>

## Contributing

For local setup, tests, and a guide to the Rust and TSX code, see
[Contributing to Kithscope](CONTRIBUTING.md).

## License

Kithscope is licensed under the [Apache License 2.0](LICENSE). Bundled
third-party components keep their own licenses; their notices are collected in
[`native/third-party/release-notices`](native/third-party/release-notices/README.md).
