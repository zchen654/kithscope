//! Actual component layout assertions from final mount frames. Approximate
//! headless text metrics do not establish AppKit typography, clipping or input.
use crate::test_wait::StateWait;
use nsh_core::{
    AccessibilityRole, Bounds, MountBatch, MountItem, NodeId, Points, ROOT_ID, Size, element::Root,
    prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

const EPSILON: f32 = 1.;

#[test]
fn expanded_detail_fact_labels_have_a_real_lane_at_compact_and_standard_sizes() {
    for width in [1100., 1280., 1440.] {
        let fixture = crate::resource_workflow_tests::Fixture::new();
        fixture.control("legacy-lists.json", &serde_json::json!(true));
        fixture.control("legacy-object.json",&serde_json::json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Pod","resourceVersion":"1"},"spec":{"nodeName":"geometry-node","serviceAccountName":"geometry-service-account","containers":[{"name":"app","image":"fixture:v1"}]},"status":{"phase":"Running","qosClass":"Guaranteed"}}));
        let config = EngineConfig {
            viewport: Size::new(px(width), px(720.)),
            environment: nsh_core::platform::Environment {
                os: nsh_core::platform::Os::MacOs,
                reduce_motion: true,
                ..Default::default()
            },
            ui_sets: vec![nsh_base::registry(), crate::tsx::registry()],
            ..EngineConfig::new(crate::tsx::bundle())
        };
        let mut app = Headless::start(config).unwrap();
        let observed = Arc::new(Mutex::new(Geometry::default()));
        let frames = observed.clone();
        app.observe(move |_, batch| frames.lock().unwrap().apply(batch));
        app.first_render().unwrap();
        app.wait_state("text:10000 in scope").unwrap();
        crate::resource_workflow_tests::connect(&mut app, &fixture);
        app.press("label:Pods").unwrap();
        app.wait_state("text:owned-legacy-resource").unwrap();
        app.press("text:owned-legacy-resource").unwrap();
        app.wait_state("label:Open resource in tab").unwrap();
        app.press("label:Open resource in tab").unwrap();
        app.wait_state("text:geometry-service-account").unwrap();
        let g = observed.lock().unwrap().clone();
        let text_rect = |text: &str| {
            let ids: Vec<_> = g
                .nodes
                .iter()
                .filter_map(|(id, node)| {
                    (node.text.as_deref() == Some(text) && g.in_tree(*id)).then_some(*id)
                })
                .collect();
            assert_eq!(ids.len(), 1, "One attached text node for {text}");
            g.root_rect(ids[0]).expect("Text has a mounted frame")
        };
        // From 1000pt of content width (1280 and 1440 here, not 1100) the
        // page's rail sits beside the main column; narrower, it stacks below.
        let wide = width >= 1280.;
        let attached = |text: &str| {
            g.nodes
                .iter()
                .any(|(id, node)| node.text.as_deref() == Some(text) && g.in_tree(*id))
        };
        assert!(
            attached("Identity"),
            "The rail's Identity card is present at {width}"
        );
        let mut value_lanes: Vec<f32> = Vec::new();
        for (name, value) in [
            ("Node", "geometry-node"),
            ("QoS class", "Guaranteed"),
            ("Service account", "geometry-service-account"),
        ] {
            // The summary strip and the rail name some facts too: the Details
            // pair is the label and value that share a row. A value naming a
            // resource is a control in the lane; its text sits inside it after
            // the arrow.
            let values = match g.find(&format!("Open {name} {value}"), None)[..] {
                [control] => vec![g.root_rect(control).expect("Link has a mounted frame")],
                _ => text_rects(&g, value),
            };
            let (label, value) = same_row(text_rects(&g, name), values);
            assert!(
                value.x >= label.right() + 8.,
                "{name} and its value overlap at {width}: {label:?}, {value:?}"
            );
            near(
                value.x - label.x,
                140.,
                "Label container plus gap defines a stable value lane",
            );
            if !value_lanes.iter().any(|x| (x - value.x).abs() <= EPSILON) {
                value_lanes.push(value.x);
            }
        }
        assert_eq!(
            value_lanes.len(),
            1,
            "Details facts share one value lane at {width}"
        );
        let overflow = contained_text_overflow(&g);
        assert!(
            overflow.is_empty(),
            "Pod page at {width}:\n{}",
            overflow.join("\n")
        );
        let identity = text_rect("Identity");
        let relationships = text_rect("Relationships");
        near(relationships.x, identity.x, "Rail cards share one lane");
        assert!(relationships.y < identity.y, "Relationships lead the rail");
        if wide {
            assert!(
                identity.x > value_lanes[0] + 300.,
                "The rail sits beside the main column: {identity:?}"
            );
        } else {
            assert!(
                identity.x < value_lanes[0],
                "The rail stacks under the main column at {width}: {identity:?}"
            );
        }
        app.press("label:Networking").unwrap();
        app.wait_state("label:Services").unwrap();
        app.press("label:Services").unwrap();
        app.wait_state("text:web-service").unwrap();
        app.press("text:web-service").unwrap();
        app.wait_state("text:10.0.0.8").unwrap();
        app.press("label:Open resource in tab").unwrap();
        app.wait_state("label:Work tab Service · web-service")
            .unwrap();
        let g = observed.lock().unwrap().clone();
        let rect = |text: &str| {
            let ids: Vec<_> = g
                .nodes
                .iter()
                .filter_map(|(id, node)| {
                    (node.text.as_deref() == Some(text) && g.in_tree(*id)).then_some(*id)
                })
                .collect();
            assert_eq!(ids.len(), 1, "One attached generic detail text: {text}");
            g.root_rect(ids[0]).unwrap()
        };
        // The summary strip repeats the first facts; Details pairs share a row.
        let (label, value) = same_row(text_rects(&g, "Cluster IP"), text_rects(&g, "10.0.0.8"));
        assert!(
            value.x >= label.right() + 8.,
            "Generic field separation at {width}: {label:?}, {value:?}"
        );
        near(
            value.x - label.x,
            140.,
            "Generic and typed details share a fixed label lane",
        );
        assert!(
            rect("Node port").x - rect("Protocol").x >= 96.,
            "Adjacent column headings retain their minimum separation"
        );
        let overflow = contained_text_overflow(&g);
        assert!(
            overflow.is_empty(),
            "Service page at {width}:\n{}",
            overflow.join("\n")
        );
        assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
    }
}

#[test]
fn expanded_pages_keep_long_values_inside_their_cards() {
    const NODE: &str = "virtual-kubelet-ap-southeast-1a-0123456789-abcdefghij-klmnopqrst";
    const IMAGE: &str = "registry.example.invalid/platform/observability/collectors/an-image-with-a-long-name:v1.2.3-build.4567890";
    let label = serde_json::json!({
        "app.kubernetes.io/a-long-label-name-for-geometry": "a-label-value-that-goes-on-for-a-while-0123456789",
        "short": "x"
    });
    let pod = serde_json::json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Pod-with-a-long-uid-0123456789abcdef","resourceVersion":"1","labels":label,
        "ownerReferences":[{"apiVersion":"apps/v1","kind":"ReplicaSet","name":"a-replicaset-with-a-long-generated-name-0123456789-abcdefghij","uid":"owner-uid","controller":true}]},
        "spec":{"nodeName":NODE,"serviceAccountName":"a-service-account-with-a-long-name-0123456789",
            "containers":[{"name":"a-container-with-a-long-name-0123456789","image":IMAGE,
                "resources":{"requests":{"cpu":"250m","memory":"128Mi"},"limits":{"memory":"256Mi"}},
                "ports":[{"name":"a-long-port","containerPort":8080}]}]},
        "status":{"phase":"Running","qosClass":"Burstable","podIP":"172.16.100.200",
            "containerStatuses":[{"name":"a-container-with-a-long-name-0123456789","ready":true,"restartCount":3,"image":IMAGE}]}});
    let deployment = serde_json::json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Deployment","resourceVersion":"1","generation":1,"labels":label,
        "annotations":{"deployment.kubernetes.io/revision":"12345"}},
        "spec":{"replicas":3,"strategy":{"type":"RollingUpdate","rollingUpdate":{"maxSurge":"25%","maxUnavailable":"25%"}},"selector":{"matchLabels":{"app":"owned"}},
            "template":{"metadata":{"labels":{"app":"owned"}},"spec":{"containers":[{"name":"a-container-with-a-long-name-0123456789","image":IMAGE}]}}},
        "status":{"replicas":3,"readyReplicas":2,"updatedReplicas":3,"availableReplicas":2,"unavailableReplicas":1,"observedGeneration":1}});
    for (kind, list, object) in [
        ("Pod", "Pods", pod),
        ("Deployment", "Deployments", deployment),
    ] {
        for width in [1100., 1440.] {
            let fixture = crate::resource_workflow_tests::Fixture::new();
            fixture.control("legacy-lists.json", &serde_json::json!(true));
            fixture.control("legacy-object.json", &object);
            let config = EngineConfig {
                viewport: Size::new(px(width), px(900.)),
                environment: nsh_core::platform::Environment {
                    os: nsh_core::platform::Os::MacOs,
                    reduce_motion: true,
                    ..Default::default()
                },
                ui_sets: vec![nsh_base::registry(), crate::tsx::registry()],
                ..EngineConfig::new(crate::tsx::bundle())
            };
            let mut app = Headless::start(config).unwrap();
            let observed = Arc::new(Mutex::new(Geometry::default()));
            let frames = observed.clone();
            app.observe(move |_, batch| frames.lock().unwrap().apply(batch));
            app.first_render().unwrap();
            app.wait_state("text:10000 in scope").unwrap();
            crate::resource_workflow_tests::connect(&mut app, &fixture);
            app.press(&format!("label:{list}")).unwrap();
            app.wait_state("text:owned-legacy-resource").unwrap();
            app.press("text:owned-legacy-resource").unwrap();
            app.wait_state("label:Open resource in tab").unwrap();
            crate::resource_workflow_tests::wait_fragment(&mut app, "a-container-with-a-long-name");
            let overflow = contained_text_overflow(&observed.lock().unwrap());
            assert!(
                overflow.is_empty(),
                "{kind} inspector at {width}: text outside its container:\n{}",
                overflow.join("\n")
            );
            app.press("label:Open resource in tab").unwrap();
            app.wait_state(&format!("label:Work tab {kind} · owned-legacy-resource"))
                .unwrap();
            app.wait_state("text:Identity").unwrap();
            if kind == "Pod" {
                app.wait_state(&format!("label:Node {NODE}")).unwrap();
            }
            let g = observed.lock().unwrap().clone();
            let overflow = contained_text_overflow(&g);
            assert!(
                overflow.is_empty(),
                "{kind} page at {width}: text outside its container:\n{}",
                overflow.join("\n")
            );
            assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
        }
    }
}

