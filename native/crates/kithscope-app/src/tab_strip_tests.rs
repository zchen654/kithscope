//! The work-tab strip over frames: which tabs read as selected in every mounted
//! batch, where the selection pill is and whether a move of it animates, and
//! what the strip scrolls. A batch is what a platform draws, so an intermediate
//! batch is a visible frame. Headless frames prove placement and ordering, not
//! native appearance or presented motion.
use crate::resource_workflow_tests::{Fixture, connect};
use crate::test_wait::StateWait;
use nsh_core::{
    AccessibilityRole, Command, MountBatch, MountItem, NodeId, PointerEvents, ViewKind,
    platform::{Environment, Os},
    prelude::px,
};
use nsh_testing::Headless;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
    x: f32,
    w: f32,
}

#[derive(Default)]
struct Node {
    parent: Option<NodeId>,
    frame: Option<(f32, f32, f32, f32)>,
    label: Option<String>,
    role: Option<AccessibilityRole>,
    selected: bool,
    test_id: Option<String>,
    passive: bool,
    hidden: bool,
    scroll: bool,
}

/// One move of the selection pill: where it went in the tab list, whether the
/// platform animates it, and the selected tab's span in that same batch.
#[derive(Clone, Debug)]
struct Move {
    step: String,
    to: Span,
    animated: bool,
    selected: Option<Span>,
}

#[derive(Default)]
struct Strip {
    nodes: HashMap<NodeId, Node>,
    /// Each distinct set of selected work tabs, with the step it came in.
    selections: Vec<(String, Vec<String>)>,
    moves: Vec<Move>,
    /// Frames of strip descendants that a platform animates.
    animated: Vec<String>,
    /// Scrolls the app asks of the strip, with their step.
    scrolls: Vec<String>,
    /// Watch the tab list around the tab with this label instead of the work tabs.
    anchor: Option<String>,
}

