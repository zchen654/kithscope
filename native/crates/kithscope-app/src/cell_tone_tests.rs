//! Toned list cells in the actual TSX app against the owned loopback API: a
//! cell whose value warns draws in the warning or danger text colour.
use super::*;
use crate::appearance as theme;

fn tone_fixture(fixture: &Fixture) {
    let meta = |name: &str| json!({"name":name,"namespace":"test","uid":format!("owned-{name}-uid"),"resourceVersion":"tone-1","creationTimestamp":"2026-11-10T00:00:00Z"});
    let quota = |name: &str, used: &str| {
        json!({"apiVersion":"v1","kind":"ResourceQuota","metadata":meta(name),
            "spec":{"hard":{"pods":"10"}},"status":{"hard":{"pods":"10"},"used":{"pods":used}}})
    };
    let cluster = |name: &str| {
        let mut m = meta(name);
        m.as_object_mut().unwrap().remove("namespace");
        m
    };
    let rbac = "rbac.authorization.k8s.io/v1";
    fixture.control(
        "configuration-audit.json",
        &json!({"resourcequotas":[quota("light","3"),quota("near","9"),quota("over","12")]}),
    );
    fixture.control(
        "access-audit.json",
        &json!({"clusterroles":[
            {"apiVersion":rbac,"kind":"ClusterRole","metadata":cluster("apps-reader"),
             "rules":[{"apiGroups":["apps"],"resources":["*","secrets"],"verbs":["get","list"]}]},
            {"apiVersion":rbac,"kind":"ClusterRole","metadata":cluster("node-reader"),
             "rules":[{"apiGroups":[""],"resources":["nodes"],"verbs":["get"]}]}
        ]}),
    );
}

fn color(app: &nsh_testing::Headless, text: &str) -> nsh_core::Color {
    app.screen()
        .span_style(&format!("text:{text}"))
        .unwrap_or_else(|e| panic!("{text}: {e}"))
        .color
}

/// A cell's colour in a detail page's table.
fn cell(app: &nsh_testing::Headless, table: &str, text: &str) -> nsh_core::Color {
    app.screen()
        .span_style(&format!("label:{table} detail table >> text:{text}"))
        .unwrap_or_else(|e| panic!("{table} {text}: {e}"))
        .color
}

/// Quota usage at 90% reads as a warning and past its limit as danger; a
/// wildcard grant warns; every other cell keeps the text colour.
#[test]
fn actual_tsx_list_cells_that_warn_draw_in_warning_and_danger_colours() {
    let fixture = Fixture::new();
    tone_fixture(&fixture);
    let mut app = crate::tsx::tests::start_profile(
        nsh_core::Size::new(nsh_core::Points(1440.), nsh_core::Points(900.)),
        nsh_core::platform::ColorScheme::Light,
    );
    connect(&mut app, &fixture);
    let warning = nsh_core::Color::from(theme::warning().light);
    let danger = nsh_core::Color::from(theme::danger().light);
    let text = nsh_core::Color::from(theme::text().light);
    assert!(warning != danger && warning != text && danger != text);

    app.press("label:Configuration").unwrap();
    app.wait_state("label:Resource quotas").unwrap();
    app.press("label:Resource quotas").unwrap();
    app.wait_state("text:pods 12/10 · 120%").unwrap();
    app.wait_state("text:pods 9/10 · 90%").unwrap();
    assert_eq!(color(&app, "pods 3/10 · 30%"), text);
    assert_eq!(color(&app, "pods 9/10 · 90%"), warning);
    assert_eq!(color(&app, "pods 12/10 · 120%"), danger);
    // Names and other columns keep the text colour.
    assert_eq!(color(&app, "over"), text);

    app.press("label:Access control").unwrap();
    app.wait_state("label:ClusterRoles").unwrap();
    app.press("label:ClusterRoles").unwrap();
    app.wait_state("text:*, secrets.apps").unwrap();
    assert_eq!(color(&app, "*, secrets.apps"), warning);
    assert_eq!(color(&app, "get, list"), text);
    assert_eq!(color(&app, "nodes"), text);
    assert!(
        fixture.requests().iter().all(|r| r["method"] == "GET"),
        "toned lists only read"
    );
}