#[track_caller]
fn assert_contained(g: &Geometry, label: &str) {
    let overflow = contained_text_overflow(g);
    assert!(
        overflow.is_empty(),
        "{label}: text outside its container:\n{}",
        overflow.join("\n")
    );
}

/// Visible text that extends horizontally past any ancestor up to its nearest
/// scroll view (whose content may legitimately be wider).
fn contained_text_overflow(g: &Geometry) -> Vec<String> {
    let mut found = Vec::new();
    for (id, node) in &g.nodes {
        let Some(text) = node.text.as_deref().filter(|t| !t.trim().is_empty()) else {
            continue;
        };
        if !g.in_tree(*id) {
            continue;
        }
        let Some(rect) = g.root_rect(*id) else {
            continue;
        };
        let mut parent = node.parent;
        while let Some(ancestor) = parent.filter(|p| *p != ROOT_ID) {
            let Some(mounted) = g.nodes.get(&ancestor) else {
                break;
            };
            if mounted.scroll {
                break;
            }
            // Zero-size views are positioning layers (a table's rows), not boxes.
            if let Some(outer) = g.root_rect(ancestor).filter(|r| r.w > 0. && r.h > 0.)
                && (rect.x < outer.x - EPSILON || rect.right() > outer.right() + EPSILON)
            {
                // Name the nearest labelled view so a failure says which control.
                let mut owner = Some(ancestor);
                let mut name = None;
                while let Some(id) = owner {
                    let Some(n) = g.nodes.get(&id) else { break };
                    if let Some(label) = n.label.as_deref() {
                        name = Some(label.to_owned());
                        break;
                    }
                    owner = n.parent;
                }
                found.push(format!(
                    "{text:?} {rect:?} outside {outer:?} in {}",
                    name.unwrap_or_default()
                ));
                break;
            }
            parent = mounted.parent;
        }
    }
    found.sort();
    found
}

fn text_rects(g: &Geometry, text: &str) -> Vec<Rect> {
    g.nodes
        .iter()
        .filter(|(id, node)| node.text.as_deref() == Some(text) && g.in_tree(**id))
        .filter_map(|(id, _)| g.root_rect(*id))
        .collect()
}

/// The label and value that share a row, when a page names a fact twice.
fn same_row(labels: Vec<Rect>, values: Vec<Rect>) -> (Rect, Rect) {
    labels
        .into_iter()
        .flat_map(|label| values.iter().map(move |value| (label, *value)))
        .min_by(|(a, x), (b, y)| (a.y - x.y).abs().total_cmp(&(b.y - y.y).abs()))
        .expect("Fact label and value are mounted")
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}
impl Rect {
    fn from_bounds(bounds: Bounds<Points>) -> Self {
        Self {
            x: bounds.origin.x.0,
            y: bounds.origin.y.0,
            w: bounds.size.width.0,
            h: bounds.size.height.0,
        }
    }
    fn right(self) -> f32 {
        self.x + self.w
    }
    fn bottom(self) -> f32 {
        self.y + self.h
    }
    fn positive(self) -> bool {
        [self.x, self.y, self.w, self.h]
            .iter()
            .all(|v| v.is_finite())
            && self.w > 0.
            && self.h > 0.
    }
    fn contains(self, other: Self) -> bool {
        other.positive()
            && other.x >= self.x - EPSILON
            && other.y >= self.y - EPSILON
            && other.right() <= self.right() + EPSILON
            && other.bottom() <= self.bottom() + EPSILON
    }
    fn overlaps(self, other: Self) -> bool {
        self.x.max(other.x) < self.right().min(other.right()) - EPSILON
            && self.y.max(other.y) < self.bottom().min(other.bottom()) - EPSILON
    }
}