impl Strip {
    fn tablist(&self) -> Option<NodeId> {
        let Some(anchor) = &self.anchor else {
            return self
                .nodes
                .iter()
                .find(|(_, n)| n.test_id.as_deref() == Some("Work tabs") && n.parent.is_some())
                .map(|(id, _)| *id);
        };
        let (mut k, _) = self.nodes.iter().find(|(_, n)| {
            n.role == Some(AccessibilityRole::Tab)
                && n.parent.is_some()
                && n.label.as_deref() == Some(anchor.as_str())
        })?;
        for _ in 0..8 {
            k = self.nodes.get(k)?.parent.as_ref()?;
            if self.nodes.get(k)?.role == Some(AccessibilityRole::Tablist) {
                return Some(*k);
            }
        }
        None
    }
    fn within(&self, mut id: NodeId, ancestor: NodeId) -> bool {
        for _ in 0..64 {
            if id == ancestor {
                return true;
            }
            match self.nodes.get(&id).and_then(|n| n.parent) {
                Some(parent) => id = parent,
                None => return false,
            }
        }
        false
    }
    /// The span of `id` in the tab list's coordinates.
    fn span_in(&self, id: NodeId, list: NodeId) -> Option<Span> {
        let node = self.nodes.get(&id)?;
        let (mut x, _, w, _) = node.frame?;
        let mut parent = node.parent?;
        while parent != list {
            let p = self.nodes.get(&parent)?;
            x += p.frame?.0;
            parent = p.parent?;
        }
        Some(Span { x, w })
    }
    /// The strip's own indicator: the tab list's child that takes no pointer.
    fn indicator(&self, list: NodeId) -> Option<NodeId> {
        self.nodes
            .iter()
            .find(|(_, n)| n.parent == Some(list) && n.passive)
            .map(|(id, _)| *id)
    }
    fn tabs(&self, list: NodeId) -> Vec<NodeId> {
        self.nodes
            .iter()
            .filter(|(id, n)| n.role == Some(AccessibilityRole::Tab) && self.within(**id, list))
            .map(|(id, _)| *id)
            .collect()
    }
    fn apply(&mut self, step: &str, batch: &MountBatch) {
        let mut animating = false;
        let mut frames = Vec::new();
        let mut commands = Vec::new();
        for item in &batch.items {
            match item {
                MountItem::Create { id, kind } => {
                    self.nodes.entry(*id).or_default().scroll = *kind == ViewKind::Scroll;
                }
                MountItem::Insert { parent, child, .. } => {
                    self.nodes.entry(*child).or_default().parent = Some(*parent);
                }
                MountItem::Remove { id } => self.nodes.entry(*id).or_default().parent = None,
                MountItem::Delete { id } => {
                    self.nodes.remove(id);
                }
                MountItem::ViewProps { id, props } => {
                    let node = self.nodes.entry(*id).or_default();
                    node.label = props.accessibility.label.as_deref().map(str::to_owned);
                    node.role = Some(props.accessibility.role);
                    node.selected = props.accessibility.state.selected;
                    node.test_id = props.test_id.as_deref().map(str::to_owned);
                    node.passive = props.pointer_events == PointerEvents::None;
                }
                MountItem::AccessibilityLabel { id, label } => {
                    self.nodes.entry(*id).or_default().label = label.as_deref().map(str::to_owned);
                }
                MountItem::ViewStyle { id, style } => {
                    self.nodes.entry(*id).or_default().hidden = style.hidden;
                }
                MountItem::LayoutAnimation(a) => animating = a.update.is_some(),
                MountItem::Frame { id, frame } => {
                    self.nodes.entry(*id).or_default().frame = Some((
                        frame.origin.x.0,
                        frame.origin.y.0,
                        frame.size.width.0,
                        frame.size.height.0,
                    ));
                    frames.push((*id, animating));
                }
                MountItem::Command {
                    id,
                    command: Command::ScrollTo { .. },
                } => commands.push(*id),
                _ => {}
            }
        }
        let Some(list) = self.tablist() else { return };
        let tabs = self.tabs(list);
        let mut selected: Vec<String> = tabs
            .iter()
            .filter(|id| self.nodes[id].selected)
            .filter_map(|id| self.nodes[id].label.clone())
            .collect();
        selected.sort();
        if self.selections.last().map(|(_, s)| s) != Some(&selected) {
            self.selections.push((step.to_owned(), selected));
        }
        let selected_span = tabs
            .iter()
            .find(|id| self.nodes[id].selected)
            .and_then(|id| self.span_in(*id, list));
        let indicator = self.indicator(list);
        for (id, animated) in frames {
            if Some(id) == indicator {
                if let Some(to) = self.span_in(id, list) {
                    self.moves.push(Move {
                        step: step.to_owned(),
                        to,
                        animated,
                        selected: selected_span,
                    });
                }
            } else if animated && self.within(id, list) {
                self.animated.push(step.to_owned());
            }
        }
        let scroller = self.scroller();
        for id in commands {
            if Some(id) == scroller {
                self.scrolls.push(step.to_owned());
            }
        }
    }
    /// The scroll view around the tab list.
    fn scroller(&self) -> Option<NodeId> {
        let mut k = self.nodes.get(&self.tablist()?)?.parent?;
        for _ in 0..8 {
            if self.nodes.get(&k)?.scroll {
                return Some(k);
            }
            k = self.nodes.get(&k)?.parent?;
        }
        None
    }
    fn moves_in(&self, step: &str) -> Vec<Move> {
        self.moves
            .iter()
            .filter(|m| m.step == step)
            .cloned()
            .collect()
    }
}

fn environment(reduce_motion: bool) -> Environment {
    Environment {
        os: Os::MacOs,
        reduce_motion,
        ..Default::default()
    }
}

fn start(width: f32, reduce_motion: bool) -> (Headless, Arc<Mutex<Strip>>) {
    watch(width, reduce_motion, None)
}

