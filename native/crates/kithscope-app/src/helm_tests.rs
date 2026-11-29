//! Helm releases in the actual TSX app: a fake Helm 3 executable approved in the
//! UI, the loopback API for the release storage check, and one reviewed submit.
use super::*;

/// Helm discovery reads one global test path; Helm apps run one at a time.
static HELM_APP: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A Helm 3 stand-in using shell builtins only (Helm runs with a cleared
/// environment). It logs each call and keeps releases, the web revision and
/// removed repositories in files.
///
/// - `list` serves `web` (revision in a file) and every installed release,
///   honouring `--filter ^name$`.
/// - `search repo` serves `fixture/web` 1.3.0 and 1.2.0 and `fixture/worker`.
/// - `repo list` reads the private repositories.yaml beside a built-in `fixture`.
/// - `pull` writes `<chart>-<version>.tgz` holding "<chart> <version>", which
///   `show chart` reads back; `show values` prints defaults.
/// - `install`/`upgrade` answer a server dry run with a manifest and notes;
///   for real they record the release and copy the submitted values.
///   `broken` fails its dry run; `flaky` fails only for real.
/// - `registry login` takes `fixture-user` and `fixture-password` from stdin
///   (a refusal echoes the password, as a careless helper might) and writes the
///   signed-in hosts to the registry config; `registry logout` removes one.
///   `oci://private.test:5000/…` pulls need that registry signed in, under
///   the host exactly as the reference names it (as Helm looks keys up).
fn fake_helm(fixture: &Fixture) -> PathBuf {
    let state = fixture.state.canonicalize().unwrap();
    std::fs::write(state.join("helm-fixture"), []).unwrap();
    let log = state.join("helm-calls.log");
    let revision = state.join("helm-revision");
    let gone = state.join("helm-uninstalled");
    std::fs::write(&revision, "2").unwrap();
    let script = format!(
        r#"#!/bin/sh
state='{state}'
printf '%s\n' "$*" >> '{log}'
read -r rev < '{revision}'
more_notes=
if [ -f "$state/extra-notes" ]; then more_notes=$(cat "$state/extra-notes"); fi
dry=no; all=no; filter=; prev=; repos=; dest=; version=; values=; user=; registries=
for a in "$@"; do
  case "$prev" in --filter) filter=$a;; --repository-config) repos=$a;; --destination) dest=$a;; --version) version=$a;; --values) values=$a;; --username) user=$a;; --registry-config) registries=$a;; esac
  case "$a" in --dry-run|--dry-run=*) dry=yes;; --all) all=yes;; esac
  prev=$a