#[derive(Clone, Default)]
struct Mounted {
    parent: Option<NodeId>,
    frame: Option<Rect>,
    label: Option<String>,
    /// Its `testID`, which finds it too once it has an accessibility label.
    test_id: Option<String>,
    text: Option<String>,
    role: Option<AccessibilityRole>,
    hidden: bool,
    cursor: nsh_core::Cursor,
    clips: bool,
    overflow: Option<Rect>,
    scroll: bool,
}
/// One reusable observer of actual final geometry, independent of app layout
/// constants/signals. These tests stay at scroll offset zero; scroll content is
/// deliberately excluded from viewport-containment assertions.
#[derive(Clone, Default)]
struct Geometry {
    nodes: HashMap<NodeId, Mounted>,
    native_readers: Vec<NodeId>,
    deleted_readers: Vec<NodeId>,
}
impl Geometry {
    fn apply(&mut self, batch: &MountBatch) {
        for item in &batch.items {
            match item {
                MountItem::Create { id, kind } => {
                    self.nodes.entry(*id).or_default().scroll =
                        matches!(kind, nsh_core::ViewKind::Scroll)
                }
                MountItem::Insert { parent, child, .. } => {
                    self.nodes.entry(*child).or_default().parent = Some(*parent)
                }
                MountItem::Remove { id } => self.nodes.entry(*id).or_default().parent = None,
                MountItem::Delete { id } => {
                    if self.native_readers.contains(id) {
                        self.deleted_readers.push(*id);
                    }
                    self.nodes.remove(id);
                }
                MountItem::Frame { id, frame } => {
                    self.nodes.entry(*id).or_default().frame = Some(Rect::from_bounds(*frame))
                }
                MountItem::ViewProps { id, props } => {
                    let node = self.nodes.entry(*id).or_default();
                    // Static text keeps its content for VoiceOver; geometry tests
                    // find such text by its test ID instead of an AX label.
                    node.label = props
                        .accessibility
                        .label
                        .as_deref()
                        .or(props.test_id.as_deref())
                        .map(str::to_owned);
                    if node.label.as_deref() == Some("Retained log reader")
                        && !self.native_readers.contains(id)
                    {
                        self.native_readers.push(*id);
                    }
                    node.test_id = props.test_id.as_deref().map(str::to_owned);
                    node.role = Some(props.accessibility.role);
                }
                MountItem::AccessibilityLabel { id, label } => {
                    self.nodes.entry(*id).or_default().label = label.as_deref().map(str::to_owned);
                }
                MountItem::Text { id, text, .. } => {
                    self.nodes.entry(*id).or_default().text = Some(text.text.to_string());
                }
                MountItem::ViewStyle { id, style } => {
                    let node = self.nodes.entry(*id).or_default();
                    node.hidden = style.hidden;
                    node.cursor = style.cursor;
                    node.clips = style.overflow_hidden;
                }
                MountItem::Overflow { id, extent } => {
                    self.nodes.entry(*id).or_default().overflow = extent.map(Rect::from_bounds);
                }
                _ => {}
            }
        }
    }
    fn in_tree(&self, mut id: NodeId) -> bool {
        for _ in 0..128 {
            if id == ROOT_ID {
                return true;
            }
            let Some(node) = self.nodes.get(&id) else {
                return false;
            };
            if node.hidden {
                return false;
            }
            let Some(parent) = node.parent else {
                return false;
            };
            id = parent;
        }
        false
    }
    fn descendant(&self, mut id: NodeId, ancestor: NodeId) -> bool {
        for _ in 0..128 {
            if id == ancestor {
                return true;
            }
            let Some(parent) = self.nodes.get(&id).and_then(|node| node.parent) else {
                return false;
            };
            id = parent;
        }
        false
    }
    fn root_rect(&self, id: NodeId) -> Option<Rect> {
        let mut bounds = self.nodes.get(&id)?.frame?;
        let mut parent = self.nodes.get(&id)?.parent?;
        for _ in 0..128 {
            if parent == ROOT_ID {
                return Some(bounds);
            }
            let node = self.nodes.get(&parent)?;
            let frame = node.frame?;
            bounds.x += frame.x;
            bounds.y += frame.y;
            parent = node.parent?;
        }
        None
    }
    fn find(&self, label: &str, role: Option<AccessibilityRole>) -> Vec<NodeId> {
        self.nodes
            .iter()
            .filter_map(|(id, node)| {
                ((node.label.as_deref() == Some(label) || node.test_id.as_deref() == Some(label))
                    && role.is_none_or(|role| node.role == Some(role))
                    && self.in_tree(*id))
                .then_some(*id)
            })
            .collect()
    }
    fn id(&self, label: &str, role: Option<AccessibilityRole>) -> NodeId {
        let ids = self.find(label, role);
        assert_eq!(
            ids.len(),
            1,
            "one attached node labelled {label}, role {role:?}"
        );
        ids[0]
    }
    fn labelled(&self, label: &str) -> Rect {
        self.root_rect(self.id(label, None))
            .unwrap_or_else(|| panic!("frame for {label}"))
    }
    fn button(&self, label: &str) -> (NodeId, Rect) {
        let id = self.id(label, Some(AccessibilityRole::Button));
        (
            id,
            self.root_rect(id)
                .unwrap_or_else(|| panic!("button frame for {label}")),
        )
    }
    fn control_text(&self, label: &str, role: AccessibilityRole, value: &str) -> (Rect, Rect) {
        let button = self.id(label, Some(role));
        let hit = self.root_rect(button).expect("control frame");
        let texts: Vec<_> = self
            .nodes
            .iter()
            .filter_map(|(id, node)| {
                (node.text.as_deref() == Some(value)
                    && self.in_tree(*id)
                    && self.descendant(*id, button))
                .then_some(*id)
            })
            .collect();
        assert_eq!(
            texts.len(),
            1,
            "one actual text child in {label} navigation button"
        );
        (
            hit,
            self.root_rect(texts[0]).expect("navigation text frame"),
        )
    }
    fn text_button_in(&self, owner: &str, value: &str) -> Rect {
        let owner = self.id(owner, None);
        let texts: Vec<_> = self
            .nodes
            .iter()
            .filter_map(|(id, node)| {
                (node.text.as_deref() == Some(value)
                    && self.in_tree(*id)
                    && self.descendant(*id, owner))
                .then_some(*id)
            })
            .collect();
        assert_eq!(
            texts.len(),
            1,
            "one {value} text within the named toolbar group"
        );
        let mut id = texts[0];
        for _ in 0..128 {
            let node = &self.nodes[&id];
            if node.role == Some(AccessibilityRole::Button) {
                return self.root_rect(id).expect("toolbar button frame");
            }
            id = node.parent.expect("toolbar text has a button ancestor");
        }
        panic!("toolbar button ancestry exceeds bound");
    }
    fn ready(&self) -> bool {
        [
            "Resource main",
            "Resource header",
            "Namespace and search",
            "Resource table workspace",
        ]
        .iter()
        .all(|label| {
            self.find(label, None)
                .first()
                .is_some_and(|id| self.root_rect(*id).is_some_and(Rect::positive))
        })
    }
    fn assert_no_structural_overflow(&self, label: &str) {
        let id = self.id(label, None);
        let node = &self.nodes[&id];
        if !node.clips
            && let Some(overflow) = node.overflow
        {
            let frame = node.frame.expect("structural frame");
            let local = Rect {
                x: 0.,
                y: 0.,
                ..frame
            };
            assert!(
                local.contains(overflow),
                "{label} has uncontained mounted overflow: {overflow:?} outside {local:?}"
            );
        }
    }
}