fn watch(width: f32, reduce_motion: bool, anchor: Option<&str>) -> (Headless, Arc<Mutex<Strip>>) {
    let strip = Arc::new(Mutex::new(Strip {
        anchor: anchor.map(str::to_owned),
        ..Strip::default()
    }));
    let observed = strip.clone();
    let app = crate::tsx::tests::start_observed(
        nsh_core::Size::new(px(width), px(720.)),
        environment(reduce_motion),
        false,
        move |app| app.observe(move |step, batch| observed.lock().unwrap().apply(step, batch)),
    );
    (app, strip)
}

fn selected(app: &mut Headless, label: &str) {
    app.wait_until(label, Duration::from_secs(5), |s| {
        s.selected(&format!("label:{label}")).unwrap_or(false)
    })
    .unwrap();
}

/// Lets a step's batches (and a 280 ms indicator spring) arrive.
fn settle(app: &mut Headless) {
    app.wait(Duration::from_millis(350)).unwrap();
}

fn near(a: Span, b: Span) -> bool {
    (a.x - b.x).abs() <= 0.5 && (a.w - b.w).abs() <= 0.5
}

/// Every move in `step` lands on the selected tab (x and width in one frame),
/// animated exactly when `animated`.
fn assert_moves(strip: &Strip, step: &str, animated: bool) {
    let moves = strip.moves_in(step);
    assert!(!moves.is_empty(), "the pill moved in {step}");
    for m in &moves {
        assert_eq!(m.animated, animated, "{step}: animated {animated}: {m:?}");
        let target = m.selected.expect("a tab is selected while the pill moves");
        assert!(
            near(m.to, target),
            "{step}: the pill spans the selected tab in the same frame: {m:?}"
        );
    }
}

/// One pill, on the tab labelled `label` and spanning it: the travelling
/// indicator, never a second pill drawn by the tab itself.
fn assert_pill_on(s: &Strip, label: &str) {
    let list = s.tablist().expect("the tab list");
    let indicator = s.indicator(list).expect("the travelling pill");
    assert!(!s.nodes[&indicator].hidden, "the pill shows");
    let others: Vec<_> = s
        .nodes
        .iter()
        .filter(|(id, n)| {
            n.passive && n.parent.is_some() && **id != indicator && s.within(**id, list)
        })
        .map(|(id, _)| *id)
        .collect();
    assert!(
        others.is_empty(),
        "the tab draws no pill of its own: {others:?}"
    );
    let tab = s
        .tabs(list)
        .into_iter()
        .find(|id| s.nodes[id].label.as_deref() == Some(label))
        .unwrap();
    assert!(
        near(
            s.span_in(indicator, list).unwrap(),
            s.span_in(tab, list).unwrap()
        ),
        "the pill rests on {label}"
    );
}

#[test]
fn middle_click_closes_the_pointed_tab_without_selecting_it_first() {
    use nsh_core::MouseButton;

    let (mut app, _) = start(1280., false);
    app.press("label:Pods").unwrap();
    selected(&mut app, "Work tab Pods");
    app.press("label:Deployments").unwrap();
    selected(&mut app, "Work tab Deployments");

    let pods = "label:Work tab Pods";
    app.right_click(pods).unwrap();
    app.press_button(pods, None, MouseButton::Forward).unwrap();
    assert!(app.screen().matches(pods).unwrap());
    selected(&mut app, "Work tab Deployments");

    app.press_button(pods, None, MouseButton::Middle).unwrap();
    app.wait_for_gone(pods, Duration::from_secs(2)).unwrap();
    selected(&mut app, "Work tab Deployments");

    app.press("label:Pods").unwrap();
    selected(&mut app, "Work tab Pods");
    app.press_button("label:Close pods", None, MouseButton::Middle)
        .unwrap();
    app.wait_for_gone(pods, Duration::from_secs(2)).unwrap();
    selected(&mut app, "Work tab Deployments");
}