done
filter=${{filter#^}}; filter=${{filter%\$}}
rows=
row() {{
  if [ -z "$filter" ] || [ "$filter" = "$1" ]; then
    rows=${{rows:+$rows,}}'{{"name":"'$1'","namespace":"test","revision":"'$2'","updated":"2026-11-16 10:00:00.0 +0000 UTC","status":"deployed","chart":"'$3'","app_version":"'$4'"}}'
  fi
}}
release() {{
  m='"manifest":"---\napiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: '$1'\n---\napiVersion: v1\nkind: Service\nmetadata:\n  name: '$1'\n"'
  printf '%s\n' '{{"name":"'$1'","namespace":"test","info":{{"status":"pending-install","notes":"Visit http://'$1'.test'"$more_notes"'"}},'"$m"',"hooks":[]}}'
}}
case "$1" in
  version) printf 'v3.15.4+gfa9efb0\n';;
  list)
    if [ ! -e '{gone}' ]; then
      chart=web-1.2.0; app=1.2.0
      if [ -e "$state/helm-web-chart" ]; then read -r chart app < "$state/helm-web-chart"; fi
      row web "$rev" "$chart" "$app"
    fi
    for f in "$state"/helm-release-*; do
      [ -e "$f" ] || continue
      read -r chart app < "$f"
      row "${{f##*/helm-release-}}" 1 "$chart" "$app"
    done
    printf '[%s]\n' "$rows";;
  status) printf '{{"name":"%s","namespace":"test","version":%s,"info":{{"status":"deployed","last_deployed":"2026-11-16T10:00:00Z","first_deployed":"2026-11-15T09:00:00Z","description":"Upgrade complete","notes":"Visit http://%s.test%s"}},"chart":{{"metadata":{{"name":"web","version":"1.2.0","appVersion":"1.2.0"}}}}}}\n' "$2" "$rev" "$2" "$more_notes";;
  history) printf '[{{"revision":1,"updated":"2026-11-15T09:00:00Z","status":"superseded","chart":"web-1.1.0","app_version":"1.1.0","description":"Install complete"}},{{"revision":%s,"updated":"2026-11-16T10:00:00Z","status":"deployed","chart":"web-1.2.0","app_version":"1.2.0","description":"Upgrade complete"}}]\n' "$rev";;
  get)
    case "$2" in
      values) if [ $all = yes ]; then printf 'image: nginx\nauth:\n  password: hunter2\nreplicas: 2\ncredentials:\n  primary: nested-fixture\ntokens:\n- list-fixture\n'; else printf 'USER-SUPPLIED VALUES:\nauth:\n  password: hunter2\nreplicas: 2\ncredentials:\n  primary: nested-fixture\ntokens:\n- list-fixture\n'; fi;;
      manifest) if [ -e "$state/mask-manifest" ]; then printf -- '---\napiVersion: v1\nkind: Secret\nmetadata:\n  name: fixture\n  annotations:\n    kubectl.kubernetes.io/last-applied-configuration: annotation-fixture\nstringData:\n  password: literal-fixture\ndata:\n  item: Zml4dHVyZQ==\n'; fi; printf -- '---\napiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: web\n---\napiVersion: v1\nkind: Service\nmetadata:\n  name: web\n';;
    esac;;
  search)
    q=$3
    case "fixture/web" in *"$q"*) rows='{{"name":"fixture/web","version":"1.3.0","app_version":"1.3.0","description":"A web server"}},{{"name":"fixture/web","version":"1.2.0","app_version":"1.2.0","description":"A web server"}}';; esac
    case "fixture/worker" in *"$q"*) rows=${{rows:+$rows,}}'{{"name":"fixture/worker","version":"0.4.0","app_version":"0.4.0","description":"A queue worker"}}';; esac
    printf '[%s]\n' "$rows";;
  repo)
    case "$2" in
      list)
        removed=" "
        if [ -e "$state/helm-repos-removed" ]; then while read -r r; do removed="$removed$r "; done < "$state/helm-repos-removed"; fi
        rows='{{"name":"fixture","url":"https://charts.example.test"}}'
        flush() {{
          case "$removed" in *" $name "*) ;; *) if [ -n "$name" ] && [ -n "$url" ]; then rows="$rows"',{{"name":"'$name'","url":"'$url'"}}'; fi;; esac
          name=; url=
        }}
        name=; url=
        if [ -e "$repos" ]; then
          while IFS= read -r line; do
            line=${{line#"${{line%%[! ]*}}"}}
            case "$line" in -*) flush; line=${{line#-}}; line=${{line#"${{line%%[! ]*}}"}};; esac
            case "$line" in
              name:*) name=${{line#name:}}; name=${{name# }}; name=${{name#[\"\']}}; name=${{name%[\"\']}};;
              url:*) url=${{line#url:}}; url=${{url# }}; url=${{url#[\"\']}}; url=${{url%[\"\']}};;
            esac
          done < "$repos"
          flush
        fi
        printf '[%s]\n' "$rows";;
      remove) printf '%s\n' "$3" >> "$state/helm-repos-removed"; printf '"%s" has been removed\n' "$3";;
      update) printf 'Update Complete.\n';;
    esac;;
  registry)
    case "$2" in
      login)
        IFS= read -r password
        if [ "$user" != fixture-user ] || [ "$password" != fixture-password ]; then
          printf 'Error: authenticating to "%s": GET "https://%s/v2/": response status code 401: Unauthorized (password %s)\n' "$3" "$3" "$password" >&2; exit 1
        fi
        printf '%s\n' "$3" >> "$state/helm-registries"
        printf 'Login Succeeded\n';;
      logout)
        kept=
        if [ -e "$state/helm-registries" ]; then while IFS= read -r h; do if [ -n "$h" ] && [ "$h" != "$3" ]; then kept="$kept$h
