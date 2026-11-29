# ADR 0011: Remembered credential-plugin approvals and provider sign-in

Date: 17 November 2026

Status: implemented: the approval store, the review sheet's Remember choice,
Forget remembered plugin approvals in Settings, the sign-in sheet and
provider recovery for AWS, Azure, Google Cloud, OCI, DigitalOcean, Teleport,
OIDC, Rancher, Alibaba Cloud (`ack-ram-tool`) and Tencent Cloud
(`tke-cam-tool`) plugins. Real `aws` 2.37, `az` 2.90, `gcloud` 591, `aliyun`
3.5.1 and `tccli` 3.1.171 output and sign-in starts were checked on a Mac;
completed real sign-ins and the OCI, DigitalOcean, Teleport, Rancher,
`ack-ram-tool` and `tke-cam-tool` executables are unverified.

## Context

[ADR 0008](0008-complete-local-kubernetes-backend.md) runs an `exec` credential
plugin only after an explicit approval kept for the app session. Users connect
to the same EKS, AKS or GKE contexts every day, so the review repeats on every
launch. The common daily failure is not the plugin but the provider's own
session: `aws eks get-token` fails when the AWS SSO token has expired, and the
fix is `aws sso login`. GUI clients get no TTY, and browser-based plugins open
the browser themselves; device-code flows print a URL and code on stderr.

## Decision

- **Remember is the user's choice.** The review sheet offers "Remember for
  this command" (off by default; the user selects it to remember the approval). `exec-approvals.json` beside the settings (0600, written
  atomically, at most 64 entries, newest kept) records only the canonical
  executable path and its SHA-256, a SHA-256 of the arguments, the environment
  names and a SHA-256 of the names and values, the protocol, the kubeconfig
  source and context, and the review fingerprint. No argument or environment
  value is written. A file others can write approves nothing.
- **Re-verified on use.** A remembered approval applies only when every bound
  part matches a freshly inspected request and the executable, hashed again,
  still has the remembered digest. The fingerprint also covers the selected
  context and cluster settings, including the API URL, TLS settings, CA bytes
  and effective proxy. The sheet shows the API server authority. An approval
  made before these fields were included requires review once. Any change to
  the reviewed settings asks again. Connecting still
  re-checks the digest before every helper run.
- **Plugins run as configured.** Kithscope implements no OAuth, PKCE or device
  flow. The sign-in sheet streams the plugin's prompts, offers Copy code and
  open for a found URL and code, folds raw output away once parsed, and stops
  the plugin after 10 minutes.
- **Provider recovery is a separate command, chosen by the failure.** A
  known plugin is recognised by its executable's file name and arguments
  (Azure and int128 `kubelogin` share a name; the OIDC issuer flag tells them
  apart). When it fails, only a classification of its withheld stderr leaves
  the Rust core, carried in the message after "‹Provider›[ profile ‹p›|
  context ‹c›]: ". The provider's own CLI command recovers what it can:
  `aws sso login` / `aws login`, `az login` (Azure's `azurecli` mode only;
  the other modes sign in by themselves), `gcloud auth login` or
  `application-default login` (gcloud beside the plugin first), `oci session
  authenticate`, `tsh login`, `aliyun configure` (CloudSSO, OAuth or `sso
  login`), `tccli auth login` / `sso login`. Each is built from the
  connected session's reviewed plugin, not the kubeconfig as it is now. The
  plugin's own CLI runs with its whole configured environment; another
  program (`az`, `gcloud`, `aliyun`, `tccli`) gets only its provider's
  settings and proxies, never a variable that loads code (`BASH_ENV`,
  `PYTHONPATH`). A profile, tenant or other value is passed on only when a
  shell reads it the same (no leading `-` or `@`); otherwise no command is
  offered. Each runs only after its own approval (remembered under a
  separate kind, bound to the CLI's own bytes). `PYTHONUNBUFFERED=1` is set (configured
  environment wins) because Python CLIs otherwise hold their URL and code in
  a pipe buffer until they exit. `aliyun configure` asks for values: only
  such commands get the sheet's field for their stdin. Executables are
  hashed as they stream (Go CLIs reach ~90 MB), capped at 1 GiB.
- **AWS specifics.** `aws eks get-token` signs locally, so expired keys only
  show as a 401: for an AWS plugin the request fails with "EKS rejected the
  token" and `aws sts get-caller-identity` tells expired keys from missing
  cluster access. An MFA code goes to the plugin's own prompt on the sheet.
- **Plugins that sign in themselves.** Azure's device code and browser modes,
  int128 `kubelogin`, Pinniped and Rancher wait for a person. A background
  run stopped at its 30-second limit while it waited (a known prompt, or any
  URL from an unknown plugin) reads "Sign-in required." and offers an
  interactive run on the sheet (10 minutes), not a timeout.
- **Certificate users.** Kithscope reads a certificate user's client
  certificate (never its key) for its expiry. Connections warns within a
  week of it and after it; the API server's 401 then names the date, so the
  server's clock decides, not the Mac's.
- Keys and config only the user can fix get Open Terminal: the connection's
  terminal, with the plugin's account variable (`AWS_PROFILE`,
  `OCI_CLI_PROFILE`, `ALIBABA_CLOUD_PROFILE`, `TCCLI_PROFILE`,
  `DIGITALOCEAN_CONTEXT`) and configured non-secret selectors (config files,
  regions) exported after the user's startup files; never a key or token. Kithscope never reads provider config folders (`~/.aws`,
  `~/.azure`, `~/.config/gcloud`, `~/.oci`).

## Consequences

Daily reconnects ask once per changed plugin instead of once per launch. A
remembered approval is local code-execution trust stored on disk: it is bound
to the executable bytes and configuration digests, never to a name or path
alone, and Settings can forget every remembered approval.