#[test]
fn the_pill_travels_on_a_switch_and_lands_at_once_otherwise() {
    let (mut app, strip) = start(1280., false);
    app.press("label:Pods").unwrap();
    selected(&mut app, "Work tab Pods");
    settle(&mut app);
    {
        let s = strip.lock().unwrap();
        assert_pill_on(&s, "Work tab Pods");
        assert!(
            s.moves.iter().all(|m| !m.animated),
            "the first tab's pill is placed, not slid in: {:?}",
            s.moves
        );
    }
    for (press, tab) in [
        ("label:Deployments", "Work tab Deployments"),
        ("label:Work tab Pods", "Work tab Pods"),
    ] {
        app.press(press).unwrap();
        selected(&mut app, tab);
        settle(&mut app);
        let s = strip.lock().unwrap();
        assert_moves(&s, &format!("press({press})"), true);
        assert_pill_on(&s, tab);
    }
    // A page selects no tab: no pill shows under it.
    app.press("label:Settings").unwrap();
    app.wait_state("label:Settings Connections").unwrap();
    settle(&mut app);
    {
        let s = strip.lock().unwrap();
        let list = s.tablist().expect("the tab list");
        assert!(
            !s.nodes.iter().any(|(id, n)| n.passive
                && !n.hidden
                && n.frame.is_some_and(|(_, _, w, h)| w > 0. && h > 0.)
                && n.parent.is_some()
                && s.within(*id, list)),
            "no pill under a page"
        );
    }
    // Back from the page the pill lands under its tab; closing a tab and
    // resizing the window never animate a frame in the strip.
    let before = strip.lock().unwrap().moves.len();
    app.press("label:Work tab Deployments").unwrap();
    selected(&mut app, "Work tab Deployments");
    settle(&mut app);
    assert_pill_on(&strip.lock().unwrap(), "Work tab Deployments");
    app.press("label:Close pods").unwrap();
    app.wait_for_gone("label:Work tab Pods", Duration::from_secs(2))
        .unwrap();
    app.set_viewport(nsh_core::Size::new(px(1440.), px(900.)))
        .unwrap();
    settle(&mut app);
    let s = strip.lock().unwrap();
    assert_pill_on(&s, "Work tab Deployments");
    assert!(
        s.moves[before..].iter().all(|m| !m.animated),
        "nothing travels: {:?}",
        &s.moves[before..]
    );
    assert!(
        s.animated.is_empty(),
        "tabs never animate a frame: {:?}",
        s.animated
    );
    assert!(
        s.selections.iter().all(|(_, set)| set.len() <= 1),
        "never two selected tabs: {:?}",
        s.selections
    );
}

#[test]
fn reduce_motion_draws_the_pill_on_the_selected_tab_without_moving_anything() {
    let (mut app, strip) = start(1280., true);
    app.press("label:Pods").unwrap();
    selected(&mut app, "Work tab Pods");
    app.press("label:Deployments").unwrap();
    selected(&mut app, "Work tab Deployments");
    app.press("label:Work tab Pods").unwrap();
    selected(&mut app, "Work tab Pods");
    settle(&mut app);
    let s = strip.lock().unwrap();
    let list = s.tablist().expect("the tab list");
    assert!(s.indicator(list).is_none(), "no travelling indicator");
    assert!(s.moves.is_empty() && s.animated.is_empty());
    // The selected tab carries the pill itself, spanning the whole tab.
    let pills: Vec<_> = s
        .nodes
        .iter()
        .filter(|(id, n)| n.passive && n.parent.is_some() && s.within(**id, list))
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(pills.len(), 1, "one pill, on the selected tab");
    let pods = s
        .tabs(list)
        .into_iter()
        .find(|id| s.nodes[id].label.as_deref() == Some("Work tab Pods"))
        .unwrap();
    assert_eq!(
        s.nodes[&pills[0]].parent, s.nodes[&pods].parent,
        "the pill sits in the selected tab"
    );
    assert!(near(
        s.span_in(pills[0], list).unwrap(),
        s.span_in(pods, list).unwrap()
    ));
}