#[test]
fn actual_tsx_buttons_and_resource_menu_labels_are_vertically_centered() {
    for (size, color_scheme) in [
        (
            Size::new(px(1280.), px(720.)),
            nsh_core::platform::ColorScheme::Light,
        ),
        (
            Size::new(px(1440.), px(900.)),
            nsh_core::platform::ColorScheme::Dark,
        ),
    ] {
        let config = EngineConfig {
            viewport: size,
            environment: nsh_core::platform::Environment {
                os: nsh_core::platform::Os::MacOs,
                idiom: nsh_core::platform::Idiom::Desktop,
                color_scheme,
                reduce_motion: true,
                ..Default::default()
            },
            ui_sets: vec![nsh_base::registry(), crate::tsx::registry()],
            ..EngineConfig::new(crate::tsx::bundle())
        };
        let mut app = Headless::start(config).unwrap();
        let observed = Arc::new(Mutex::new(Geometry::default()));
        let frames = observed.clone();
        app.observe(move |_, batch| frames.lock().unwrap().apply(batch));
        app.first_render().unwrap();
        app.wait_state("text:10000 in scope").unwrap();
        {
            let geometry = observed.lock().unwrap().clone();
            assert_contained(&geometry, "geometry at line 614");
            let (_, navigation) = geometry.button("Overview");
            // Headless reports no window buttons (as in full screen): the title
            // lane is 2pt under the 6pt sidebar inset, the connection card 50pt,
            // and navigation starts 8pt below it.
            near(
                navigation.y,
                66.,
                "navigation follows the titlebar and connection picker",
            );
            assert!(
                navigation.h >= 30.,
                "density must not shrink navigation hit targets"
            );
            let health = geometry.id("Cluster health", None);
            let frame = geometry.root_rect(health).unwrap();
            // The design replaces the 48pt comparison strip with one row of
            // key-number cards; it must stay one compact row.
            assert!(
                frame.h <= 132.,
                "health comparison leaves room for named issues"
            );
            let texts: Vec<_> = geometry
                .nodes
                .iter()
                .filter_map(|(id, node)| {
                    if node.text.is_some()
                        && geometry.in_tree(*id)
                        && geometry.descendant(*id, health)
                    {
                        geometry.root_rect(*id)
                    } else {
                        None
                    }
                })
                .collect();
            assert!(
                texts.len() >= 6,
                "all three health labels and values are rendered"
            );
            for (i, text) in texts.iter().enumerate() {
                inside(
                    frame,
                    *text,
                    "health label/value stays inside its comparison strip",
                );
                for peer in &texts[i + 1..] {
                    assert!(
                        !text.overlaps(*peer),
                        "health labels and values must not overlap"
                    );
                }
            }
        }
        let assert_centered = |label: &str, role: AccessibilityRole, value: &str| {
            let geometry = observed.lock().unwrap().clone();
            assert_contained(&geometry, "geometry at line 669");
            let (hit, text) = geometry.control_text(label, role, value);
            inside(hit, text, "control label stays in its hit target");
            near(
                text.y + text.h / 2.,
                hit.y + hit.h / 2.,
                &format!("{label} vertical center"),
            );
            (hit, text)
        };
        assert_centered("Browse Pods", AccessibilityRole::Button, "Browse Pods");
        // The Deployment health card is itself the target now.
        let geometry = observed.lock().unwrap().clone();
        let (card, label) = geometry.control_text(
            "Browse Deployments",
            AccessibilityRole::Button,
            "Deployments",
        );
        inside(card, label, "Deployments stays inside its clickable card");
        app.press("label:Pods").unwrap();
        app.wait_state("label:Search pods").unwrap();
        app.wait_state("label:Work tab Pods").unwrap();
        app.wait_state("text:checkout-api-000000-a7f9c").unwrap();
        assert_centered("Work tab Pods", AccessibilityRole::Tab, "Pods");
        app.press("label:Actions for checkout-api-000000-a7f9c")
            .unwrap();
        app.wait_state("label:Inspect resource").unwrap();
        let mut leading = None;
        for label in [
            "Inspect resource",
            "Open in tab",
            "Edit",
            "Open sample logs",
            "Copy resource name",
            "Copy namespace",
        ] {
            let (_, text) = assert_centered(label, AccessibilityRole::Menuitem, label);
            if let Some(x) = leading {
                near(text.x, x, "menu labels share a leading edge");
            }
            leading = Some(text.x);
        }
        assert!(
            !app.screen().enabled("label:Edit").unwrap(),
            "fixture Edit remains disabled"
        );
        app.press_key("escape").unwrap();
        app.press("label:Columns").unwrap();
        app.wait_state("label:Show CPU").unwrap();
        for value in ["CPU", "Memory", "Node", "Age"] {
            assert_centered(&format!("Show {value}"), AccessibilityRole::Button, value);
        }
        app.press_key("escape").unwrap();
        app.press("label:Settings").unwrap();
        app.press("label:Settings Connections").unwrap();
        app.wait_state("label:Add kubeconfig path").unwrap();
        for (label, value) in [
            ("Use ~/.kube/config", "Use ~/.kube/config"),
            ("Import kubeconfig", "Import kubeconfig"),
            ("Connect to cloud", "Connect to cloud"),
            ("Add kubeconfig path", "Add"),
        ] {
            let (hit, text) = assert_centered(label, AccessibilityRole::Button, value);
            if !matches!(label, "Import kubeconfig" | "Connect to cloud") {
                near(
                    text.x + text.w / 2.,
                    hit.x + hit.w / 2.,
                    "text-only action horizontal center",
                );
            }
        }
        assert!(!app.screen().enabled("label:Add kubeconfig path").unwrap());
    }
}
fn near(actual: f32, expected: f32, label: &str) {
    assert!(
        (actual - expected).abs() <= EPSILON,
        "{label}: {actual} vs {expected}"
    );
}
fn same(actual: Rect, expected: Rect, label: &str) {
    near(actual.x, expected.x, label);
    near(actual.y, expected.y, label);
    near(actual.w, expected.w, label);
    near(actual.h, expected.h, label);
}
fn inside(outer: Rect, inner: Rect, label: &str) {
    assert!(
        outer.contains(inner),
        "{label} must be fully contained: inner {inner:?}, outer {outer:?}"
    );
}

#[component]
fn LayoutApp() -> impl IntoElement {
    super::embedded_workspace(true)
}

