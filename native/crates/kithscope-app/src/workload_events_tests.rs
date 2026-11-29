//! A workload's Events in the actual TSX app against the owned loopback API
//! (GET only): the legacy Deployment owned-legacy-resource owns ReplicaSet
//! owned-legacy-resource-6f9c7b, which owns its Pods. A ReplicaSet and a Pod
//! with the same labels but another owner (or none) are never read.
use super::*;

const RS: &str = "owned-legacy-resource-6f9c7b";
const POD: &str = "owned-legacy-resource-6f9c7b-x2h8n";

fn event(uid: &str, kind: &str, name: &str, kind_of: &str, reason: &str, minutes: i64) -> Value {
    let at = (jiff::Timestamp::now() - jiff::SignedDuration::from_mins(minutes)).to_string();
    json!({"apiVersion":"v1","kind":"Event","type":kind_of,"reason":reason,"message":format!("{reason} message"),
        "lastTimestamp":at,
        "metadata":{"name":format!("{name}.{reason}"),"namespace":"test","uid":format!("{uid}-{reason}"),"resourceVersion":"1"},
        "involvedObject":{"apiVersion":api_version(kind),"kind":kind,"name":name,"namespace":"test","uid":uid}})
}

fn api_version(kind: &str) -> &'static str {
    if matches!(kind, "Deployment" | "ReplicaSet") {
        "apps/v1"
    } else {
        "v1"
    }
}

/// The Deployment's, its ReplicaSet's and its Pod's Events, plus Events of a
/// stray Pod and a foreign ReplicaSet that must never be read.
fn workload(fixture: &Fixture, extra: Value) {
    fixture.control("legacy-lists.json", &json!(true));
    fixture.control(
        "workload-logs.json",
        &json!({"pods":[{"name":POD,"uid":"owned-pod-x2h8n"}]}),
    );
    let mut control = json!({"events":[
        event("owned-legacy-Deployment", "Deployment", "owned-legacy-resource", "Normal", "ScalingReplicaSet", 5),
        event("owned-workload-rs", "ReplicaSet", RS, "Normal", "SuccessfulCreate", 3),
        event("owned-pod-x2h8n", "Pod", POD, "Warning", "BackOff", 1),
        event("owned-stray-pod", "Pod", "owned-legacy-resource-stray", "Warning", "StrayPodEvent", 0),
        event("owned-foreign-rs", "ReplicaSet", "owned-legacy-resource-foreign", "Warning", "ForeignSetEvent", 0),
        event("owned-service-uid", "Service", "web-service", "Normal", "ServiceOwnEvent", 2),
        event("owned-legacy-Pod", "Pod", "owned-legacy-resource", "Normal", "PodOwnEvent", 2),
    ]});
    if let (Some(control), Some(extra)) = (control.as_object_mut(), extra.as_object()) {
        control.extend(extra.clone());
    }
    fixture.control("owned-events.json", &control);
}

/// UIDs whose Events were read by `involvedObject.uid` (Overview's Warning
/// reads are separate).
fn event_reads(fixture: &Fixture) -> Vec<String> {
    let mut uids: Vec<String> = fixture
        .requests()
        .iter()
        .filter_map(|r| r["path"].as_str().map(|p| p.replace("%3D", "=")))
        .filter(|path| path.starts_with("/api/v1/namespaces/test/events?"))
        .filter_map(|path| {
            path.split_once("involvedObject.uid=")
                .map(|(_, rest)| rest.split('&').next().unwrap_or_default().to_owned())
        })
        .collect();
    uids.sort();
    uids.dedup();
    uids
}

fn position(texts: &str, fragment: &str) -> usize {
    texts
        .find(fragment)
        .unwrap_or_else(|| panic!("{fragment} missing from {texts}"))
}

fn open_native_deployment_events(app: &mut nsh_testing::Headless, fixture: &Fixture) {
    connect(app, fixture);
    app.press("label:Deployments").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    app.press("text:owned-legacy-resource").unwrap();
    app.wait_state("label:Open resource in tab").unwrap();
    app.press("label:Events").unwrap();
}