#[test]
fn switching_tabs_of_every_kind_never_shows_a_third_tab_or_two_selected() {
    let fixture = Fixture::new();
    let (mut app, strip) = start(1440., false);
    connect(&mut app, &fixture);
    app.press("label:Pods").unwrap();
    selected(&mut app, "Work tab Pods");
    app.press("label:Deployments").unwrap();
    selected(&mut app, "Work tab Deployments");
    app.press("label:Networking").unwrap();
    app.wait_state("label:Services").unwrap();
    app.press("label:Services").unwrap();
    selected(&mut app, "Work tab Services");
    app.wait_state("text:web-service").unwrap();
    app.press("text:web-service").unwrap();
    app.wait_state("label:Open resource in tab").unwrap();
    app.press("label:Open resource in tab").unwrap();
    let page = "Work tab Service · web-service";
    selected(&mut app, page);
    settle(&mut app);
    let steps: [(&str, &str, &str); 7] = [
        ("Work tab Pods", page, "label:Work tab Pods"),
        (
            "Work tab Services",
            "Work tab Pods",
            "label:Work tab Services",
        ),
        (
            "Work tab Deployments",
            "Work tab Services",
            "label:Work tab Deployments",
        ),
        (
            page,
            "Work tab Deployments",
            "label:Work tab Service · web-service",
        ),
        ("Work tab Services", page, "label:Work tab Services"),
        (
            page,
            "Work tab Services",
            "label:Work tab Service · web-service",
        ),
        ("Work tab Deployments", page, "label:Work tab Deployments"),
    ];
    for (to, from, press) in steps {
        let mark = strip.lock().unwrap().selections.len();
        app.press(press).unwrap();
        selected(&mut app, to);
        settle(&mut app);
        let s = strip.lock().unwrap();
        for (step, set) in &s.selections[mark..] {
            assert!(
                set.len() <= 1 && set.iter().all(|t| t == to || t == from),
                "{from} → {to}: a frame showed {set:?} ({step})"
            );
        }
    }
}

#[test]
fn drafts_are_tabs_for_the_keyboard_and_show_without_other_tabs() {
    let fixture = Fixture::new();
    let (mut app, _strip) = start(1440., false);
    connect(&mut app, &fixture);
    app.wait_state("label:Overview").unwrap();
    // A new resource from Overview, with no tab open, still names itself.
    app.press_key("mod+n").unwrap();
    selected(&mut app, "Resume resource draft");
    // Helm covers the draft: no tab claims to be on screen under it.
    app.press("label:Helm releases").unwrap();
    app.wait_until("draft deselected", Duration::from_secs(5), |s| {
        s.selected("label:Resume resource draft") == Ok(false)
    })
    .unwrap();
    app.press("label:Resume resource draft").unwrap();
    selected(&mut app, "Resume resource draft");
    app.press("label:Pods").unwrap();
    selected(&mut app, "Work tab Pods");
    // Tabs keep the order they opened in: the draft first, then Pods. ⌘9 is
    // the last tab, ⌘1 the first.
    app.press_key("mod+1").unwrap();
    selected(&mut app, "Resume resource draft");
    app.press_key("mod+9").unwrap();
    selected(&mut app, "Work tab Pods");
    // Next from the last wraps to the first: the draft again.
    app.press_key("mod+shift+]").unwrap();
    selected(&mut app, "Resume resource draft");
    app.press_key("mod+shift+[").unwrap();
    selected(&mut app, "Work tab Pods");
}