/// Tables inside detail pages draw a warning value as list cells do: quota
/// Used and % used from 90% (danger at or past the limit) and a `*` grant in
/// a Rules table; the other cells keep the text colour.
#[test]
fn actual_tsx_detail_table_cells_that_warn_draw_in_warning_and_danger_colours() {
    let fixture = Fixture::new();
    let meta = |name: &str| json!({"name":name,"namespace":"test","uid":format!("owned-{name}-uid"),"resourceVersion":"tone-1","creationTimestamp":"2026-11-10T00:00:00Z"});
    fixture.control(
        "configuration-audit.json",
        &json!({"resourcequotas":[{"apiVersion":"v1","kind":"ResourceQuota","metadata":meta("mixed"),
            "spec":{"hard":{"pods":"10","services":"20","configmaps":"10"}},
            "status":{"hard":{"pods":"10","services":"20","configmaps":"10"},"used":{"pods":"12","services":"19","configmaps":"3"}}}]}),
    );
    let mut cluster = meta("wide-reader");
    cluster.as_object_mut().unwrap().remove("namespace");
    fixture.control(
        "access-audit.json",
        &json!({"clusterroles":[{"apiVersion":"rbac.authorization.k8s.io/v1","kind":"ClusterRole","metadata":cluster,
            "rules":[{"apiGroups":["apps"],"resources":["*","secrets"],"verbs":["get","list"]},
                     {"apiGroups":[""],"resources":["nodes"],"verbs":["*"]}]}]}),
    );
    let mut app = crate::tsx::tests::start_profile(
        nsh_core::Size::new(nsh_core::Points(1440.), nsh_core::Points(900.)),
        nsh_core::platform::ColorScheme::Light,
    );
    connect(&mut app, &fixture);
    let warning = nsh_core::Color::from(theme::warning().light);
    let danger = nsh_core::Color::from(theme::danger().light);
    let text = nsh_core::Color::from(theme::text().light);

    app.press("label:Configuration").unwrap();
    app.wait_state("label:Resource quotas").unwrap();
    app.press("label:Resource quotas").unwrap();
    app.wait_state("text:mixed").unwrap();
    app.press("text:mixed").unwrap();
    app.wait_state("label:Usage detail table").unwrap();
    const TABLE: &str = "Usage";
    assert_eq!(cell(&app, TABLE, "120%"), danger);
    assert_eq!(cell(&app, TABLE, "12 / 10"), danger);
    assert_eq!(cell(&app, TABLE, "95%"), warning);
    assert_eq!(cell(&app, TABLE, "19 / 20"), warning);
    assert_eq!(cell(&app, TABLE, "30%"), text);
    assert_eq!(cell(&app, TABLE, "3 / 10"), text);
    assert_eq!(
        cell(&app, TABLE, "services"),
        text,
        "the resource keeps its colour"
    );
    app.press("label:Close resource inspector").unwrap();

    app.press("label:Access control").unwrap();
    app.wait_state("label:ClusterRoles").unwrap();
    app.press("label:ClusterRoles").unwrap();
    app.wait_state("text:wide-reader").unwrap();
    app.press("text:wide-reader").unwrap();
    app.wait_state("label:Rules detail table").unwrap();
    const RULES: &str = "Rules";
    assert_eq!(cell(&app, RULES, "*, secrets"), warning);
    // Resources `*` (first rule) and Verbs `*` (second) are both grants to everything.
    assert_eq!(cell(&app, RULES, "* >> nth=0"), warning);
    assert_eq!(cell(&app, RULES, "* >> nth=1"), warning);
    assert_eq!(cell(&app, RULES, "nodes"), text);
    assert_eq!(cell(&app, RULES, "apps"), text);
    assert!(
        fixture.requests().iter().all(|r| r["method"] == "GET"),
        "toned detail tables only read"
    );
}