#[test]
fn native_deployment_events_include_its_replica_set_and_pods_newest_first_with_object_names() {
    let fixture = Fixture::new();
    workload(&fixture, json!({}));
    let mut app = crate::tsx::tests::start();
    open_native_deployment_events(&mut app, &fixture);
    wait_fragment(&mut app, "BackOff");
    wait_fragment(&mut app, "ScalingReplicaSet");
    let texts = app.screen().texts().join("\n");
    // Newest first; each owned object's card names it, the Deployment's does not.
    let pod = position(&texts, &format!("Pod {POD}"));
    let backoff = position(&texts, "BackOff");
    let set = position(&texts, &format!("ReplicaSet {RS}"));
    let created = position(&texts, "SuccessfulCreate");
    let own = position(&texts, "ScalingReplicaSet");
    assert!(
        pod < backoff && backoff < set && set < created && created < own,
        "{texts}"
    );
    assert!(
        !texts.contains("Deployment owned-legacy-resource\n"),
        "{texts}"
    );
    assert!(!texts.contains("StrayPodEvent") && !texts.contains("ForeignSetEvent"));
    assert!(!texts.contains("could not be read"));
    assert!(
        texts.contains("Events\n3\n"),
        "the count pill counts the merged set: {texts}"
    );
    assert_eq!(
        event_reads(&fixture),
        [
            "owned-legacy-Deployment",
            "owned-pod-x2h8n",
            "owned-workload-rs"
        ],
        "one read per owned object; labels alone never qualify"
    );
    // The full page shows the same merged cards.
    app.press("label:Open resource in tab").unwrap();
    app.wait_state("label:Resource events").unwrap();
    app.press("label:Resource events").unwrap();
    app.wait_state("label:Retained resource events").unwrap();
    wait_fragment(&mut app, &format!("ReplicaSet {RS}"));
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}

#[test]
fn a_denied_pod_events_read_shows_the_rest_and_warns() {
    let fixture = Fixture::new();
    workload(&fixture, json!({"denied":["owned-pod-x2h8n"]}));
    let mut app = crate::tsx::tests::start();
    open_native_deployment_events(&mut app, &fixture);
    wait_fragment(&mut app, "Some Pod events could not be read");
    wait_fragment(&mut app, "SuccessfulCreate");
    wait_fragment(&mut app, "ScalingReplicaSet");
    let texts = app.screen().texts().join("\n");
    assert!(!texts.contains("BackOff"), "{texts}");
    // The generic inspector keeps the rest as cards, the warning above them.
    open_generic_deployment_events(&mut app);
    wait_fragment(&mut app, "SuccessfulCreate");
    wait_fragment(&mut app, "Some Pod events could not be read");
    let texts = app.screen().texts().join("\n");
    let warning = position(&texts, "Some Pod events could not be read");
    assert!(
        warning < position(&texts, &format!("ReplicaSet {RS}")),
        "{texts}"
    );
    assert!(!texts.contains("BackOff"), "{texts}");
    assert!(texts.contains("Events\n2\n"), "{texts}");
}

/// The generic Deployment list's inspector, on its Events section.
fn open_generic_deployment_events(app: &mut nsh_testing::Headless) {
    app.press("label:All resource types").unwrap();
    app.wait_state("label:Search resource types").unwrap();
    app.type_text("label:Search resource types", "apps deployment")
        .unwrap();
    app.wait_state("label:List Deployments").unwrap();
    app.press("label:List Deployments").unwrap();
    scope(app, "test");
    app.wait_state("text:owned-legacy-resource").unwrap();
    app.press("text:owned-legacy-resource").unwrap();
    app.wait_state("label:Close resource inspector").unwrap();
    choose(app, "Resource section", "Events");
}