#[test]
fn a_shown_resource_draft_gives_way_to_the_list_and_page_tabs() {
    let fixture = Fixture::new();
    let (mut app, strip) = start(1440., false);
    connect(&mut app, &fixture);
    app.press("label:Networking").unwrap();
    app.wait_state("label:Services").unwrap();
    app.press("label:Services").unwrap();
    app.wait_state("text:web-service").unwrap();
    app.press("text:web-service").unwrap();
    app.wait_state("label:Open resource in tab").unwrap();
    app.press("label:Open resource in tab").unwrap();
    let page = "Work tab Service · web-service";
    selected(&mut app, page);
    app.press_key("mod+n").unwrap();
    selected(&mut app, "Resume resource draft");
    // The page's tab shows the page; the draft stays as its own tab.
    app.press(&format!("label:{page}")).unwrap();
    selected(&mut app, page);
    app.wait_state("label:Refresh resource").unwrap();
    app.press("label:Resume resource draft").unwrap();
    selected(&mut app, "Resume resource draft");
    app.press("label:Work tab Services").unwrap();
    selected(&mut app, "Work tab Services");
    app.wait_state("text:web-service").unwrap();
    app.press("label:Resume resource draft").unwrap();
    selected(&mut app, "Resume resource draft");
    let s = strip.lock().unwrap();
    assert!(
        s.selections.iter().all(|(_, set)| set.len() <= 1),
        "never two selected tabs: {:?}",
        s.selections
    );
}

#[test]
fn the_strip_reveals_the_selected_tab_but_never_fights_the_users_scroll() {
    let (mut app, strip) = start(560., false);
    app.press("label:Pods").unwrap();
    selected(&mut app, "Work tab Pods");
    app.wait_state("text:checkout-api-000000-a7f9c").unwrap();
    app.press("label:Deployments").unwrap();
    selected(&mut app, "Work tab Deployments");
    app.press("label:Work tab Pods").unwrap();
    selected(&mut app, "Work tab Pods");
    app.press_key("escape").unwrap();
    app.press_key("down").unwrap();
    app.wait_state("label:Pod details").unwrap();
    app.press("label:Open resource in tab").unwrap();
    selected(&mut app, "Work tab Pod · checkout-api-000000-a7f9c");
    // The tabs no longer fit: the strip scrolls inside its capsule, beside the
    // overflow menu, instead of growing past the window.
    app.wait_state("label:All open tabs").unwrap();
    settle(&mut app);
    {
        let s = strip.lock().unwrap();
        let scroller = s.scroller().expect("the strip's scroll view");
        let capsule = s.nodes[&scroller].parent.unwrap();
        let (x, _, w, _) = s.nodes[&scroller].frame.unwrap();
        let (_, _, capsule_w, _) = s.nodes[&capsule].frame.unwrap();
        let (_, _, tabs_w, _) = s.nodes[&s.tablist().unwrap()].frame.unwrap();
        assert!(
            x + w + 30. <= capsule_w + 0.5 && tabs_w > w,
            "the strip scrolls inside its capsule: strip {x}+{w}, capsule {capsule_w}, tabs {tabs_w}"
        );
    }
    // The new tab is past the strip's edge: it was scrolled into view.
    assert!(
        !strip.lock().unwrap().scrolls.is_empty(),
        "the selected tab scrolls into view"
    );
    let mark = strip.lock().unwrap().scrolls.len();
    app.scroll("id:Work tabs", px(-400.)).unwrap();
    settle(&mut app);
    app.wait(Duration::from_millis(500)).unwrap();
    let s = strip.lock().unwrap();
    assert!(
        s.scrolls.len() == mark,
        "the user's scroll stays: {:?}",
        &s.scrolls[mark..]
    );
}