#[component]
fn DeploymentLayoutApp() -> impl IntoElement {
    let app = super::embedded_workspace(true);
    let state = use_context::<crate::workspace::State>().expect("test-only State");
    // The explicit normalized fixture exercises the longer title and Deployment
    // columns; this is geometry evidence, not real Deployment API evidence.
    state.resource_kind.set(kithscope_kube::Kind::Deployments);
    app
}
fn start(size: Size<Points>) -> (Headless, Arc<Mutex<Geometry>>) {
    start_root(size, crate::test_window::root::<LayoutApp>())
}
fn start_root(size: Size<Points>, root: Root) -> (Headless, Arc<Mutex<Geometry>>) {
    let (mut app, geometry) = mount_root(size, root);
    app.wait_state("text:api-gateway-6f9c7b-x2h8n").unwrap();
    app.wait_until(
        "actual structural mount frames",
        Duration::from_secs(5),
        |_| geometry.lock().unwrap().ready(),
    )
    .unwrap();
    (app, geometry)
}
fn mount_root(size: Size<Points>, root: Root) -> (Headless, Arc<Mutex<Geometry>>) {
    let config = EngineConfig {
        viewport: size,
        environment: nsh_core::platform::Environment {
            os: nsh_core::platform::Os::MacOs,
            idiom: nsh_core::platform::Idiom::Desktop,
            reduce_motion: true,
            ..Default::default()
        },
        header_heights: nsh_core::NO_NATIVE_HEADER,
        ..EngineConfig::new(root)
    };
    let mut app = Headless::start(config).expect("actual fixture layout app");
    let geometry = Arc::new(Mutex::new(Geometry::default()));
    let observed = geometry.clone();
    // Existing start helpers already consume initial shell frames, so attach
    // before first_render instead of trying to infer geometry from visible text.
    app.observe(move |_, batch| observed.lock().unwrap().apply(batch));
    app.first_render().unwrap();
    (app, geometry)
}

/// The embedded workspace (what the TSX app hosts): header over the table,
/// both filling the main area, which fills the viewport.
fn assert_shell(geometry: &Geometry, viewport: Size<Points>) -> (Rect, Rect, Rect) {
    let main = geometry.labelled("Resource main");
    let header = geometry.labelled("Resource header");
    let workspace = geometry.labelled("Resource table workspace");
    let grid = geometry
        .root_rect(
            geometry.id(
                if geometry
                    .find("Pods", Some(AccessibilityRole::Grid))
                    .is_empty()
                {
                    "Deployments"
                } else {
                    "Pods"
                },
                Some(AccessibilityRole::Grid),
            ),
        )
        .expect("actual grid frame");
    let screen = Rect {
        x: 0.,
        y: 0.,
        w: viewport.width.0,
        h: viewport.height.0,
    };
    inside(screen, main, "main workspace");
    inside(main, header, "resource header");
    near(header.x, main.x, "header starts at main edge");
    near(header.y, main.y, "header starts at main top");
    near(header.right(), main.right(), "header fills main width");
    inside(main, workspace, "table workspace");
    near(workspace.x, main.x, "table starts at main edge");
    near(workspace.right(), main.right(), "table fills main width");
    near(
        workspace.y,
        header.bottom(),
        "table follows header without overlap or a gap",
    );
    same(grid, workspace, "grid fills its actual viewport");
    assert!(
        grid.h > main.h / 2.,
        "table must retain a useful body instead of shrinking into chrome"
    );
    for label in ["Resource main", "Resource header"] {
        geometry.assert_no_structural_overflow(label);
    }
    (header, workspace, grid)
}

#[test]
fn deployment_header_and_columns_stay_inside_each_desktop_viewport() {
    for size in [
        Size::new(px(1280.), px(720.)),
        Size::new(px(1440.), px(900.)),
    ] {
        let (_app, observed) = start_root(size, crate::test_window::root::<DeploymentLayoutApp>());
        let geometry = observed.lock().unwrap().clone();
        assert_contained(&geometry, "geometry at line 863");
        let (_pods, pod_geometry) = start(size);
        let pod_geometry = pod_geometry.lock().unwrap().clone();
        assert_contained(&pod_geometry, "pod_geometry at line 865");
        for (pod_label, deployment_label) in [
            ("Namespaces", "Namespaces"),
            ("Search pods", "Search deployments"),
        ] {
            near(
                geometry.labelled(deployment_label).x,
                pod_geometry.labelled(pod_label).x,
                "resource titles do not move scope or search",
            );
        }
        let (header, _, _) = assert_shell(&geometry, size);
        let mut controls = Vec::new();
        for label in ["Resource title", "Resource count", "Namespace and search"] {
            controls.push((label, geometry.labelled(label)));
        }
        assert!(
            geometry.find("Pod list tools", None).is_empty(),
            "Pod filters are not presented as Deployment filters"
        );
        for (index, (label, bounds)) in controls.iter().enumerate() {
            inside(header, *bounds, label);
            for (other_label, other) in &controls[index + 1..] {
                assert!(
                    !bounds.overlaps(*other),
                    "Deployment header {label} overlaps {other_label}"
                );
            }
        }
    }
}

#[test]
fn column_drag_moves_header_and_survives_sorting() {
    let (mut app, observed) = start(Size::new(px(1440.), px(900.)));
    let g = observed.lock().unwrap().clone();
    let before = g.button("sort:status").1.x;
    let handle = g.id("resize:name", None);
    let band = g.nodes[&handle].parent.unwrap();
    let hit = g.root_rect(band).unwrap();
    assert_eq!(g.root_rect(handle).unwrap(), hit);
    assert_eq!(g.nodes[&handle].cursor, nsh_core::Cursor::EwResize);
    assert!(g.button("sort:name").1.right() <= hit.x);
    for fixed in ["logs", "actions", "spacer", "scrollbar"] {
        assert!(g.find(&format!("resize:{fixed}"), None).is_empty());
    }
    let divider = |app: &Headless| app.screen().view_style("id:resize:name").unwrap().unwrap();
    let idle = divider(&app);
    app.hover("id:resize:name").unwrap();
    let hovered = divider(&app);
    assert_eq!(idle.border_widths[1], px(1.));
    assert_eq!(hovered.border_widths[1], px(2.));
    assert_ne!(idle.border_colors[1], hovered.border_colors[1]);
    app.drag_and_hold(
        "id:resize:name",
        Point::new(px(64.), px(0.)),
        nsh_testing::DragOptions::default(),
    )
    .unwrap();
    assert_eq!(divider(&app), hovered);
    app.drop_held().unwrap();
    app.hover("id:sort:name").unwrap();
    assert_eq!(divider(&app), idle);
    let resized = observed.lock().unwrap().clone().button("sort:status").1.x;
    near(
        resized - before,
        64.,
        "column separator follows pointer drag",
    );
    app.press("text:Name").unwrap();
    let sorted = observed.lock().unwrap().clone().button("sort:status").1.x;
    near(sorted, resized, "sorting retains user column width");
}

#[test]
fn table_memory_header_clicks_sort_once_and_leave_room_for_the_chevrons() {
    let (mut app, observed) = start(Size::new(px(1440.), px(900.)));
    let check_header = || {
        let g = observed.lock().unwrap().clone();
        for (key, label, required) in [
            ("memory", "Memory", 50.),
            ("ready", "Ready", 36.),
            ("age", "Age", 24.),
            ("cpu", "CPU", 26.),
        ] {
            let indicator = g.button(&format!("sort:{key}")).1;
            let title = text_rects(&g, label)
                .into_iter()
                .find(|r| (r.y - indicator.y).abs() < 11.)
                .unwrap();
            assert!(indicator.w >= 20. && indicator.h >= 20., "{indicator:?}");
            assert!(
                title.right() <= indicator.x + 0.5 && title.w >= required,
                "{label}: {title:?} {indicator:?}"
            );
        }
        g.button("sort:memory").1.x
    };
    let initial = check_header();
    let order = |app: &mut Headless, a: &str, b: &str| {
        app.wait_until("visible Pod order", Duration::from_secs(4), |screen| {
            let texts = screen.texts();
            let index = |name: &str| texts.iter().position(|s| *s == name);
            index(a).zip(index(b)).is_some_and(|(a, b)| a < b)
        })
        .unwrap();
    };
    app.press("text:Memory").unwrap();
    order(&mut app, "redis-0", "api-gateway-6f9c7b-x2h8n");
    near(
        check_header(),
        initial,
        "direction change keeps the column width",
    );
    app.press("id:sort:memory").unwrap();
    order(
        &mut app,
        "checkout-api-7d8f5c-9fpx3",
        "api-gateway-6f9c7b-x2h8n",
    );
    app.press("text:Memory").unwrap();
    order(
        &mut app,
        "api-gateway-6f9c7b-x2h8n",
        "checkout-api-7d8f5c-9fpx3",
    );
}