"; fi; done < "$state/helm-registries"; fi
        printf '%s' "$kept" > "$state/helm-registries"
        printf 'Removing login credentials for %s\n' "$3";;
    esac
    auths=
    while IFS= read -r h; do auths=${{auths:+$auths,}}'"'$h'":{{"auth":"Zml4dHVyZQ=="}}'; done < "$state/helm-registries"
    (umask 077; printf '{{"auths":{{%s}}}}\n' "$auths" > "$registries");;
  pull)
    host=${{2#oci://}}; host=${{host%%/*}}
    case "$host" in [Pp][Rr][Ii][Vv][Aa][Tt][Ee].[Tt][Ee][Ss][Tt]:5000)
      signed=no
      if [ -e "$state/helm-registries" ]; then while IFS= read -r h; do [ "$h" = "$host" ] && signed=yes; done < "$state/helm-registries"; fi
      if [ $signed = no ]; then printf 'Error: failed to perform "FetchReference" on source: GET "https://%s/v2/charts/web/manifests/%s": basic credential not found\n' "$host" "$version" >&2; exit 1; fi;;
    esac
    chart=${{2##*/}}; printf '%s %s\n' "$chart" "$version" > "$dest/$chart-$version.tgz";;
  show)
    read -r cname cver < "$3"
    case "$2" in
      chart) printf 'apiVersion: v2\nname: %s\nversion: %s\nappVersion: %s\ndescription: Fixture chart\n' "$cname" "$cver" "$cver";;
      values) printf '# Default values\nreplicas: 1\nimage: nginx\n';;
    esac;;
  install|upgrade)
    if [ "$2" = broken ]; then printf 'Error: INSTALLATION FAILED: admission webhook denied the request\n' >&2; exit 1; fi
    if [ $dry = yes ]; then release "$2"; exit 0; fi
    if [ "$2" = flaky ]; then printf 'Error: INSTALLATION FAILED: context deadline exceeded\n' >&2; exit 1; fi
    read -r cname cver < "$3"
    while IFS= read -r l || [ -n "$l" ]; do printf '%s\n' "$l"; done < "$values" > "$state/helm-values-$2"
    if [ "$1" = upgrade ]; then printf '3' > '{revision}'; printf '%s-%s %s\n' "$cname" "$cver" "$cver" > "$state/helm-web-chart"
    else printf '%s-%s %s\n' "$cname" "$cver" "$cver" > "$state/helm-release-$2"; fi
    printf 'STATUS: deployed\n';;
  rollback) if [ $dry = no ]; then printf '3' > '{revision}'; fi; printf 'Rollback was a success!\n';;
  uninstall) if [ $dry = no ]; then printf 'gone' > '{gone}'; fi; printf 'release "web" uninstalled\n';;
esac
"#,
        state = state.display(),
        log = log.display(),
        revision = revision.display(),
        gone = gone.display(),
    );
    let path = state.join("helm");
    std::fs::write(&path, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    path
}