#[test]
fn the_section_underline_lands_at_once_and_travels_only_on_a_switch() {
    let (mut app, strip) = watch(1280., false, Some("Resource overview"));
    app.press("label:Pods").unwrap();
    app.wait_state("text:checkout-api-000000-a7f9c").unwrap();
    app.press_key("escape").unwrap();
    app.press_key("down").unwrap();
    app.wait_state("label:Pod details").unwrap();
    app.press("label:Open resource in tab").unwrap();
    selected(&mut app, "Resource overview");
    settle(&mut app);
    {
        let s = strip.lock().unwrap();
        assert!(!s.moves.is_empty(), "the underline shows");
        assert!(
            s.moves
                .iter()
                .all(|m| !m.animated && m.selected.is_some_and(|t| near(m.to, t))),
            "a new page's underline is placed under its tab, not slid in: {:?}",
            s.moves
        );
    }
    app.press("label:Resource yaml").unwrap();
    selected(&mut app, "Resource yaml");
    settle(&mut app);
    assert_moves(&strip.lock().unwrap(), "press(label:Resource yaml)", true);
    // Away and back: the page's layer was hidden, so the underline lands at once.
    app.press("label:Work tab Pods").unwrap();
    selected(&mut app, "Work tab Pods");
    settle(&mut app);
    let before = strip.lock().unwrap().moves.len();
    app.press("label:Work tab Pod · checkout-api-000000-a7f9c")
        .unwrap();
    selected(&mut app, "Resource yaml");
    settle(&mut app);
    let s = strip.lock().unwrap();
    assert!(
        s.moves[before..]
            .iter()
            .all(|m| !m.animated && m.selected.is_some_and(|t| near(m.to, t))),
        "back on the page the underline is already under its tab: {:?}",
        &s.moves[before..]
    );
}

/// Every generic kind keeps a tab of its own, tabs stay in the order they
/// opened, and closing the selected tab selects its right-hand neighbour (the
/// left one when it was last).
#[test]
fn every_kind_has_its_own_tab_in_open_order_and_closing_selects_a_neighbour() {
    let fixture = Fixture::new();
    let (mut app, strip) = start(1440., false);
    connect(&mut app, &fixture);
    app.press("label:Networking").unwrap();
    app.wait_state("label:Services").unwrap();
    app.press("label:Services").unwrap();
    selected(&mut app, "Work tab Services");
    app.press("label:Pods").unwrap();
    selected(&mut app, "Work tab Pods");
    app.press("label:Configuration").unwrap();
    app.wait_state("label:Secrets").unwrap();
    app.press("label:Secrets").unwrap();
    selected(&mut app, "Work tab Secrets");
    settle(&mut app);
    let order = |strip: &Arc<Mutex<Strip>>| {
        let s = strip.lock().unwrap();
        let list = s.tablist().unwrap();
        let mut tabs: Vec<(f32, String)> = s
            .tabs(list)
            .into_iter()
            .filter_map(|id| Some((s.span_in(id, list)?.x, s.nodes[&id].label.clone()?)))
            .collect();
        tabs.sort_by(|a, b| a.0.total_cmp(&b.0));
        tabs.into_iter().map(|(_, l)| l).collect::<Vec<_>>()
    };
    assert_eq!(
        order(&strip),
        ["Work tab Services", "Work tab Pods", "Work tab Secrets"],
        "each kind its own tab, in the order opened"
    );
    // Back to Services restores it; closing it selects Pods, its right neighbour.
    app.press("label:Work tab Services").unwrap();
    selected(&mut app, "Work tab Services");
    app.wait_state("text:web-service").unwrap();
    app.press("label:Close Services").unwrap();
    app.wait_for_gone("label:Work tab Services", Duration::from_secs(5))
        .unwrap();
    selected(&mut app, "Work tab Pods");
    // Closing the last tab selects the one before it.
    app.press("label:Work tab Secrets").unwrap();
    selected(&mut app, "Work tab Secrets");
    app.press("label:Close Secrets").unwrap();
    app.wait_for_gone("label:Work tab Secrets", Duration::from_secs(5))
        .unwrap();
    selected(&mut app, "Work tab Pods");
}