#[component]
fn LongLogLayoutApp() -> impl IntoElement {
    let app = super::embedded_workspace(true);
    let state = use_context::<crate::workspace::State>().expect("test-only State");
    // Presentation-only state: no connection, stream or source action. The
    // normal worker may publish an empty LogView without affecting this case.
    state.session.set("p".repeat(253));
    state.log_live.set(true);
    state.logs_open.set(true);
    state.log_container.set("c".repeat(63));
    state.log_containers.set(
        std::iter::once("c".repeat(63))
            .chain((0..40).map(|index| format!("source-{index:02}")))
            .collect(),
    );
    state.log_origin_name.set("connection".repeat(12));
    app
}

fn assert_log_geometry(geometry: &Geometry) -> (Rect, NodeId) {
    let dock = geometry.labelled("Log workspace");
    let header = geometry.labelled("Log header");
    let title = geometry.labelled("Log title");
    inside(
        geometry.labelled("Resource main"),
        dock,
        "visible log workspace",
    );
    inside(dock, header, "log lifecycle toolbar");
    inside(header, title, "long log title");
    assert!(
        title.w >= header.w / 6.,
        "long title retains readable space alongside lifecycle actions"
    );
    let mut actions = vec![("title", title)];
    for label in [
        "Export retained logs",
        "Expand or collapse logs",
        "Stop log stream",
        "Close logs",
    ] {
        let (_, action) = geometry.button(label);
        inside(header, action, label);
        assert!(action.w >= 24., "{label} retains a usable hit region");
        near(
            action.y + action.h / 2.,
            header.y + header.h / 2.,
            "log actions share the toolbar center",
        );
        actions.push((label, action));
    }
    near(
        title.y + title.h / 2.,
        header.y + header.h / 2.,
        "log title shares the toolbar center",
    );
    for (index, (label, bounds)) in actions.iter().enumerate() {
        for (other_label, other) in &actions[index + 1..] {
            assert!(
                !bounds.overlaps(*other),
                "log header {label} overlaps {other_label}: {bounds:?}, {other:?}"
            );
        }
    }
    for group in ["Log search tools", "Log source tools"] {
        let bounds = geometry.labelled(group);
        inside(dock, bounds, group);
        assert!(
            bounds.y >= header.bottom() - EPSILON,
            "{group} must stay below lifecycle actions"
        );
    }
    let search = geometry.labelled("Log search tools");
    inside(
        search,
        geometry.labelled("Find in logs"),
        "retained search input",
    );
    let mut search_controls = vec![geometry.labelled("Find in logs")];
    for label in [
        "Pause or follow logs",
        "Log display options",
        "Regex",
        "Log level filter",
    ] {
        let (_, action) = geometry.button(label);
        inside(search, action, label);
        search_controls.push(action);
    }
    let history = geometry.labelled("Log history navigation");
    inside(dock, history, "history footer");
    for label in [
        "Older retained logs",
        "Newer retained logs",
        "Jump to latest",
    ] {
        inside(history, geometry.button(label).1, label);
    }
    for (index, action) in search_controls.iter().enumerate() {
        for other in &search_controls[index + 1..] {
            assert!(
                !action.overlaps(*other),
                "log search controls must not overlap"
            );
        }
    }
    let source = geometry.labelled("Log source tools");
    for label in [
        "Log container",
        "Previous container logs",
        "Select containers to aggregate",
    ] {
        inside(source, geometry.button(label).1, label);
    }
    let reader = geometry.labelled("Retained log reader");
    inside(dock, reader, "native log reader viewport");
    // Structural usability policy: chrome must not consume over45% of the
    // visible dock. This is independent of toolbar heights/default dock sizes.
    assert!(
        reader.h >= dock.h * 0.55,
        "reader must retain at least55% of log workspace height: reader {reader:?}, dock {dock:?}"
    );
    assert!(
        reader.w >= dock.w / 2.,
        "reader must retain useful workspace width"
    );
    for group in ["Log header", "Log search tools", "Log source tools"] {
        assert!(
            !reader.overlaps(geometry.labelled(group)),
            "reader must not overlap {group}"
        );
    }
    assert_eq!(
        geometry.native_readers.len(),
        1,
        "one persistent registered reader"
    );
    assert!(
        geometry.deleted_readers.is_empty(),
        "reader must not be destroyed during presentation changes"
    );
    (dock, geometry.native_readers[0])
}