fn calls(fixture: &Fixture) -> Vec<String> {
    std::fs::read_to_string(fixture.state.join("helm-calls.log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}
/// Calls that start with `prefix` and are not a dry run.
fn submitted(fixture: &Fixture, prefix: &str) -> Vec<String> {
    calls(fixture)
        .into_iter()
        .filter(|c| c.starts_with(prefix) && !c.contains("--dry-run"))
        .collect()
}

/// The app connected to the fixture with the fake Helm approved and listing.
struct HelmApp {
    serial: Serial,
    app: nsh_testing::Headless,
    fixture: Fixture,
}
/// Holds the Helm app turn and forgets the fake Helm afterwards.
struct Serial(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);
impl Drop for Serial {
    fn drop(&mut self) {
        *crate::helm_ui::TEST_HELM.lock().unwrap() = None;
        *crate::helm_ui::VIEW_PROBE
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }
}
fn serial() -> Serial {
    Serial(HELM_APP.lock().unwrap_or_else(|e| e.into_inner()))
}
fn helm_app() -> HelmApp {
    let serial = serial();
    let fixture = Fixture::new();
    let helm = fake_helm(&fixture);
    *crate::helm_ui::TEST_HELM.lock().unwrap() = Some(helm);
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Helm releases").unwrap();
    app.wait_state("label:Helm approval").unwrap();
    app.press("label:Use Helm").unwrap();
    app.wait_state("label:Release test/web").unwrap();
    HelmApp {
        serial,
        app,
        fixture,
    }
}
fn replace(app: &mut nsh_testing::Headless, label: &str, text: &str) {
    app.clear(&format!("label:{label}")).unwrap();
    app.type_text(&format!("label:{label}"), text).unwrap();
}
fn enabled(app: &mut nsh_testing::Headless, label: &str) {
    app.wait_until(label, Duration::from_secs(15), |s| {
        s.enabled(&format!("label:{label}")).unwrap_or(false)
    })
    .unwrap();
}
/// Names the release, reviews it and waits for the server check.
fn review(app: &mut nsh_testing::Headless, release: &str) {
    app.wait_state("label:Helm values").unwrap();
    replace(app, "Release name", release);
    enabled(app, "Review install");
    app.press("label:Review install").unwrap();
    wait_fragment(app, "Dry run passed");
}

#[test]
fn actual_tsx_helm_approves_lists_inspects_and_rolls_back_once() {
    let HelmApp {
        serial: _serial,
        mut app,
        fixture,
    } = helm_app();
    std::fs::write(
        fixture.state.join("extra-notes"),
        format!("{}END-OF-NOTES", "x".repeat(4100)),
    )
    .unwrap();
    app.wait_state("text:web-1.2.0").unwrap();
    app.press("label:Release test/web").unwrap();
    wait_fragment(&mut app, "Upgrade complete");
    wait_fragment(&mut app, "Visit http://web.test");
    app.press("label:Next notes").unwrap();
    wait_fragment(&mut app, "END-OF-NOTES");
    app.press("label:Previous notes").unwrap();
    wait_fragment(&mut app, "Visit http://web.test");
    // Values that look secret are masked until shown.
    app.press("label:Release section values").unwrap();
    wait_fragment(&mut app, "password: •••••");
    let masked = app.screen().texts().join("\n");
    for secret in ["hunter2", "nested-fixture", "list-fixture"] {
        assert!(!masked.contains(secret));
    }

    app.press("label:Show values").unwrap();
    wait_fragment(&mut app, "hunter2");
    wait_fragment(&mut app, "nested-fixture");
    fixture.control("mask-manifest", &serde_json::json!(true));
    app.press("label:Release section manifest").unwrap();
    wait_fragment(&mut app, "kind: Service");
    wait_fragment(&mut app, "kind: Secret");
    let document = app.screen().texts().join("\n");
    for secret in ["literal-fixture", "Zml4dHVyZQ==", "annotation-fixture"] {
        assert!(!document.contains(secret));
    }
    std::fs::remove_file(fixture.state.join("mask-manifest")).unwrap();
    // A reviewed rollback submits once.
    app.press("label:Release section history").unwrap();
    app.press("label:Roll back to revision 1").unwrap();
    wait_fragment(
        &mut app,
        "From revision 2 (web-1.2.0 · app 1.2.0) to revision 1 (web-1.1.0 · app 1.1.0)",
    );
    assert!(
        calls(&fixture)
            .iter()
            .all(|c| !c.starts_with("rollback") || c.contains("--dry-run"))
    );
    app.wait_state("label:Helm manifest changes").unwrap();
    app.press("label:Roll back").unwrap();
    app.wait_until("rollback recorded", Duration::from_secs(10), |s| {
        s.texts().contains(&"3")
    })
    .unwrap();
    assert_eq!(submitted(&fixture, "rollback web 1").len(), 1);
    // Neither chart member exists on this synthetic API.
    app.press("label:Release section overview").unwrap();
    app.press("label:Uninstall").unwrap();
    wait_fragment(&mut app, "Deletes no listed resources.");
    app.press("label:Uninstall web").unwrap();
    app.wait_state("text:No releases in test").unwrap();
    assert_eq!(submitted(&fixture, "uninstall web").len(), 1);
}

/// Nothing runs before approval: discovery reads the binary, never runs it.
#[test]
fn actual_tsx_helm_asks_before_running() {
    let _serial = serial();
    let fixture = Fixture::new();
    let helm = fake_helm(&fixture);
    *crate::helm_ui::TEST_HELM.lock().unwrap() = Some(helm.clone());
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    app.press("label:Helm releases").unwrap();
    app.wait_state("label:Helm approval").unwrap();
    wait_fragment(&mut app, &helm.display().to_string());
    assert!(calls(&fixture).is_empty());
    assert!(!app.screen().enabled("label:Install chart").unwrap());
}

#[test]
fn actual_tsx_helm_searches_picks_a_version_and_installs_once() {
    let HelmApp {
        serial: _serial,
        mut app,
        fixture,
    } = helm_app();
    app.press("label:Install chart").unwrap();
    wait_fragment(&mut app, "Owned resource workflows");
    wait_fragment(&mut app, "1. Chart");
    app.type_text("label:Search charts", "web").unwrap();
    app.wait_state("label:Chart fixture/web").unwrap();
    assert!(!app.screen().shows("fixture/worker"));
    assert!(!app.screen().enabled("label:Continue").unwrap());
    app.press("label:Chart fixture/web").unwrap();
    // Versions list newest first; pick the older one.
    app.wait_state("text:1.3.0").unwrap();
    app.press("label:Chart version").unwrap();
    app.press("role:option[1.2.0]").unwrap();
    enabled(&mut app, "Continue");
    app.press("label:Continue").unwrap();
    // The editor starts from the chart's defaults.
    app.wait_state("label:Helm values").unwrap();
    wait_fragment(&mut app, "replicas: 1");
    assert_eq!(
        submitted(&fixture, "pull fixture/web --version 1.2.0").len(),
        1,
        "{:?}",
        calls(&fixture)
    );
    // The release name follows Helm's rules.
    replace(&mut app, "Release name", "Bad_Name");
    wait_fragment(&mut app, "Use lowercase letters, digits and -, at most 53");
    assert!(!app.screen().enabled("label:Review install").unwrap());
    replace(&mut app, "Release name", "api");
    enabled(&mut app, "Review install");
    app.type_text("label:Helm values", "").unwrap();
    app.press_key("cmd+a").unwrap();
    app.type_text("label:Helm values", "replicas: 3").unwrap();
    std::fs::write(
        fixture.state.join("extra-notes"),
        format!("{}REVIEW-END", "n".repeat(4100)),
    )
    .unwrap();
    app.press("label:Review install").unwrap();
    wait_fragment(&mut app, "Dry run passed");
    app.press("label:Next notes").unwrap();
    wait_fragment(&mut app, "REVIEW-END");
    app.press("label:Previous notes").unwrap();
    app.wait_state("label:Helm manifest changes").unwrap();
    wait_fragment(&mut app, "api in test on Owned resource workflows");
    wait_fragment(&mut app, "1 Deployment, 1 Service");
    wait_fragment(&mut app, "Visit http://api.test");
    wait_fragment(&mut app, "web 1.2.0");
    assert!(submitted(&fixture, "install").is_empty());
    assert_eq!(
        calls(&fixture)
            .iter()
            .filter(|c| c.starts_with("install api ") && c.contains("--dry-run=server"))
            .count(),
        1
    );
    app.press("label:Install api on Owned resource workflows")
        .unwrap();
    // The sheet closes and the new release opens.
    app.wait_state("label:Release test/api").unwrap();
    app.wait_until("sheet closed", Duration::from_secs(15), |s| {
        !s.shows("3. Review")
    })
    .unwrap();
    app.wait_state("label:Release inspector").unwrap();
    wait_fragment(&mut app, "Visit http://api.test");
    let installs = submitted(&fixture, "install");
    assert_eq!(installs.len(), 1, "{installs:?}");
    assert!(installs[0].starts_with("install api "));
    assert!(installs[0].contains("--namespace test"));
    assert_eq!(
        std::fs::read_to_string(fixture.state.join("helm-values-api")).unwrap(),
        "replicas: 3\n"
    );
}

#[test]
fn actual_tsx_helm_failed_dry_run_and_submit_keep_the_sheet_and_never_resubmit() {
    let HelmApp {
        serial: _serial,
        mut app,
        fixture,
    } = helm_app();
    app.press("label:Install chart").unwrap();
    app.type_text("label:Search charts", "web").unwrap();
    app.wait_state("label:Chart fixture/web").unwrap();
    app.press("label:Chart fixture/web").unwrap();
    enabled(&mut app, "Continue");
    app.press("label:Continue").unwrap();
    app.wait_state("label:Helm values").unwrap();
    // A failed dry run keeps the values step with Helm's reason.
    replace(&mut app, "Release name", "broken");
    enabled(&mut app, "Review install");
    app.press("label:Review install").unwrap();
    wait_fragment(&mut app, "admission webhook denied the request");
    app.wait_state("label:Helm values").unwrap();
    assert!(!app.screen().shows("Dry run passed"));
    // A failed submit says so and offers no second submit.
    review(&mut app, "flaky");
    app.press("label:Install flaky on Owned resource workflows")
        .unwrap();
    wait_fragment(&mut app, "It was not resubmitted");
    wait_fragment(&mut app, "context deadline exceeded");
    assert!(
        !app.screen()
            .matches("label:Install flaky on Owned resource workflows")
            .unwrap()
    );
    app.wait(Duration::from_millis(500)).unwrap();
    assert!(submitted(&fixture, "install broken").is_empty());
    assert_eq!(submitted(&fixture, "install flaky").len(), 1);
    app.press("label:Cancel install").unwrap();
    app.wait_until("sheet closed", Duration::from_secs(15), |s| {
        !s.shows("3. Review")
    })
    .unwrap();
}

#[test]
fn actual_tsx_helm_installs_from_an_oci_reference_and_a_local_package() {
    let HelmApp {
        serial: _serial,
        mut app,
        fixture,
    } = helm_app();
    app.press("label:Install chart").unwrap();
    app.press("label:OCI reference").unwrap();
    app.type_text("label:Chart reference", "oci://registry.test/charts/web")
        .unwrap();
    app.type_text("label:Chart version", "1.3.0").unwrap();
    enabled(&mut app, "Continue");
    app.press("label:Continue").unwrap();
    review(&mut app, "oci-web");
    wait_fragment(&mut app, "web 1.3.0");
    app.press("label:Install oci-web on Owned resource workflows")
        .unwrap();
    app.wait_state("label:Release test/oci-web").unwrap();
    assert_eq!(
        submitted(
            &fixture,
            "pull oci://registry.test/charts/web --version 1.3.0"
        )
        .len(),
        1
    );
    assert_eq!(submitted(&fixture, "install oci-web ").len(), 1);

    // A local package is imported, never pulled.
    let package = fixture.state.join("web-9.9.9.tgz");
    std::fs::write(&package, "web 9.9.9\n").unwrap();
    app.on_pick_paths(vec![package.clone()]).unwrap();
    let pulls = submitted(&fixture, "pull").len();
    app.press("label:Install chart").unwrap();
    app.press("label:Local package").unwrap();
    assert!(!app.screen().enabled("label:Continue").unwrap());
    app.press("label:Choose chart package").unwrap();
    wait_fragment(&mut app, &package.display().to_string());
    enabled(&mut app, "Continue");
    app.press("label:Continue").unwrap();
    review(&mut app, "local-web");
    wait_fragment(&mut app, "web 9.9.9");
    app.press("label:Install local-web on Owned resource workflows")
        .unwrap();
    app.wait_state("label:Release test/local-web").unwrap();
    assert_eq!(submitted(&fixture, "pull").len(), pulls);
    assert_eq!(submitted(&fixture, "install local-web ").len(), 1);
}

#[test]
fn actual_tsx_helm_upgrade_starts_from_the_release_chart_and_values() {
    let HelmApp {
        serial: _serial,
        mut app,
        fixture,
    } = helm_app();
    app.press("label:Release test/web").unwrap();
    wait_fragment(&mut app, "Upgrade complete");
    app.press("label:Upgrade").unwrap();
    wait_fragment(&mut app, "Upgrade web");
    // The release's chart is found and its newest version chosen.
    app.wait_state("label:Chart fixture/web").unwrap();
    enabled(&mut app, "Continue");
    app.press("label:Continue").unwrap();
    app.wait_state("label:Helm values").unwrap();
    wait_fragment(&mut app, "password: •••••");
    for hidden in ["hunter2", "nested-fixture", "list-fixture"] {
        assert!(!app.screen().texts().join("\n").contains(hidden));
    }
    app.press("label:Show sensitive values").unwrap();
    wait_fragment(&mut app, "password: hunter2");
    app.press("label:Hide sensitive values").unwrap();
    wait_fragment(&mut app, "password: •••••");
    assert!(!app.screen().texts().join("\n").contains("hunter2"));
    app.type_text("label:Helm values", "").unwrap();
    app.press_key("cmd+a").unwrap();
    app.type_text(
        "label:Helm values",
        r#"{"auth":{"password":"•••••"},"replicas":4,"credentials":"•••••","tokens":"•••••"}"#,
    )
    .unwrap();
    assert!(!app.screen().shows("USER-SUPPLIED VALUES:"));
    assert!(!app.screen().matches("label:Release name").unwrap());
    enabled(&mut app, "Review upgrade");
    app.press("label:Review upgrade").unwrap();
    wait_fragment(&mut app, "web-1.2.0 → web-1.3.0");
    wait_fragment(&mut app, "1.2.0 → 1.3.0");
    wait_fragment(&mut app, "web in test on Owned resource workflows");
    assert!(submitted(&fixture, "upgrade").is_empty());
    app.press("label:Upgrade web on Owned resource workflows")
        .unwrap();
    app.wait_state("text:web-1.3.0").unwrap();
    let upgrades = submitted(&fixture, "upgrade web ");
    assert_eq!(upgrades.len(), 1, "{upgrades:?}");
    assert!(upgrades[0].contains("--values"));
    let submitted: serde_json::Value = serde_saphyr::from_str(
        &std::fs::read_to_string(fixture.state.join("helm-values-web")).unwrap(),
    )
    .unwrap();
    assert_eq!(submitted["replicas"], 4);
    assert_eq!(submitted["auth"]["password"], "hunter2");
    assert_eq!(submitted["credentials"]["primary"], "nested-fixture");
    assert_eq!(submitted["tokens"][0], "list-fixture");
}

#[test]
fn actual_tsx_helm_adds_and_removes_a_repository() {
    let HelmApp {
        serial: _serial,
        mut app,
        fixture,
    } = helm_app();
    app.press("label:Install chart").unwrap();
    wait_fragment(&mut app, "Repositories: fixture");
    app.press("label:Manage repositories").unwrap();
    app.type_text("label:Repository name", "extra").unwrap();
    app.type_text("label:Repository URL", "https://charts.extra.test")
        .unwrap();
    enabled(&mut app, "Add repository");
    app.press("label:Add repository").unwrap();
    wait_fragment(&mut app, "Repositories: fixture, extra");
    assert_eq!(
        submitted(&fixture, "repo update extra --fail-on-repo-update-fail").len(),
        1
    );
    app.press("label:Remove repository extra").unwrap();
    app.wait_until("extra removed", Duration::from_secs(15), |s| {
        s.shows("Repositories: fixture") && !s.texts().join("\n").contains("fixture, extra")
    })
    .unwrap();
    assert_eq!(submitted(&fixture, "repo remove extra").len(), 1);
    // Update refreshes every repository.
    app.press("label:Update repositories").unwrap();
    app.wait_until("updated", Duration::from_secs(15), |_| {
        submitted(&fixture, "repo update --fail-on-repo-update-fail").len() == 1
    })
    .unwrap();
}

#[test]
fn actual_tsx_go_to_opens_the_install_sheet() {
    let HelmApp {
        serial: _serial,
        mut app,
        fixture: _fixture,
    } = helm_app();
    app.press("label:Overview").unwrap();
    app.press_key("mod+p").unwrap();
    app.wait_state("label:Go to a kind, a recent resource or an action")
        .unwrap();
    app.type_text(
        "label:Go to a kind, a recent resource or an action",
        "install chart",
    )
    .unwrap();
    app.wait_state("text:Install chart").unwrap();
    app.press_key("enter").unwrap();
    // Helm opens, and its sheet once Helm can install.
    wait_fragment(&mut app, "1. Chart");
    app.wait_state("label:Search charts").unwrap();
}

const PRIVATE: &str = "private.test:5000";
const GOOD_PASSWORD: &str = "fixture-password";
const WRONG_PASSWORD: &str = "wrong-secret-7";

/// Watches every view the bridge carries to TSX for either password.
fn watch_bridge() -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    let leaked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = leaked.clone();
    *crate::helm_ui::VIEW_PROBE.lock().unwrap() = Some(Box::new(move |view| {
        let text = format!("{view:?}");
        if text.contains(GOOD_PASSWORD) || text.contains(WRONG_PASSWORD) {
            seen.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }));
    leaked
}
fn no_password_anywhere(app: &nsh_testing::Headless, fixture: &Fixture) {
    let texts = app.screen().texts().join("\n");
    assert!(
        !texts.contains(GOOD_PASSWORD) && !texts.contains(WRONG_PASSWORD),
        "{texts}"
    );
    assert!(
        calls(fixture)
            .iter()
            .all(|c| !c.contains(GOOD_PASSWORD) && !c.contains(WRONG_PASSWORD)),
        "the password goes to Helm's stdin, never its arguments"
    );
}
fn open_private_reference(app: &mut nsh_testing::Headless) {
    app.press("label:Install chart").unwrap();
    app.press("label:OCI reference").unwrap();
    app.type_text(
        "label:Chart reference",
        &format!("oci://{PRIVATE}/charts/web"),
    )
    .unwrap();
    app.type_text("label:Chart version", "1.3.0").unwrap();
    enabled(app, "Continue");
}
fn sign_in(app: &mut nsh_testing::Headless, password: &str) {
    app.type_text("label:Password", password).unwrap();
    enabled(app, "Sign in to registry");
    app.press("label:Sign in to registry").unwrap();
}

#[test]
fn actual_tsx_helm_refused_pull_signs_in_pulls_again_and_signs_out() {
    let HelmApp {
        serial: _serial,
        mut app,
        fixture,
    } = helm_app();
    let leaked = watch_bridge();
    open_private_reference(&mut app);
    app.press("label:Continue").unwrap();
    // The registry wants credentials: Helm's reason, and sign-in offered.
    wait_fragment(&mut app, "basic credential not found");
    let offer = format!("label:Sign in to {PRIVATE}");
    app.wait_state(&offer).unwrap();
    assert!(!app.screen().matches("label:Helm values").unwrap());
    let masked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let secure = masked.clone();
    app.observe(move |_, batch| {
        for item in &batch.items {
            if let nsh_core::MountItem::Input { config, .. } = item
                && config.secure
            {
                secure.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
    });
    app.press(&offer).unwrap();
    app.wait_state("label:Registry sign-in").unwrap();
    assert!(
        masked.load(std::sync::atomic::Ordering::SeqCst),
        "the password field is a secure native input"
    );
    assert_eq!(
        app.screen().input_text("label:Registry").unwrap(),
        Some(PRIVATE)
    );
    app.type_text("label:Username", "fixture-user").unwrap();
    assert!(!app.screen().enabled("label:Sign in to registry").unwrap());
    // A wrong password shows Helm's reason, never the password.
    sign_in(&mut app, WRONG_PASSWORD);
    // The fake Helm echoes the password in its reason; the sheet masks it.
    wait_fragment(&mut app, "401: Unauthorized (password •••••)");
    no_password_anywhere(&app, &fixture);
    assert_eq!(app.screen().input_text("label:Password").unwrap(), Some(""));
    assert!(app.screen().matches("label:Registry sign-in").unwrap());
    // The right one signs in, and the refused pull runs again.
    sign_in(&mut app, GOOD_PASSWORD);
    app.wait_state("label:Helm values").unwrap();
    wait_fragment(&mut app, "web 1.3.0");
    let pull = format!("pull oci://{PRIVATE}/charts/web --version 1.3.0");
    assert_eq!(submitted(&fixture, &pull).len(), 2, "{:?}", calls(&fixture));
    assert_eq!(
        submitted(
            &fixture,
            &format!("registry login {PRIVATE} --username fixture-user --password-stdin")
        )
        .len(),
        2
    );
    no_password_anywhere(&app, &fixture);
    // The chart step lists the registry; Sign out removes it.
    app.press("label:Back").unwrap();
    let sign_out = format!("label:Sign out of {PRIVATE}");
    app.wait_state(&sign_out).unwrap();
    assert!(app.screen().shows("Registries:"));
    app.press(&sign_out).unwrap();
    app.wait_for_gone(&sign_out, Duration::from_secs(15))
        .unwrap();
    assert!(!app.screen().shows("Registries:"));
    assert_eq!(
        submitted(&fixture, &format!("registry logout {PRIVATE}")).len(),
        1
    );
    assert!(
        !leaked.load(std::sync::atomic::Ordering::SeqCst),
        "the bridge never carries the password"
    );
}

#[test]
fn actual_tsx_helm_signs_in_before_pulling() {
    let HelmApp {
        serial: _serial,
        mut app,
        fixture,
    } = helm_app();
    let leaked = watch_bridge();
    open_private_reference(&mut app);
    // The quiet control signs in to the reference's registry first.
    app.press("label:Sign in to a registry").unwrap();
    app.wait_state("label:Registry sign-in").unwrap();
    assert_eq!(
        app.screen().input_text("label:Registry").unwrap(),
        Some(PRIVATE)
    );
    assert!(!app.screen().enabled("label:Continue").unwrap());
    app.type_text("label:Username", "fixture-user").unwrap();
    sign_in(&mut app, GOOD_PASSWORD);
    app.wait_for_gone("label:Registry sign-in", Duration::from_secs(15))
        .unwrap();
    app.wait_state(&format!("label:Sign out of {PRIVATE}"))
        .unwrap();
    // Nothing was refused, so nothing pulls until Continue.
    assert!(submitted(&fixture, "pull").is_empty());
    enabled(&mut app, "Continue");
    app.press("label:Continue").unwrap();
    app.wait_state("label:Helm values").unwrap();
    assert_eq!(submitted(&fixture, "pull").len(), 1);
    no_password_anywhere(&app, &fixture);
    assert!(!leaked.load(std::sync::atomic::Ordering::SeqCst));
}

#[test]
fn actual_tsx_helm_upper_case_registry_pulls_once_after_signing_in() {
    let HelmApp {
        serial: _serial,
        mut app,
        fixture,
    } = helm_app();
    let leaked = watch_bridge();
    app.press("label:Install chart").unwrap();
    app.press("label:OCI reference").unwrap();
    app.type_text(
        "label:Chart reference",
        "oci://PRIVATE.Test:5000/Charts/web",
    )
    .unwrap();
    app.type_text("label:Chart version", "1.3.0").unwrap();
    enabled(&mut app, "Continue");
    app.press("label:Continue").unwrap();
    let offer = format!("label:Sign in to {PRIVATE}");
    app.wait_state(&offer).unwrap();
    app.press(&offer).unwrap();
    app.wait_state("label:Registry sign-in").unwrap();
    app.type_text("label:Username", "fixture-user").unwrap();
    sign_in(&mut app, GOOD_PASSWORD);
    app.wait_state("label:Helm values").unwrap();
    // Both pulls name the host as signing in keys it; the path is kept.
    assert_eq!(
        pulls(&fixture),
        vec![format!("pull oci://{PRIVATE}/Charts/web --version 1.3.0"); 2],
    );
    no_password_anywhere(&app, &fixture);
    assert!(!leaked.load(std::sync::atomic::Ordering::SeqCst));
}

#[test]
fn actual_tsx_helm_sign_in_retries_only_the_refused_pull() {
    let HelmApp {
        serial: _serial,
        mut app,
        fixture,
    } = helm_app();
    let leaked = watch_bridge();
    open_private_reference(&mut app);
    app.press("label:Continue").unwrap();
    let offer = format!("label:Sign in to {PRIVATE}");
    app.wait_state(&offer).unwrap();
    app.press(&offer).unwrap();
    app.wait_state("label:Registry sign-in").unwrap();
    // The reference changes while the card is open.
    let edited = format!("oci://{PRIVATE}/charts/worker");
    replace(&mut app, "Chart reference", &edited);
    app.type_text("label:Username", "fixture-user").unwrap();
    sign_in(&mut app, GOOD_PASSWORD);
    app.wait_for_gone("label:Registry sign-in", Duration::from_secs(15))
        .unwrap();
    app.wait_state(&format!("label:Sign out of {PRIVATE}"))
        .unwrap();
    // Signing in closes the card without pulling the edited reference.
    assert!(!app.screen().matches("label:Helm values").unwrap());
    enabled(&mut app, "Continue");
    app.press("label:Continue").unwrap();
    app.wait_state("label:Helm values").unwrap();
    assert_eq!(
        pulls(&fixture),
        vec![
            format!("pull oci://{PRIVATE}/charts/web --version 1.3.0"),
            format!("pull {edited} --version 1.3.0"),
        ]
    );
    no_password_anywhere(&app, &fixture);
    assert!(!leaked.load(std::sync::atomic::Ordering::SeqCst));
}

/// Each pull's reference and version, in order.
fn pulls(fixture: &Fixture) -> Vec<String> {
    submitted(fixture, "pull ")
        .iter()
        .map(|c| {
            c.split(" --destination")
                .next()
                .unwrap_or_default()
                .to_owned()
        })
        .collect()
}
