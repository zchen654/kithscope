//! Custom resources on the owned loopback fixture: the CustomResourceDefinition
//! list and page, and a custom kind's printer columns in its list and Summary.
//! Every request is a GET.
use super::*;

/// A Widget definition with printer columns, three Widgets and one server table.
fn custom_fixture(fixture: &Fixture) {
    let widget = |name: &str, replicas: Value, ready: &str, phase: &str| {
        json!({"apiVersion":"sample.io/v1","kind":"Widget",
            "metadata":{"name":name,"namespace":"test","uid":format!("owned-{name}-uid"),"resourceVersion":"cr-1","creationTimestamp":"2026-11-10T00:00:00Z"},
            "spec":{"replicas":replicas},
            "status":{"phase":phase,"conditions":[{"type":"Ready","status":ready}]}})
    };
    let mut gamma = widget("gamma", Value::Null, "True", "Running");
    gamma["spec"].as_object_mut().unwrap().remove("replicas");
    fixture.control(
        "custom-audit.json",
        &json!({
            "crd":{"apiVersion":"apiextensions.k8s.io/v1","kind":"CustomResourceDefinition",
                "metadata":{"name":"widgets.sample.io","uid":"owned-widgets-crd-uid","resourceVersion":"crd-1","creationTimestamp":"2026-11-01T00:00:00Z"},
                "spec":{"group":"sample.io","scope":"Namespaced",
                    "names":{"kind":"Widget","plural":"widgets","singular":"widget","shortNames":["wd"],"listKind":"WidgetList"},
                    "versions":[{"name":"v1","served":true,"storage":true,"additionalPrinterColumns":[
                        {"name":"Ready","type":"string","jsonPath":".status.conditions[?(@.type==\"Ready\")].status"},
                        {"name":"Replicas","type":"integer","jsonPath":".spec.replicas"},
                        {"name":"Phase","type":"string","jsonPath":".status.phase","priority":1},
                        {"name":"Age","type":"date","jsonPath":".metadata.creationTimestamp"}]}]},
                "status":{"storedVersions":["v1"],"conditions":[{"type":"Established","status":"True"},{"type":"NamesAccepted","status":"True"}]}},
            "widgets":[
                widget("alpha", json!(10), "True", "Running"),
                widget("beta", json!(9), "False", "Pending"),
                gamma
            ],
            "tables":{"alpha":{
                "columns":[{"name":"Name","type":"string","format":"name"},{"name":"Ready","type":"string"},{"name":"Replicas","type":"integer"},{"name":"Phase","type":"string","priority":1},{"name":"Age","type":"date"}],
                "cells":["alpha","True",10,"Running","2026-11-10T00:00:00Z"]}}
        }),
    );
}
fn definition_reads(fixture: &Fixture) -> usize {
    fixture
        .requests()
        .iter()
        .filter(|r| {
            r["path"].as_str().is_some_and(|p| {
                p.starts_with(
                    "/apis/apiextensions.k8s.io/v1/customresourcedefinitions/widgets.sample.io",
                )
            })
        })
        .count()
}
fn ordered(app: &mut nsh_testing::Headless, what: &str, names: [&'static str; 3]) {
    app.wait_until(what, Duration::from_secs(10), move |screen| {
        let texts = screen.texts();
        let at = |t: &str| texts.iter().position(|x| *x == t);
        matches!((at(names[0]), at(names[1]), at(names[2])), (Some(a), Some(b), Some(c)) if a < b && b < c)
    })
    .unwrap();
}

/// The definitions list shows Kind, Group, Versions and Scope; a definition
/// leads with its names, versions and printer columns. A Widget list shows
/// the definition's printer columns (read once), sorts by one numerically, and
/// a Widget's page leads with the server's values for them.
#[test]
fn actual_tsx_custom_resources_show_definition_columns_and_printer_columns() {
    let fixture = Fixture::new();
    custom_fixture(&fixture);
    let mut app = crate::tsx::tests::start_profile(
        nsh_core::Size::new(nsh_core::Points(1440.), nsh_core::Points(900.)),
        nsh_core::platform::ColorScheme::Light,
    );
    connect(&mut app, &fixture);
    app.press("label:Custom resources").unwrap();
    app.wait_state("label:CustomResourceDefinitions").unwrap();
    app.press("label:CustomResourceDefinitions").unwrap();
    app.wait_state("text:widgets.sample.io").unwrap();
    app.wait_state("text:v1 (storage)").unwrap();
    shows_all(
        &app,
        &[
            "Kind",
            "Group",
            "Versions",
            "Scope",
            "Age",
            "Widget",
            "sample.io",
            "Namespaced",
        ],
    );
    assert!(
        !app.screen()
            .matches("label:Generic resource table workspace >> text:Details")
            .unwrap(),
        "no Details summary column"
    );

    app.press("text:widgets.sample.io").unwrap();
    app.wait_state("text:Definition").unwrap();
    wait_fragment(&mut app, ".spec.replicas");
    shows_all(
        &app,
        &[
            "Short names",
            "wd",
            "Storage version",
            "Versions",
            "Printer columns",
            "JSONPath",
        ],
    );
    app.press("label:Close resource inspector").unwrap();
    let before = definition_reads(&fixture);

    app.press("label:Widgets").unwrap();
    scope(&mut app, "test");
    app.wait_state("text:alpha").unwrap();
    app.wait_state("text:Replicas").unwrap();
    shows_all(
        &app,
        &[
            "Ready", "Replicas", "Phase", "Age", "True", "False", "10", "9", "Running", "Pending",
        ],
    );
    assert!(
        !app.screen()
            .matches("label:Generic resource table workspace >> text:Details")
            .unwrap(),
        "printer columns replace Details"
    );
    // Replicas sort by number, missing last: 9, 10, then none; then 10, 9.
    app.press("id:sort:integer:.spec.replicas").unwrap();
    ordered(&mut app, "sorted by replicas", ["beta", "alpha", "gamma"]);
    app.press("id:sort:integer:.spec.replicas").unwrap();
    ordered(
        &mut app,
        "sorted by replicas, descending",
        ["alpha", "beta", "gamma"],
    );
    assert_eq!(
        definition_reads(&fixture) - before,
        1,
        "the definition is read once for the Widget list"
    );

    app.press("text:alpha").unwrap();
    app.wait_state("text:Summary").unwrap();
    app.wait_state("text:Conditions").unwrap();
    // Summary holds the server's values in order; Age is left to Metadata.
    let texts = app.screen().texts();
    let summary = texts.iter().position(|t| *t == "Summary").unwrap();
    assert_eq!(
        texts[summary + 1..summary + 7],
        ["Ready", "True", "Replicas", "10", "Phase", "Running"]
    );
    assert!(app.screen().shows("Healthy"), "Ready=True reads Healthy");
    assert!(
        fixture.requests().iter().all(|r| r["method"] == "GET"),
        "the whole journey reads only"
    );
}