#[test]
fn long_live_log_toolbars_fit_and_expansion_preserves_reader_geometry_identity() {
    for size in [
        Size::new(px(1280.), px(720.)),
        Size::new(px(1440.), px(900.)),
    ] {
        let (mut app, observed) = start_root(size, crate::test_window::root::<LongLogLayoutApp>());
        app.wait_state("label:Retained log reader").unwrap();
        let initial = observed.lock().unwrap().clone();
        assert_contained(&initial, "initial at line 1066");
        let (dock, reader) = assert_log_geometry(&initial);
        eprintln!(
            "component log geometry viewport={size:?}, dock={dock:?}, reader={:?}",
            initial.labelled("Retained log reader")
        );
        app.press("label:Log display options").unwrap();
        app.wait_state("label:Log display tools").unwrap();
        let opened = observed.lock().unwrap().clone();
        assert_contained(&opened, "opened at line 1074");
        let display = opened.labelled("Log display tools");
        inside(
            opened.labelled("Application shell"),
            display,
            "log display popover",
        );
        assert!(display.w <= 220., "Display stays compact");
        for label in [
            "Wrap logs",
            "Log timeline",
            "Structured log format",
            "Raw log format",
            "Hide log timestamps",
            "UTC log timestamps",
            "Local log timestamps",
        ] {
            inside(display, opened.labelled(label), label);
        }
        let (_, wrap_text) =
            opened.control_text("Wrap logs", AccessibilityRole::Checkbox, "Wrap lines");
        let (_, timeline_text) =
            opened.control_text("Log timeline", AccessibilityRole::Checkbox, "Timeline");
        near(
            wrap_text.x,
            timeline_text.x,
            "display checkbox labels share one leading spine",
        );
        assert_eq!(
            app.screen()
                .accessibility_state("label:Wrap logs")
                .unwrap()
                .checked,
            Some(nsh_core::Checked::True)
        );
        app.press("label:Wrap logs").unwrap();
        assert_eq!(
            app.screen()
                .accessibility_state("label:Wrap logs")
                .unwrap()
                .checked,
            Some(nsh_core::Checked::False)
        );
        app.press("label:Wrap logs").unwrap();
        app.press_key("escape").unwrap();
        app.wait_for_gone("label:Log display tools", Duration::from_secs(2))
            .unwrap();
        app.press("label:Log level filter").unwrap();
        app.wait_state("label:Log level choices").unwrap();
        let level_geometry = observed.lock().unwrap().clone();
        assert_contained(&level_geometry, "level_geometry at line 1123");
        let choices = level_geometry.labelled("Log level choices");
        inside(
            level_geometry.labelled("Application shell"),
            choices,
            "log level menu",
        );
        for level in [
            "All levels",
            "Warn & error",
            "Trace",
            "Debug",
            "Info",
            "Warn",
            "Error",
            "Fatal",
            "Unknown",
        ] {
            inside(
                choices,
                level_geometry.button(&format!("Filter logs: {level}")).1,
                level,
            );
        }
        app.press("label:Filter logs: Warn & error").unwrap();
        app.wait_state("label:Show logs around first match")
            .unwrap();
        app.press("label:Show logs around first match").unwrap();
        app.press("label:Log time navigation").unwrap();
        app.wait_state("label:Log time controls").unwrap();
        let time_geometry = observed.lock().unwrap().clone();
        assert_contained(&time_geometry, "time_geometry at line 1153");
        let time = time_geometry.labelled("Log time controls");
        inside(
            time_geometry.labelled("Application shell"),
            time,
            "time popover",
        );
        for label in [
            "Load live log tail",
            "Load last 5m of logs",
            "Load last 24h of logs",
            "Exact log date and time",
            "Jump to loaded log time",
            "Load logs from exact time",
        ] {
            inside(time, time_geometry.labelled(label), label);
        }
        app.type_text("label:Exact log date and time", "invalid-date")
            .unwrap();
        app.press("label:Jump to loaded log time").unwrap();
        app.wait_state("text:Use YYYY-MM-DD HH:MM:SS, or an RFC3339 time with an explicit offset.")
            .unwrap();
        app.press_key("escape").unwrap();
        app.wait_for_gone("label:Log time controls", Duration::from_secs(2))
            .unwrap();
        assert_eq!(
            observed.lock().unwrap().native_readers,
            initial.native_readers
        );
        app.press("role:button[Expand or collapse logs]").unwrap();
        app.wait_until("logs expanded", crate::test_wait::STATE_GUARD, |s| {
            s.selected("role:button[Expand or collapse logs]") == Ok(true)
        })
        .unwrap();
        let expanded = observed.lock().unwrap().clone();
        assert_contained(&expanded, "expanded at line 1187");
        let (expanded_bounds, expanded_reader) = assert_log_geometry(&expanded);
        assert_eq!(expanded_reader, reader);
        assert!(
            expanded_bounds.h > dock.h,
            "expanded presentation actually gains height"
        );
        app.press("role:button[Expand or collapse logs]").unwrap();
        app.wait_until("logs collapsed", crate::test_wait::STATE_GUARD, |s| {
            s.selected("role:button[Expand or collapse logs]") == Ok(false)
        })
        .unwrap();
        let restored = observed.lock().unwrap().clone();
        assert_contained(&restored, "restored at line 1199");
        let (restored_bounds, restored_reader) = assert_log_geometry(&restored);
        same(restored_bounds, dock, "collapse restores dock bounds");
        assert_eq!(
            restored_reader, reader,
            "presentation changes preserve native reader identity"
        );
        same(
            restored.labelled("Retained log reader"),
            initial.labelled("Retained log reader"),
            "collapse restores native reader viewport",
        );
    }
}

#[test]
fn many_log_containers_use_bounded_scrollable_choices_and_controlled_close() {
    for size in [
        Size::new(px(1280.), px(720.)),
        Size::new(px(1440.), px(900.)),
    ] {
        let (mut app, observed) = start_root(size, crate::test_window::root::<LongLogLayoutApp>());
        app.wait_state("label:Retained log reader").unwrap();
        let reader = observed.lock().unwrap().native_readers[0];
        app.press("label:Log container").unwrap();
        app.wait_state("label:Log container choices").unwrap();
        let open = observed.lock().unwrap().clone();
        assert_contained(&open, "open at line 1225");
        let shell = open.labelled("Application shell");
        let choices = open.labelled("Log container choices scroll");
        inside(shell, choices, "container chooser scroll viewport");
        assert!(
            choices.h < shell.h / 2.,
            "many container choices must not cover the whole window"
        );
        app.scroll("label:Log container choices scroll", px(2000.))
            .unwrap();
        app.press("label:Use log container source-39").unwrap();
        app.wait_for_gone("label:Log container choices", Duration::from_secs(2))
            .unwrap();
        app.wait_state("text:source-39").unwrap();

        app.press("label:Select containers to aggregate").unwrap();
        app.wait_state("label:Aggregate container choices").unwrap();
        assert!(!app.screen().enabled("label:Show combined logs").unwrap());
        app.press(&format!("label:Aggregate container {}", "c".repeat(63)))
            .unwrap();
        assert!(!app.screen().enabled("label:Show combined logs").unwrap());
        let open = observed.lock().unwrap().clone();
        assert_contained(&open, "open at line 1246");
        let choices = open.labelled("Aggregate container choices scroll");
        inside(shell, choices, "aggregate chooser scroll viewport");
        inside(
            shell,
            open.button("Show combined logs").1,
            "aggregate action stays outside bounded scroll content",
        );
        assert!(choices.h < shell.h / 2.);
        app.scroll("label:Aggregate container choices scroll", px(2000.))
            .unwrap();
        app.press("label:Aggregate container source-39").unwrap();
        assert!(app.screen().enabled("label:Show combined logs").unwrap());
        // Escape closes the chooser without touching the reader behind it.
        app.press_key("escape").unwrap();
        app.wait_for_gone("label:Aggregate container choices", Duration::from_secs(2))
            .unwrap();
        app.wait_state("label:Retained log reader").unwrap();
        app.press("label:Select containers to aggregate").unwrap();
        app.wait_state("label:Aggregate container choices").unwrap();
        app.press_key("escape").unwrap();
        app.wait_for_gone("label:Aggregate container choices", Duration::from_secs(2))
            .unwrap();
        let final_geometry = observed.lock().unwrap().clone();
        assert_contained(&final_geometry, "final_geometry at line 1269");
        assert_eq!(final_geometry.native_readers, vec![reader]);
        assert!(final_geometry.deleted_readers.is_empty());
        // Selection/navigation only: no Start action and no actual connection.
    }
}

#[component]
fn EditLayoutApp() -> impl IntoElement {
    provide_context(crate::editing::LayoutIdentity(format!(
        "{} · {} (https://owned-layout.invalid:6443) · kithscope-lab · Pods / {} · UID 12345678-1234-1234-1234-123456789012 · version 1234567890",
        "Connection ".repeat(10),
        "context/".repeat(128),
        "p".repeat(253),
    )));
    let app = super::embedded_workspace(true);
    let state = use_context::<crate::workspace::State>().expect("test-only State");
    state.edit.layout_fixture(
        "The resource changed since this draft was opened. Keep your local changes, reload the original UID and validate a fresh review before applying. ".repeat(3),
        "metadata:\n  annotations:\n    local-copy: retained\n".repeat(50),
    );
    app
}

