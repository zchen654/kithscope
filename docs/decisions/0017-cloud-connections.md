# 0017. Cloud connections and the cluster library

Accepted for development on 2026-12-23. Extends [0011](0011-remembered-plugin-approvals.md)
and [0012](0012-remembered-kubeconfig-files.md).

## Decision

Start at a local library. Users can open an explicit kubeconfig, review a
provider CLI command, or use the system browser where a supported registration
is available. Discovery and credential access are separate decisions. Connecting
to an exact cluster can skip the discovery permission on supported CLIs.
Authorization and network reachability still belong to the cluster.

| Provider | Installed CLI | Without a CLI |
| --- | --- | --- |
| Amazon EKS | `aws` named profile, region, optional name, [get-token](https://docs.aws.amazon.com/cli/latest/reference/eks/get-token.html) | Independently usable kubeconfig |
| Managed Entra AKS | `az` signed-in account and subscription ID, user credentials and a separate [AKS token](https://learn.microsoft.com/en-us/azure/aks/kubelogin-authentication) | Experimental registered Microsoft public client |
| Google GKE | `gcloud` configuration, project and location, access token | Experimental registered Google desktop client |
| Tencent TKE | `tccli` profile, region, optional cluster ID, [user certificate](https://intl.cloud.tencent.com/document/product/457/38510) | Console certificate kubeconfig |
| Alibaba ACK | `aliyun` profile, region, optional ID, [temporary user certificate](https://www.alibabacloud.com/help/en/ack/ack-managed-and-ack-dedicated/developer-reference/api-cs-2015-12-15-describeclusteruserkubeconfig) | Console certificate kubeconfig |
| Oracle OKE | `oci` profile, region, compartment, optional cluster OCID, [generate-token](https://docs.oracle.com/en-us/iaas/tools/oci-cli/latest/oci_cli_docs/cmdref/ce/cluster/generate-token.html) | Independently usable kubeconfig |
| DigitalOcean DOKS | `doctl` context, optional ID, [token kubeconfig](https://docs.digitalocean.com/reference/doctl/reference/kubernetes/cluster/kubeconfig/show/) | Experimental public client for token-based clusters |
| Akamai LKE | Import an exported file | Console kubeconfig |

Any explicitly chosen file can supply its own certificate/key or bearer token.
An `exec` entry still requires the named executable. DOKS SSO and TKE CAM
plugins use this file route. The app never bundles a cloud CLI, asks for a
console password, or changes cluster access. Tencent can issue a long-lived
certificate on first retrieval. Review this before approving the command.

## Browser prerequisites

There are no shared Google or Microsoft registrations in this build. Supply
an approved public desktop client ID or use the CLI or file path.

- **GKE** uses a [Google desktop registration](https://developers.google.com/identity/protocols/oauth2/native-app)
  with a loopback redirect at `http://127.0.0.1:<port>/`. Enable the Kubernetes
  Engine API and consent to email and cloud-platform access. If the installed
  client requires its registration JSON, point `KITHSCOPE_GOOGLE_DESKTOP_CLIENT`
  at that file when launching. Rust checks that `installed.client_id` matches.
- **AKS** supports managed Entra in Azure public cloud. Enter a tenant GUID,
  subscription GUID and a [public desktop client ID](https://learn.microsoft.com/en-us/entra/identity-platform/scenario-desktop-app-registration).
  Configure the loopback path `/callback/aks` on `http://127.0.0.1`.
  Pre-consent to delegated sign-in, offline access, Azure Resource Manager
  and AKS. User information, management and Kubernetes have separate audiences.
  Only the returned managed AKS server application ID is supported.
- **DOKS** uses [dynamic public-client registration](https://docs.digitalocean.com/reference/api/oauth/)
  with `/callback/doks` on loopback. The client requests account read,
  Kubernetes read and [cluster access](https://docs.digitalocean.com/reference/api/scopes/kubernetes/access_cluster/).
  Removing a connection forgets its local record. Revoke provider grants
  separately in the provider console.

Rust creates the one-time state and S256 PKCE verifier, opens the system
browser, checks the loopback host, path and state, and closes the listener
on completion, cancellation or timeout (three minutes). Token exchange and
cloud API requests use fixed HTTPS providers with redirects disabled. No
OAuth credentials persist. A saved browser target signs in again on reconnect
and must match the previous subject.

## Boundaries

- Validate provider fields and construct argv without a shell. Show the
  resolved program and argv before running. Verify the executable bytes
  again at launch. A remembered CLI approval covers one target and exact
  credential commands. Discovery always asks. A CLI can use its own
  configured credential stores and SSO helpers.
- Limit responses to 4 MiB and present at most 200 targets, with a warning
  when a response is partial. Provider output cannot launch an exec plugin,
  load local key files or disable TLS verification. Keep raw responses, keys
  and tokens in Rust. Store only target and account metadata, public client
  identifiers, server, CA digest, optional certificate name and expiry.
- Pin the server, CA and available certificate identity. Renew credentials
  through the shared serialized client path. A rejected request is never
  replayed. Cancellation and a newer selection invalidate older results.
- File-based tools never receive an in-memory cloud credential. Existing
  shells, logs and forwards keep the connection on which they started.
  Show a verified Kubernetes user only when a SelfSubjectReview succeeds.
  A profile, file alias and certificate CN have distinct labels.

Live provider coverage is recorded in the milestone report. Local command
fixtures and callback tests do not establish tenant consent, public client
approval, CLI installation compatibility or a provider's production behavior.