#[test]
fn a_selection_change_drops_a_late_owned_events_result() {
    let fixture = Fixture::new();
    workload(&fixture, json!({"delay":{"owned-pod-x2h8n":3}}));
    fixture.control("legacy-object.json", &json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Pod","resourceVersion":"legacy-rv"},"spec":{"containers":[{"name":"app","image":"fixture:owned"}]},"status":{"phase":"Running"}}));
    let mut app = crate::tsx::tests::start();
    open_native_deployment_events(&mut app, &fixture);
    app.wait_until(
        "the delayed Pod Events read started",
        Duration::from_secs(10),
        |_| event_reads(&fixture).contains(&"owned-pod-x2h8n".to_owned()),
    )
    .unwrap();
    // Another selection before the late Pod read answers.
    app.press("label:Pods").unwrap();
    app.wait_state("text:owned-legacy-resource").unwrap();
    app.press("text:owned-legacy-resource").unwrap();
    app.wait_state("label:Open resource in tab").unwrap();
    wait_fragment(&mut app, "PodOwnEvent");
    std::thread::sleep(Duration::from_secs(4));
    let texts = app.screen().texts().join("\n");
    assert!(texts.contains("PodOwnEvent"), "{texts}");
    for late in ["BackOff", "SuccessfulCreate", "ScalingReplicaSet", RS] {
        assert!(!texts.contains(late), "{late} leaked into {texts}");
    }
}

#[test]
fn generic_deployment_events_are_cards_of_owned_objects_and_a_service_keeps_its_own() {
    let fixture = Fixture::new();
    workload(&fixture, json!({}));
    let mut app = crate::tsx::tests::start();
    connect(&mut app, &fixture);
    open_generic_deployment_events(&mut app);
    wait_fragment(&mut app, "BackOff");
    wait_fragment(&mut app, "ScalingReplicaSet");
    let texts = app.screen().texts().join("\n");
    // Cards newest first, as natively: each owned object's card names it
    // under its type and time; the Deployment's own names nothing.
    let order = [
        "Warning\n1m ago",
        &*format!("Pod {POD}"),
        "BackOff\nBackOff message",
        "Normal\n3m ago",
        &*format!("ReplicaSet {RS}"),
        "SuccessfulCreate\nSuccessfulCreate message",
        "Normal\n5m ago",
        "ScalingReplicaSet\nScalingReplicaSet message",
    ]
    .map(|fragment| position(&texts, fragment));
    assert!(order.is_sorted(), "{order:?} {texts}");
    assert!(
        !texts.contains("Deployment owned-legacy-resource\n"),
        "{texts}"
    );
    assert!(!texts.contains("could not be read"), "{texts}");
    assert!(
        texts.contains("Events\n3\n"),
        "the Events tab counts the merged set: {texts}"
    );
    // Cards, not the Events document.
    assert!(!app.screen().matches("label:Copy full document").unwrap());
    assert_eq!(
        event_reads(&fixture),
        [
            "owned-legacy-Deployment",
            "owned-pod-x2h8n",
            "owned-workload-rs"
        ]
    );
    // Times advance with the clock, from the cards held: no new read.
    let reads = fixture.requests().len();
    app.press_key(crate::tsx::tests::ADVANCE_CLOCK).unwrap();
    wait_fragment(&mut app, "Warning\n2m ago");
    wait_fragment(&mut app, "Normal\n6m ago");
    assert!(
        fixture.requests()[reads..]
            .iter()
            .all(|r| !r["path"].as_str().unwrap_or_default().contains("/events?")),
        "ticking reads no Events"
    );
    // An owned card's object opens it on the same connection.
    app.press(&format!("label:Open Pod {POD}")).unwrap();
    app.wait_state(&format!("label:Resource details Pod {POD}"))
        .unwrap();
    app.press("label:Close resource inspector").unwrap();

    // A Service is not a workload: only its own UID's Events are read.
    let before = fixture.requests().len();
    app.press("label:Networking").unwrap();
    app.wait_state("label:Services").unwrap();
    app.press("label:Services").unwrap();
    app.wait_state("text:web-service").unwrap();
    app.press("text:web-service").unwrap();
    app.wait_state("label:Close resource inspector").unwrap();
    choose(&mut app, "Resource section", "Events");
    wait_fragment(&mut app, "ServiceOwnEvent");
    // Its own Event is a card that names no object (the clock moved a minute).
    let texts = app.screen().texts().join("\n");
    assert!(
        texts.contains("Normal\n3m ago\nServiceOwnEvent\nServiceOwnEvent message"),
        "{texts}"
    );
    assert!(texts.contains("Events\n1\n"), "{texts}");
    assert!(!texts.contains("Service web-service"), "{texts}");
    let later: Vec<String> = fixture.requests()[before..]
        .iter()
        .filter_map(|r| r["path"].as_str().map(str::to_owned))
        .collect();
    let events: Vec<&String> = later
        .iter()
        .filter(|p| p.starts_with("/api/v1/namespaces/test/events?"))
        .collect();
    assert!(
        !events.is_empty() && events.iter().all(|p| p.contains("owned-service-uid")),
        "{events:?}"
    );
    assert!(
        !later.iter().any(|p| p.contains("labelSelector")),
        "a Service resolves no owned objects: {later:?}"
    );
    assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
}