#[test]
fn editor_target_validation_retained_copy_and_actions_leave_a_usable_document() {
    for size in [
        Size::new(px(1280.), px(720.)),
        Size::new(px(1440.), px(900.)),
    ] {
        let (mut app, observed) = mount_root(size, crate::test_window::root::<EditLayoutApp>());
        app.wait_state("label:Resource YAML draft").unwrap();
        let geometry = observed.lock().unwrap().clone();
        assert_contained(&geometry, "geometry at line 1301");
        let page = geometry.labelled("Resource edit workspace");
        inside(
            geometry.labelled("Application shell"),
            page,
            "resource edit route",
        );
        near(
            page.x,
            geometry.labelled("Resource main").x,
            "editor preserves sidebar",
        );
        let header = geometry.labelled("Resource edit header");
        let target = geometry.labelled("Immutable edit target");
        let notice = geometry.labelled("Edit validation notice");
        let search = geometry.labelled("Search edit YAML");
        let actions = geometry.labelled("Resource edit actions");
        let draft = geometry.labelled("Resource edit document");
        let retained = geometry.labelled("Retained edit document");
        eprintln!(
            "component edit geometry viewport={size:?}, page={page:?}, draft={draft:?}, retained={retained:?}, actions={actions:?}"
        );
        for bounds in [header, target, notice, search, actions, draft, retained] {
            inside(page, bounds, "edit content remains inside workspace");
        }
        assert!(
            draft.h >= page.h / 4.,
            "retained-copy mode must leave a readable primary document: draft {draft:?}, page {page:?}"
        );
        assert!(
            !draft.overlaps(retained),
            "fresh and retained documents stay separate"
        );
        assert!(retained.h >= 120., "retained copy remains readable");
        for label in ["Keep draft & close", "Discard draft"] {
            let button = geometry.text_button_in("Resource edit header", label);
            inside(header, button, label);
            near(
                button.y + button.h / 2.,
                header.y + header.h / 2.,
                "header action baseline",
            );
        }
        let mut action_bounds = Vec::new();
        for label in ["Validate & review", "Reload from cluster"] {
            let button = geometry.text_button_in("Resource edit actions", label);
            inside(actions, button, label);
            near(
                button.y + button.h / 2.,
                actions.y + actions.h / 2.,
                "edit action baseline",
            );
            assert!(!draft.overlaps(button) && !retained.overlaps(button));
            for previous in &action_bounds {
                assert!(!button.overlaps(*previous));
            }
            action_bounds.push(button);
        }
        // Fixture has no accepted target/preview: layout testing must never
        // enable Apply, load kubeconfig or issue Kubernetes requests.
        for label in ["Validate & review", "Reload from cluster"] {
            assert!(
                !app.screen().enabled(&format!("text:{label}")).unwrap(),
                "presentation fixtures have no accepted target: {label}"
            );
        }
        app.press("text:Discard retained copy").unwrap();
        app.wait_for_gone("label:Retained local draft", Duration::from_secs(2))
            .unwrap();
        let without_copy = observed.lock().unwrap().clone();
        assert_contained(&without_copy, "without_copy at line 1379");
        let larger = without_copy.labelled("Resource edit document");
        assert!(
            larger.w * larger.h > draft.w * draft.h,
            "discarding retained copy gives its space back to the document"
        );
        same(
            without_copy.labelled("Resource edit actions"),
            actions,
            "discard preserves review actions",
        );
    }
}

#[test]
fn appearance_color_rows_and_editor_fit_without_replacing_the_settings_controls() {
    for (width, height, mode) in [(1280., 720., "Light"), (1440., 900., "Dark")] {
        let config = EngineConfig {
            viewport: Size::new(px(width), px(height)),
            environment: nsh_core::platform::Environment {
                os: nsh_core::platform::Os::MacOs,
                idiom: nsh_core::platform::Idiom::Desktop,
                reduce_motion: true,
                ..Default::default()
            },
            ui_sets: vec![nsh_base::registry(), crate::tsx::registry()],
            ..EngineConfig::new(crate::tsx::bundle())
        };
        let mut app = Headless::start(config).unwrap();
        let observed = Arc::new(Mutex::new(Geometry::default()));
        let frames = observed.clone();
        app.observe(move |_, batch| frames.lock().unwrap().apply(batch));
        app.first_render().unwrap();
        app.wait_state("text:10000 in scope").unwrap();
        app.press("label:Settings").unwrap();
        app.press(&format!("label:Appearance {mode}")).unwrap();
        // Custom colors sit in a group that opens on request.
        app.press("label:Customize colors").unwrap();
        app.wait_state("label:Customize Accent").unwrap();
        app.wait(Duration::from_millis(100)).unwrap();
        let before = observed.lock().unwrap().clone();
        assert_contained(&before, "before at line 1419");
        let page = before.labelled("Settings page");
        let control = before.id("Customize Accent", Some(AccessibilityRole::Button));
        let mut previous: Option<Rect> = None;
        for label in [
            "Customize Accent",
            "Customize Background",
            "Customize Foreground",
        ] {
            let frame = before
                .root_rect(before.id(label, Some(AccessibilityRole::Button)))
                .unwrap();
            assert!(
                frame.x >= page.x && frame.right() <= page.right() + EPSILON,
                "color value stays inside the page column: {frame:?} in {page:?}"
            );
            if let Some(prior) = previous {
                assert_eq!(frame.x, prior.x);
                assert_eq!(frame.w, prior.w);
                assert!(!frame.overlaps(prior));
            }
            previous = Some(frame);
        }
        app.press("label:Customize Accent").unwrap();
        app.wait_state("label:Accent hex color").unwrap();
        let opened = observed.lock().unwrap().clone();
        assert_contained(&opened, "opened at line 1444");
        let editor = opened.labelled("Accent color editor");
        inside(
            Rect {
                x: 0.,
                y: 0.,
                w: width,
                h: height,
            },
            editor,
            "color popup fits the viewport",
        );
        app.clear("label:Accent hex color").unwrap();
        app.type_text("label:Accent hex color", "#4A5568").unwrap();
        app.submit("label:Accent hex color").unwrap();
        app.press("label:Apply Accent color").unwrap();
        app.wait_state("text:#4A5568").unwrap();
        let after = observed.lock().unwrap().clone();
        assert_contained(&after, "after at line 1461");
        assert_eq!(
            after.id("Customize Accent", Some(AccessibilityRole::Button)),
            control,
            "color editing updates retained controls in place"
        );
    }
}

#[component]
fn ProbesLayoutApp() -> impl IntoElement {
    view().w(px(320.)).child(
        crate::resource_overview::container_probes().probes(
            "Readiness\tHTTP\tGET /readiness/with/a/long/path/ → http\t5s\t10s\t1s".to_owned(),
        ),
    )
}

/// A long probe target truncates inside its column: it never runs over the
/// timings beside it (seen as "→ ht5s" over Delay).
#[test]
fn a_long_probe_target_stays_out_of_the_timing_columns() {
    let (mut app, geometry) = mount_root(
        Size::new(px(480.), px(200.)),
        crate::test_window::root::<ProbesLayoutApp>(),
    );
    app.wait_state("text:5s").unwrap();
    app.wait(Duration::from_millis(200)).unwrap();
    let g = geometry.lock().unwrap();
    let text = |value: &str| {
        let (id, _) = g
            .nodes
            .iter()
            .find(|(id, n)| n.text.as_deref() == Some(value) && g.in_tree(**id))
            .unwrap_or_else(|| panic!("text {value}"));
        g.root_rect(*id).unwrap()
    };
    let target = text("GET /readiness/with/a/long/path/ → http");
    let delay = text("5s");
    assert!(
        target.right() <= delay.x + 0.5,
        "the target ends before Delay: {} vs {}",
        target.right(),
        delay.x
    );
}
