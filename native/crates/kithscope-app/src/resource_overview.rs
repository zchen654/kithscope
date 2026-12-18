//! Compact live inspection uses worker-prepared API facts, not a status JSON dump.
use crate::overview_metrics::PodName;
use crate::presentation::{TextStyle, Typeset};
use crate::{appearance as theme, presentation::*, workspace::State};
use kithscope_core::PodRow;
use nsh_base::button;
use nsh_core::prelude::*;

fn inspector_fact(label: impl Into<SharedString>, value: String) -> impl IntoElement {
    inspector_fact_with(label, value, Vec::new())
}

/// Identifiers read as identifiers: monospaced and selectable.
fn is_identifier(label: &str) -> bool {
    matches!(label, "UID" | "Image" | "Resource version")
}

/// A condition is failing when its status is the unhealthy one for its type.
pub(crate) fn condition_failing(name: &str, status: &str) -> Option<Tone> {
    match kithscope_core::condition::attention(name, status) {
        kithscope_core::condition::ConditionAttention::Failure => Some(Tone::Danger),
        kithscope_core::condition::ConditionAttention::Warning => Some(Tone::Warning),
        _ => None,
    }
}

/// A container's state in words and one tone: its waiting or terminated
/// reason when it is not ready, so the card agrees with the list's status.
pub(crate) fn container_status(
    ready: Option<bool>,
    state: &str,
    init_or_ephemeral: bool,
) -> (String, Tone) {
    match ready {
        None => (
            (if state.starts_with("Pod template") {
                "Template"
            } else {
                "Not reported"
            })
            .into(),
            Tone::Muted,
        ),
        Some(true) => ("Ready".into(), Tone::Success),
        Some(false) => {
            let mut parts = state.split(" · ");
            let phase = parts.next().unwrap_or_default();
            let reason = parts.next().unwrap_or_default();
            if phase == "Terminated"
                && (reason == "Completed"
                    || reason == "exit 0"
                    || (init_or_ephemeral && state.contains("exit 0")))
            {
                ("Completed".into(), Tone::Success)
            } else if (phase == "Waiting" || phase == "Terminated")
                && !reason.is_empty()
                && !reason.starts_with("exit ")
            {
                (reason.to_owned(), classify_status(reason))
            } else {
                ("Not ready".into(), Tone::Warning)
            }
        }
    }
}

/// One fact row: label lane, then value with any supporting lines beneath it.
/// Supporting lines stay inside the row, above its divider.
fn inspector_fact_with(
    label: impl Into<SharedString>,
    value: String,
    details: Vec<(String, bool)>,
) -> impl IntoElement {
    let label: SharedString = label.into();
    view()
        .flex_row()
        .items_start()
        .gap(px(12.))
        .py(px(6.))
        .border_b_1()
        .border_color(theme::line)
        .child(caption(label.clone()).w(px(128.)).flex_shrink_0())
        .child(
            view()
                .min_w(px(0.))
                .flex_1()
                .gap(px(3.))
                .child(
                    text(value)
                        .typeset(if is_identifier(&label) {
                            TextStyle::Code
                        } else {
                            TextStyle::Caption
                        })
                        .selectable(true),
                )
                .child(details.into_iter().map(|(line, muted)| {
                    text(line)
                        .typeset(TextStyle::Caption)
                        .text_color(if muted { theme::muted() } else { theme::text() })
                        .selectable(true)
                })),
        )
}

/// Whether a section holds literal values that a page can show in one step.
pub(crate) fn has_protected(group: &crate::detail_model::DetailSection) -> bool {
    use crate::detail_model::{PROTECTED, REVEALED};
    group
        .fields
        .iter()
        .any(|f| f.tone == PROTECTED || f.tone == REVEALED)
}

/// Show or hide this page's literal environment values; they never leave Rust
/// until shown, and hiding them restores the protected projection.
fn values_toggle(shown: Signal<bool>) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .mb(px(6.))
        .child(
            caption(move || {
                if shown.get() {
                    "Literal values are shown for this selection."
                } else {
                    "Literal values are hidden."
                }
            })
            .min_w(px(0.))
            .flex_1(),
        )
        .child(
            button()
                .app_class(outlined_control_class)
                .h(px(26.))
                .px(px(8.))
                .flex_shrink_0()
                .accessibility_label(move || {
                    Some(SharedString::from(if shown.get() {
                        "Hide environment values"
                    } else {
                        "Show environment values"
                    }))
                })
                .on_press(move || shown.update(|s| *s = !*s))
                .child(
                    text(move || {
                        if shown.get() {
                            "Hide values"
                        } else {
                            "Show values"
                        }
                    })
                    .typeset(TextStyle::Caption),
                ),
        )
}

/// Opens the resources an Overview's fields name, as a generic detail page's
/// links do (UI_DESIGN.md › Named resources and selectors): on the inspected
/// resource's connection, by name and UID when known, into its own tab.
#[derive(Clone)]
struct Opener {
    c: State,
    workflow: crate::resource_workflow::Controller,
    /// The inspected original; a press or result for another one is dropped.
    uid: String,
    links: std::rc::Rc<Vec<crate::detail_model::DetailLink>>,
    /// The last failure to open each link, kept beside it.
    errors: Signal<Vec<(crate::detail_model::DetailLink, String)>>,
}
impl Opener {
    fn current(c: State, uid: &str) -> bool {
        c.kube_view
            .with_untracked(|v| v.detail_uid.as_deref() == Some(uid))
    }
    fn target(&self, link: u32) -> Option<crate::detail_model::DetailLink> {
        (link as usize)
            .checked_sub(1)
            .and_then(|i| self.links.get(i))
            .cloned()
    }
    fn open(&self, link: u32) {
        let Some(target) = self.target(link) else {
            return;
        };
        let (c, errors, uid) = (self.c, self.errors, self.uid.clone());
        if !Self::current(c, &uid) {
            return;
        }
        let Some(connection) = c.kube_service.with(|s| s.accepted_connection()) else {
            return;
        };
        errors.update(|e| e.retain(|(l, _)| *l != target));
        let key = target.clone();
        self.workflow
            .open_reference(connection, target, move |result| {
                if let Err(message) = result
                    && Self::current(c, &uid)
                {
                    errors.update(|e| {
                        e.retain(|(l, _)| *l != key);
                        e.push((key, message));
                    });
                }
            });
    }
    /// A value naming another resource: an outlined control with an arrow,
    /// and the last failure to open it beneath, in the warning tone.
    fn control(&self, link: u32, label: String, accessibility: String) -> impl IntoElement + use<> {
        let opener = self.clone();
        let errors = self.errors;
        let target = self.target(link);
        view()
            .gap(px(4.))
            .items_start()
            .min_w(px(0.))
            // In a row the control shrinks to the lane, so a long name truncates.
            .child(view().flex_row().w_full().min_w(px(0.)).child(link_control(
                label,
                accessibility,
                move || opener.open(link),
            )))
            .child(dynamic(move || {
                let error = errors.with(|e| {
                    e.iter()
                        .find(|(l, _)| Some(l) == target.as_ref())
                        .map(|(_, message)| message.clone())
                })?;
                Some(
                    text(error)
                        .typeset(TextStyle::Caption)
                        .text_color(theme::warning)
                        .selectable(true),
                )
            }))
    }
}

/// An outlined control with an arrow that opens a named resource; TSX
/// `Control outlined compact icon="arrow-right"` draws the same.
fn link_control(
    label: String,
    accessibility: String,
    press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .app_class(outlined_control_class)
        .h(px(30.))
        .px(px(8.))
        .min_w(px(0.))
        .flex_shrink(1.)
        .accessibility_label(accessibility)
        .on_press(press)
        .child(
            control_content(8.)
                .w_full()
                .min_w(px(0.))
                .child(icon("arrow-right").w(px(14.)).h(px(14.)))
                .child(
                    text(label)
                        .typeset(TextStyle::Caption)
                        .min_w(px(0.))
                        .flex_shrink(1.)
                        .truncate(),
                ),
        )
}

/// A selector or label set, one `key=value` (or whole expression) per line,
/// as chips (TSX `Labels`).
fn label_chips(value: &str) -> impl IntoElement + use<> {
    view()
        .flex_row()
        .flex_wrap()
        .gap(px(4.))
        .min_w(px(0.))
        .child(
            value
                .split('\n')
                .filter(|label| !label.is_empty())
                .map(|label| {
                    view().app_class(LABEL_CHIP).child(
                        text(label.to_owned())
                            .typeset(TextStyle::Caption)
                            .text_color(theme::text)
                            .selectable(true)
                            .truncate(),
                    )
                })
                .collect::<Vec<_>>(),
        )
}

/// One field's value: a link, chips, or text in its tone ("—" muted).
fn field_value(
    field: &crate::detail_model::DetailField,
    opener: Option<&Opener>,
    owners: &[u32],
) -> AnyElement {
    use crate::detail_model::{LABELS, PROTECTED, REVEALED};
    if let Some(opener) = opener {
        // The controller chain: each owner opens, nearest first.
        if field.tone == crate::detail_model::CHAIN && !owners.is_empty() {
            let mut row = view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .min_w(px(0.));
            for (i, link) in owners.iter().enumerate() {
                let Some(target) = opener.target(*link) else {
                    continue;
                };
                if i > 0 {
                    row = row.child(caption("→"));
                }
                let label = format!("{} {}", target.kind, target.name);
                row = row.child(opener.control(
                    *link,
                    label.clone(),
                    format!("Open {} {label}", field.name),
                ));
            }
            return row.into_element();
        }
        if field.link > 0 {
            return opener
                .control(
                    field.link,
                    field.value.clone(),
                    format!("Open {} {}", field.name, field.value),
                )
                .into_element();
        }
    }
    if field.tone == LABELS && field.value != MISSING {
        return label_chips(&field.value).into_element();
    }
    text(field.value.clone())
        .typeset(if field.tone == REVEALED {
            TextStyle::Code
        } else {
            TextStyle::Body
        })
        .text_color(if field.tone == PROTECTED || field.value == MISSING {
            theme::muted()
        } else if field.tone == "danger" {
            theme::danger()
        } else if field.tone == "warning" {
            theme::warning()
        } else {
            theme::text()
        })
        .selectable(true)
        .into_element()
}
/// What a projection shows for an absent value.
const MISSING: &str = "—";

fn detail_group(
    group: &crate::detail_model::DetailSection,
    values: Option<Signal<bool>>,
    opener: Option<&Opener>,
    owners: &[u32],
) -> impl IntoElement + use<> {
    let mut rows = view().w_full().min_w(px(0.));
    if !group.note.is_empty() {
        rows = rows.child(caption(group.note.clone()));
    }
    if let Some(shown) = values.filter(|_| has_protected(group)) {
        rows = rows.child(values_toggle(shown));
    }
    let mut previous: Vec<String> = vec![];
    for field in &group.fields {
        let common = previous
            .iter()
            .zip(&field.group)
            .take_while(|(a, b)| a == b)
            .count();
        for title in field.group.iter().skip(common) {
            rows = rows.child(
                text(title.clone())
                    .typeset(TextStyle::BodyStrong)
                    .mt(px(12.))
                    .mb(px(4.))
                    .selectable(true),
            );
        }
        previous = field.group.clone();
        rows = rows.child(
            view()
                .flex_row()
                .items_start()
                .gap(px(12.))
                .py(px(6.))
                .border_b_1()
                .border_color(theme::line)
                // The label's line matches the value's, so a wrapped label's first
                // line sits level with its value.
                .child(
                    caption(field.name.clone())
                        .line_height(px(18.))
                        .w(px(128.))
                        .flex_shrink_0(),
                )
                .child(
                    view()
                        .min_w(px(0.))
                        .flex_1()
                        .child(field_value(field, opener, owners)),
                ),
        );
    }
    section(group.title.clone(), rows)
}

fn section(title: impl Into<SharedString>, body: impl IntoElement) -> impl IntoElement {
    let title: SharedString = title.into();
    view()
        .w_full()
        .min_w(px(0.))
        .mb(px(crate::presentation::space::SECTION))
        .child(
            view()
                .min_h(px(24.))
                .justify_center()
                .mb(px(crate::presentation::space::HEADING))
                .child(
                    text(title)
                        .typeset(TextStyle::Section)
                        .text_color(theme::text),
                ),
        )
        .child(body)
}

fn log_action(c: State, pod: PodRow, name: String, previous: bool) -> impl IntoElement {
    let label = format!(
        "{} for container {name}",
        if previous {
            "Previous logs"
        } else {
            "Current logs"
        }
    );
    button()
        .app_class(control_class)
        .h(px(26.))
        .px(px(6.))
        .accessibility_label(label)
        .text_color(theme::text)
        .on_press(move || c.open_container_logs(pod.clone(), name.clone(), previous))
        .child(
            control_content(6.)
                .child(icon(if previous { "history" } else { "logs" }))
                .child(
                    text(if previous { "Previous logs" } else { "Logs" })
                        .typeset(TextStyle::Caption),
                ),
        )
}

#[derive(Clone, Debug, PartialEq, Props)]
pub struct ContainerImageProps {
    /// The captured full image reference, copied verbatim.
    pub image: Prop<String>,
}
/// Long immutable image identities remain reachable without consuming the fact lane.
#[component]
pub fn ContainerImage(props: ContainerImageProps) -> impl IntoElement {
    let full = move || props.image.get();
    let image = move || full().split('@').next().unwrap_or_default().to_owned();
    let digest = move || full().split_once('@').map(|(_, d)| d.to_owned());
    view()
        .min_w(px(0.))
        .py(px(6.))
        .gap(px(3.))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .child(caption("Image").flex_1())
                .child(
                    button()
                        .app_class(control_class)
                        .w(px(24.))
                        .h(px(24.))
                        .accessibility_label("Copy container image")
                        .on_press(move || {
                            drop(nsh_core::element::set_clipboard_text(full()));
                        })
                        .child(icon("copy").w(px(12.)).h(px(12.))),
                ),
        )
        .child(
            // The full reference wraps (up to three lines); no hover overlay.
            text(image)
                .typeset(TextStyle::Code)
                .app_class("line-clamp-3")
                .selectable(true),
        )
        .child(dynamic(move || {
            digest().map(|d| {
                text(d)
                    .typeset(TextStyle::Code)
                    .text_color(theme::muted)
                    .app_class("line-clamp-2")
                    .selectable(true)
            })
        }))
}
/// One container's reported (cores, bytes), for the Pod it names by UID.
fn container_usage(
    usage: &crate::overview_metrics::UsageMap,
    (namespace, name, uid, created, container): &(String, String, String, Option<i128>, String),
) -> Option<(Option<f64>, Option<f64>)> {
    usage
        .get(&PodName(namespace, name))
        .filter(|s| s.identity.matches(Some(uid), *created))?
        .containers
        .iter()
        .find(|(n, _, _)| n == container)
        .map(|(_, cpu, memory)| (*cpu, *memory))
}

/// Allocation rows with usage beside them. Memory at or over its limit is
/// danger, within 10% of it warning; CPU at its limit is throttled (warning).
pub(crate) fn with_usage(
    base: &[crate::resource_pages::AllocationView],
    used: Option<(Option<f64>, Option<f64>)>,
) -> Vec<crate::resource_pages::AllocationView> {
    let mut rows = base.to_vec();
    let Some((cpu, memory)) = used else {
        return rows;
    };
    for (name, value) in [("cpu", cpu), ("memory", memory)] {
        let Some(value) = value else { continue };
        let index = rows.iter().position(|r| r.name == name).unwrap_or_else(|| {
            rows.push(crate::resource_pages::AllocationView {
                name: name.into(),
                request: "—".into(),
                limit: "—".into(),
                ..Default::default()
            });
            rows.len() - 1
        });
        let row = &mut rows[index];
        let limit = kithscope_kube::metrics::quantity(&row.limit).filter(|l| *l > 0.);
        if name == "cpu" {
            row.usage = crate::workspace::cpu_text((value * 1000.).round() as u32);
            row.tone = match limit {
                Some(limit) if value >= limit => "warning".into(),
                _ => String::new(),
            };
        } else {
            row.usage = crate::workspace::memory_text((value / 1_048_576.).round() as u32);
            row.tone = match limit.map(|limit| value / limit) {
                Some(share) if share >= 1. => "danger".into(),
                Some(share) if share >= 0.9 => "warning".into(),
                _ => String::new(),
            };
        }
    }
    rows
}

#[derive(Clone, Debug, PartialEq, Props)]
pub struct ContainerAllocationsProps {
    /// Bounded requested and limited quantities, kept distinct when absent.
    pub allocations: Prop<Vec<crate::resource_pages::AllocationView>>,
}
/// Shared aligned resource allocations for inspectors and resource pages.
#[component]
pub fn ContainerAllocations(props: ContainerAllocationsProps) -> impl IntoElement {
    dynamic(move || {
        let allocations = props.allocations.get();
        if allocations.is_empty() {
            return caption("Requests and limits not set").into_element();
        }
        // Usage joins the table only when metrics-server reported some.
        let usage = allocations.iter().any(|a| !a.usage.is_empty());
        let row = |cells: Vec<(String, &'static str)>, heading: bool| {
            view()
                .flex_row()
                .gap(px(8.))
                .py(px(4.))
                .border_b_1()
                .border_color(theme::line)
                .children(cells.into_iter().enumerate().map(|(i, (s, tone))| {
                    text(s)
                        .typeset(if heading {
                            TextStyle::Caption
                        } else {
                            TextStyle::Body
                        })
                        .text_color(match (heading, tone) {
                            (true, _) => theme::muted(),
                            (false, "danger") => theme::danger(),
                            (false, "warning") => theme::warning(),
                            _ => theme::text(),
                        })
                        .min_w(px(0.))
                        .flex_1()
                        .map(|t| if i == 0 { t } else { t.tabular_nums() })
                        .selectable(!heading)
                }))
        };
        let heading = if usage {
            vec!["Resource", "Usage", "Request", "Limit"]
        } else {
            vec!["Resource", "Request", "Limit"]
        };
        view()
            .min_w(px(0.))
            .child(row(
                heading.into_iter().map(|h| (h.to_owned(), "")).collect(),
                true,
            ))
            .children(allocations.into_iter().map(move |a| {
                let name = match a.name.as_str() {
                    "cpu" => "CPU".into(),
                    "memory" => "Memory".into(),
                    "ephemeral-storage" => "Ephemeral storage".into(),
                    _ => a.name.clone(),
                };
                let mut cells = vec![(name, "")];
                if usage {
                    cells.push((
                        if a.usage.is_empty() {
                            "—".into()
                        } else {
                            a.usage.clone()
                        },
                        a.tone.as_str(),
                    ));
                }
                cells.push((a.request.clone(), ""));
                cells.push((a.limit.clone(), ""));
                // Tones borrow from `a`; own them before it goes.
                let cells: Vec<(String, &'static str)> = cells
                    .into_iter()
                    .map(|(s, t)| {
                        (
                            s,
                            match t {
                                "danger" => "danger",
                                "warning" => "warning",
                                _ => "",
                            },
                        )
                    })
                    .collect();
                row(cells, false)
            }))
            .into_element()
    })
}

#[derive(Clone, Debug, PartialEq, Props)]
pub struct ContainerProbesProps {
    /// Tab-separated rows (probe, check, target, delay, every, timeout), one per line.
    pub probes: Prop<String>,
}
/// Probes as one compact table shared by inspectors and resource pages: the
/// check kind as a small tag, its target beside it, then the three timings.
#[component]
pub fn ContainerProbes(props: ContainerProbesProps) -> impl IntoElement {
    dynamic(move || {
        let encoded = props.probes.get();
        if encoded.trim().is_empty() {
            return view()
                .flex_row()
                .gap(px(12.))
                .py(px(4.))
                .child(caption("Probes").w(px(128.)).flex_shrink_0())
                .child(caption("Not configured"))
                .into_element();
        }
        let cell = |s: String, heading: bool, width: Option<f32>| {
            let t = text(s)
                .typeset(if heading {
                    TextStyle::Caption
                } else {
                    TextStyle::Body
                })
                .text_color(if heading {
                    theme::muted()
                } else {
                    theme::text()
                })
                .tabular_nums()
                .selectable(!heading);
            match width {
                Some(w) => t.w(px(w)).flex_shrink_0(),
                None => t.flex_1().min_w(px(0.)),
            }
        };
        let header = view()
            .flex_row()
            .gap(px(8.))
            .py(px(4.))
            .border_b_1()
            .border_color(theme::line)
            .child(cell("Probe".into(), true, Some(76.)))
            .child(cell("Check".into(), true, None))
            .child(cell("Delay".into(), true, Some(44.)))
            .child(cell("Every".into(), true, Some(44.)))
            .child(cell("Timeout".into(), true, Some(52.)));
        view()
            .min_w(px(0.))
            .label("Probes")
            .child(header)
            .children(encoded.lines().take(8).map(|line| {
                let mut parts = line.split('\t').map(str::to_owned);
                let mut next = || parts.next().unwrap_or_default();
                let (name, check, target, delay, every, timeout) =
                    (next(), next(), next(), next(), next(), next());
                view()
                    .flex_row()
                    .items_start()
                    .gap(px(8.))
                    .py(px(5.))
                    .border_b_1()
                    .border_color(theme::line)
                    .child(cell(name, false, Some(76.)))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.))
                            .flex_row()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                text(check)
                                    .typeset(TextStyle::Meta)
                                    .px(px(5.))
                                    .rounded(px(4.))
                                    .bg(theme::surface)
                                    .text_color(theme::muted)
                                    .flex_shrink_0(),
                            )
                            .child((!target.is_empty()).then(|| {
                                // Views default to no shrink: without it a long
                                // target runs over Delay instead of truncating.
                                text(target.clone())
                                    .typeset(TextStyle::Code)
                                    .min_w(px(0.))
                                    .flex_shrink(1.)
                                    .truncate()
                                    .selectable(true)
                                    .tooltip(
                                        nsh_base::tooltip()
                                            .app_class("bg-popover text-foreground border border-line rounded px-2 py-1 shadow-lg")
                                            .child(text(target).typeset(TextStyle::Code)),
                                    )
                            })),
                    )
                    .child(cell(delay, false, Some(44.)))
                    .child(cell(every, false, Some(44.)))
                    .child(cell(timeout, false, Some(52.)))
            }))
            .into_element()
    })
}

/// The inspected Pod's or Deployment's usage history, read while its
/// Overview shows; and its current metrics-server sample (cores, bytes).
fn history(
    c: State,
    pod: &PodRow,
) -> (
    crate::usage_history::Reader,
    impl Fn() -> (Option<f64>, Option<f64>) + Copy + 'static,
) {
    let reader = crate::usage_history::Reader::new();
    let uid = pod.uid.clone();
    let target = computed(move || {
        c.kube_view
            .with(|v| v.targets.iter().find(|t| t.uid == uid).cloned())
    });
    reader.follow(c, move || {
        let target = target.get()?;
        let connection = c.kube_service.with(|s| s.accepted_connection())?;
        let deployment = target.kind == kithscope_kube::Kind::Deployments;
        Some(crate::usage_history::Request {
            connection,
            target: kithscope_kube::history::HistoryTarget {
                api: if deployment {
                    "/apis/apps/v1"
                } else {
                    "/api/v1"
                }
                .into(),
                plural: if deployment { "deployments" } else { "pods" }.into(),
                namespace: Some(target.namespace),
                name: target.name,
                uid: target.uid,
            },
        })
    });
    let key = stored((
        pod.namespace.clone(),
        pod.name.clone(),
        pod.uid.clone(),
        pod.created_at_ns,
    ));
    let now = move || {
        key.with(|(namespace, name, uid, created)| {
            let deployment = target.with(|t| {
                t.as_ref()
                    .is_some_and(|t| t.kind == kithscope_kube::Kind::Deployments)
            });
            c.kube_view.with(|v| {
                if let Some(usage) = v
                    .pod_usage
                    .get(&PodName(namespace, name))
                    .filter(|u| !deployment && u.identity.matches(Some(uid), *created))
                {
                    return (usage.cpu_cores, usage.memory_bytes);
                }
                v.rows
                    .iter()
                    .find(|row| row.uid == *uid && (row.cpu_reported || row.memory_reported))
                    .map_or((None, None), |row| {
                        (
                            row.cpu_reported.then_some(f64::from(row.cpu_milli) / 1000.),
                            row.memory_reported
                                .then_some(f64::from(row.memory_mib) * 1_048_576.),
                        )
                    })
            })
        })
    };
    (reader, now)
}

pub(crate) fn render(c: State, pod: PodRow) -> impl IntoElement {
    let uid = pod.uid.clone();
    // Per selection: a newly inspected resource starts with values hidden.
    let values_shown = signal(false);
    let workflow = use_context::<crate::resource_workflow::Controller>();
    let link_errors = signal(Vec::new());
    let (usage_history, usage_now) = history(c, &pod);
    let has_history = computed(move || usage_history.shown.with(Option::is_some));
    let overview = computed(move || {
        c.kube_view.with(|view| {
            (view.detail_uid.as_deref() == Some(uid.as_str()))
                .then(|| view.detail_overview.clone())
                .flatten()
        })
    });
    // A failed re-read: its reason above the values it kept.
    let detail_notice = computed(move || c.kube_view.with(|view| view.detail_notice.clone()));
    dynamic(move || {
        let Some(overview) = overview.get() else {
            let message = c.kube_view.with(|view| {
                if view.detail_uid.as_deref() == Some(pod.uid.as_str()) {
                    view.detail_text.to_string()
                } else {
                    "Loading selected resource…".into()
                }
            });
            return view()
                .label("Live resource overview")
                .w_full()
                .min_w(px(0.))
                .child(caption(message))
                .into_element();
        };
        let mut detail = overview.detail.clone();
        if values_shown.get() {
            overview.protected.reveal(&mut detail);
        }
        let opener = workflow.map(|workflow| Opener {
            c,
            workflow,
            uid: pod.uid.clone(),
            links: std::rc::Rc::new(detail.links.clone()),
            errors: link_errors,
        });
        let mut body = view()
            .label("Live resource overview")
            .w_full()
            .min_w(px(0.))
            .flex_shrink_0()
            .child(dynamic(move || {
                let notice = detail_notice.get();
                (!notice.is_empty()).then(|| {
                    text(notice.to_string())
                        .typeset(TextStyle::Caption)
                        .text_color(theme::warning)
                        .selectable(true)
                        .mb(px(12.))
                })
            }));
        // A Deployment's Logs: every Pod it owns, as its row action opens them.
        if overview.kind == "Deployment" {
            let row = pod.clone();
            body = body.child(
                view().items_start().mb(px(18.)).child(
                    button()
                        .app_class(crate::presentation::outlined_control_class)
                        .h(px(30.))
                        .px(px(8.))
                        .accessibility_label("Logs for this Deployment")
                        .text_color(theme::text)
                        .on_press(move || c.open_workload_logs(row.clone()))
                        .child(
                            control_content(6.)
                                .child(icon("logs"))
                                .child(text("Logs").typeset(TextStyle::Caption)),
                        ),
                ),
            );
        }
        if let Some(issue) = &overview.issue {
            // The reference notice: tinted surface, no outline, 18pt before
            // content. Its tone follows the resource's classified status, so a
            // CrashLoopBackOff banner reads as the failure the row shows.
            let danger = classify_status(&resource_status(&pod)) == Tone::Danger;
            body = body.child(
                view()
                    .px(px(14.))
                    .py(px(12.))
                    .mb(px(18.))
                    .gap(px(5.))
                    .rounded(px(7.))
                    .bg(move || {
                        if danger {
                            theme::danger_surface()
                        } else {
                            theme::warning_surface()
                        }
                    })
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(8.))
                            .child(icon("triangle-alert").text_color(move || {
                                if danger {
                                    theme::danger()
                                } else {
                                    theme::warning()
                                }
                            }))
                            .child(
                                text(issue.title.clone())
                                    .typeset(TextStyle::BodyStrong)
                                    .text_color(move || {
                                        if danger {
                                            theme::danger()
                                        } else {
                                            theme::warning()
                                        }
                                    }),
                            ),
                    )
                    .child(
                        text(issue.message.clone())
                            .typeset(TextStyle::Caption)
                            .selectable(true),
                    ),
            );
        }
        // A Pod's Overview leads with its usage history, once it has one.
        if overview.kind == "Pod" {
            body = body.child(dynamic(move || {
                has_history.get().then(|| {
                    crate::usage_history::section(
                        c,
                        usage_history,
                        usage_now,
                        crate::presentation::space::SECTION,
                    )
                })
            }));
        }
        // Containers, their probes and Conditions are drawn natively below.
        for group in detail.sections.iter().filter(|s| {
            !s.advanced && !matches!(s.title.as_str(), "Conditions" | "Containers" | "Probes")
        }) {
            body = body.child(detail_group(
                group,
                None,
                opener.as_ref(),
                &overview.detail.owners,
            ));
        }
        if !overview.containers.is_empty() {
            let last = overview.containers.len().saturating_sub(1);
            // Ports forward to this resource, looked up again when pressed; the
            // first container's ports answer ⌥⌘F.
            let source: crate::forwards::OriginSource = {
                let uid = pod.uid.clone();
                std::rc::Rc::new(move || {
                    let target = c
                        .kube_view
                        .with_untracked(|v| v.targets.iter().find(|t| t.uid == uid).cloned())?;
                    let connection = c.kube_service.with(|s| s.edit_connection(&target))?;
                    Some((connection, crate::forwards::native_resource(&target)))
                })
            };
            let first_ports = overview
                .containers
                .iter()
                .position(|container| !container.port_list.is_empty() && !container.init);
            let cards =
                view()
                    .w_full()
                    .min_w(px(0.))
                    .child(
                        overview
                            .containers
                            .iter()
                            .enumerate()
                            .map(|(index, container)| {
                                // A container that ran to a clean exit (a finished
                                // init or ephemeral container) completed; it is not a
                                // readiness problem.
                                let (ready_label, tone) = container_status(
                                    container.ready,
                                    &container.state,
                                    container.init || container.ephemeral,
                                );
                                let ready_tone = tone_color(tone);
                                // The Image fact's divider closes the card, so the card
                                // draws no second rule. The last card's margin collapses
                                // into the section's 28pt.
                                let mut header = view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(icon("box").w(px(14.)).h(px(14.)))
                                    .child(
                                        text(format!(
                                            "{}{}",
                                            container.name,
                                            if container.init {
                                                " · init"
                                            } else if container.ephemeral {
                                                " · ephemeral"
                                            } else {
                                                ""
                                            }
                                        ))
                                        .typeset(TextStyle::BodyStrong)
                                        .min_w(px(0.))
                                        .flex_1(),
                                    );
                                if overview.kind == "Pod" {
                                    header = header
                                        .child(log_action(
                                            c,
                                            pod.clone(),
                                            container.name.clone(),
                                            false,
                                        ))
                                        .child(container.previous.is_some().then(|| {
                                            log_action(c, pod.clone(), container.name.clone(), true)
                                        }))
                                        .child(use_context::<crate::pod_shell::Controller>().map(
                                            |shells| {
                                                let pod = pod.clone();
                                                let name = container.name.clone();
                                                let running = container.state == "Running"
                                                    || container
                                                        .state
                                                        .starts_with("Running since ");
                                                // Attach sits beside Shell only where the
                                                // spec keeps stdin open.
                                                let attach =
                                                    container.stdin.then(|| {
                                                        let pod = pod.clone();
                                                        let name = name.clone();
                                                        button()
                                                            .app_class(control_class)
                                                            .h(px(26.))
                                                            .px(px(6.))
                                                            .accessibility_label(format!(
                                                                "Attach to container {name}"
                                                            ))
                                                            .disabled(!running)
                                                            .on_press(move || {
                                                                shells.attach_row(
                                                                    c,
                                                                    &pod,
                                                                    Some(name.clone()),
                                                                )
                                                            })
                                                            .child(
                                                                control_content(5.)
                                                                    .child(icon("square-terminal"))
                                                                    .child(text("Attach").typeset(
                                                                        TextStyle::Caption,
                                                                    )),
                                                            )
                                                    });
                                                let shell = button()
                                                    .app_class(control_class)
                                                    .h(px(26.))
                                                    .px(px(6.))
                                                    .accessibility_label(format!(
                                                        "Shell for container {name}"
                                                    ))
                                                    .disabled(!running)
                                                    .on_press(move || {
                                                        shells.open_row(c, &pod, Some(name.clone()))
                                                    })
                                                    .child(
                                                        control_content(5.)
                                                            .child(icon("square-terminal"))
                                                            .child(
                                                                text("Shell")
                                                                    .typeset(TextStyle::Caption),
                                                            ),
                                                    );
                                                view()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(4.))
                                                    .child(shell)
                                                    .child(attach)
                                            },
                                        ));
                                }
                                let mut item = view()
                                    .mb(px(if index == last { 0. } else { 20. }))
                                    .gap(px(6.))
                                    .child(header)
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.))
                                            // A template's pill already says what it is.
                                            .map(|row| {
                                                if container.state == "Pod template" {
                                                    row
                                                } else {
                                                    row.tooltip(
                                                        text(container.state.clone())
                                                            .typeset(TextStyle::Caption),
                                                    )
                                                }
                                            })
                                            .child(status_text(ready_label, ready_tone))
                                            .child(
                                                container
                                                    .restarts
                                                    .map(|n| caption(format!("{n} restarts"))),
                                            ),
                                    )
                                    .child(container_image().image(container.image.clone()))
                                    .child(container_allocations().allocations({
                                        let base = container
                                            .allocations
                                            .iter()
                                            .map(|(name, request, limit)| {
                                                crate::resource_pages::AllocationView {
                                                    name: name.clone(),
                                                    request: request.clone(),
                                                    limit: limit.clone(),
                                                    ..Default::default()
                                                }
                                            })
                                            .collect::<Vec<_>>();
                                        let key = (
                                            pod.namespace.clone(),
                                            pod.name.clone(),
                                            pod.uid.clone(),
                                            pod.created_at_ns,
                                            container.name.clone(),
                                        );
                                        // Live usage updates in place; the
                                        // memo changes only with the values.
                                        computed(move || {
                                            let used = c
                                                .kube_view
                                                .with(|v| container_usage(&v.pod_usage, &key));
                                            // Tones compare raw quantities; the
                                            // cells then read like usage.
                                            with_usage(&base, used)
                                                .into_iter()
                                                .map(|mut row| {
                                                    row.request = crate::workspace::quantity_text(
                                                        &row.name,
                                                        &row.request,
                                                    );
                                                    row.limit = crate::workspace::quantity_text(
                                                        &row.name, &row.limit,
                                                    );
                                                    row
                                                })
                                                .collect::<Vec<_>>()
                                        })
                                    }));
                                if let Some(previous) = &container.previous {
                                    item = item.child(caption(previous.clone()));
                                }
                                if !container.port_list.is_empty() && !container.init {
                                    let keyboard = first_ports == Some(index);
                                    item = item.child(crate::forwards::ports_section(
                                        c,
                                        source.clone(),
                                        container.port_list.clone(),
                                        move || {
                                            keyboard && c.details.get() && !c.generic_route.get()
                                        },
                                    ));
                                } else if !container.ports.is_empty() {
                                    item = item
                                        .child(inspector_fact("Ports", container.ports.clone()));
                                }
                                item.child(container_probes().probes(container.probes.clone()))
                            }),
                    );
            body = body.child(section(
                if overview.kind == "Deployment" {
                    "Pod template containers"
                } else {
                    "Containers"
                },
                cards,
            ));
        }
        // A Deployment's Pods are the next step after its containers; its
        // conditions repeat what the rollout facts and any notice already say.
        let conditions_section;
        {
            let mut conditions = overview.conditions.clone();
            conditions.sort_by_key(|c| condition_failing(&c.name, &c.status).is_none());
            let rows = view()
                .w_full()
                .min_w(px(0.))
                .child(conditions.is_empty().then(|| {
                    text("No conditions reported")
                        .typeset(TextStyle::Caption)
                        .text_color(theme::muted)
                }))
                .child(conditions.into_iter().map(|condition| {
                    let failing = condition_failing(&condition.name, &condition.status);
                    let value = if condition.reason.is_empty() {
                        condition.status.clone()
                    } else {
                        format!("{} · {}", condition.status, condition.reason)
                    };
                    view()
                        .flex_row()
                        .items_start()
                        .gap(px(12.))
                        .py(px(6.))
                        .border_b_1()
                        .border_color(theme::line)
                        .child(caption(condition.name.clone()).w(px(128.)).flex_shrink_0())
                        .child(
                            view()
                                .min_w(px(0.))
                                .flex_1()
                                .gap(px(3.))
                                .child(match failing {
                                    Some(tone) => {
                                        status_text(value, tone_color(tone)).into_element()
                                    }
                                    None => text(value)
                                        .typeset(TextStyle::Caption)
                                        .selectable(true)
                                        .into_element(),
                                })
                                .child((!condition.message.is_empty()).then(|| {
                                    text(condition.message.clone())
                                        .typeset(TextStyle::Caption)
                                        .text_color(theme::muted)
                                        .selectable(true)
                                })),
                        )
                }));
            conditions_section = Some(section("Conditions", rows));
        }
        let (related, related_message) = c
            .kube_view
            .with(|v| (v.related.clone(), v.related_message.clone()));
        {
            let request = use_context::<crate::resource_actions::RelatedRequest>();
            let parent = pod.uid.clone();
            let list = view()
                .w_full()
                .min_w(px(0.))
                .gap(px(6.))
                .items_start()
                .child(related.iter().cloned().map(|target| {
                    let parent = parent.clone();
                    let label = format!(
                        "{} / {}",
                        match target.kind {
                            kithscope_kube::Kind::Deployments => "Deployment",
                            kithscope_kube::Kind::Pods => "Pod",
                        },
                        target.name
                    );
                    link_control(label.clone(), format!("Open related {label}"), move || {
                        if let Some(request) = request {
                            request.0.set(Some((parent.clone(), target.clone())));
                        }
                    })
                }))
                .child((related.is_empty() && related_message.is_empty()).then(|| {
                    text("No related resources reported")
                        .typeset(TextStyle::Caption)
                        .text_color(theme::muted)
                }))
                .child((!related_message.is_empty()).then(|| {
                    text(related_message.to_string())
                        .typeset(TextStyle::Caption)
                        .text_color(theme::muted)
                        .selectable(true)
                }));
            let related_section = section("Related resources", list);
            // A Deployment's Pods, summed from live samples by its selector;
            // absent until one of them reports.
            if overview.kind == "Deployment" {
                let uid = pod.uid.clone();
                let usage = computed(move || {
                    c.kube_view.with(|v| {
                        v.rows
                            .iter()
                            .find(|row| row.uid == uid && (row.cpu_reported || row.memory_reported))
                            .map(|row| {
                                (
                                    row.cpu_reported.then_some(row.cpu_milli),
                                    row.memory_reported.then_some(row.memory_mib),
                                )
                            })
                    })
                });
                body = body.child(dynamic(move || {
                    if has_history.get() {
                        return Some(
                            crate::usage_history::section(
                                c,
                                usage_history,
                                usage_now,
                                crate::presentation::space::SECTION,
                            )
                            .into_element(),
                        );
                    }
                    usage.get().map(|(cpu, memory)| {
                        section(
                            "Usage",
                            view()
                                .w_full()
                                .min_w(px(0.))
                                .child(inspector_fact(
                                    "CPU",
                                    cpu.map_or_else(|| "—".into(), crate::workspace::cpu_text),
                                ))
                                .child(inspector_fact(
                                    "Memory",
                                    memory
                                        .map_or_else(|| "—".into(), crate::workspace::memory_text),
                                )),
                        )
                        .into_element()
                    })
                }));
            }
            if overview.kind == "Deployment" {
                body = body.child(related_section).child(conditions_section);
            } else {
                body = body.child(conditions_section).child(related_section);
            }
        }
        for group in detail.sections.iter().filter(|s| s.advanced) {
            body = body.child(detail_group(
                group,
                Some(values_shown),
                opener.as_ref(),
                &overview.detail.owners,
            ));
        }
        if detail.limited {
            body = body.child(caption(
                "Overview is bounded; use YAML for the full document.",
            ));
        }
        body.into_element()
    })
}

/// An Event card's time line at `now` (`5m ago · 3 occurrences`), as the
/// native and generic Events cards read it.
pub(crate) fn event_when(last_seen: Option<u64>, count: Option<i32>, now: u64) -> String {
    let mut when = last_seen.map_or_else(
        || "Time not reported".to_string(),
        |at| format!("{} ago", crate::presentation::age_at(at, now)),
    );
    if let Some(count) = count.filter(|count| *count > 0) {
        when.push_str(&format!(
            " · {count} {}",
            if count == 1 {
                "occurrence"
            } else {
                "occurrences"
            }
        ));
    }
    when
}

/// Events for one original UID and the objects it owns, newest first, as
/// reference cards. `message` explains an empty list or a failed lookup;
/// `notice` warns about owned Events that could not be read or were bounded.
pub(crate) fn events_section(
    items: &[crate::live::EventFact],
    message: String,
    notice: String,
) -> impl IntoElement + use<> {
    let notice = (!notice.is_empty()).then(|| {
        text(notice)
            .typeset(TextStyle::Caption)
            .text_color(theme::warning)
            .selectable(true)
            .mb(px(12.))
    });
    let body = if items.is_empty() {
        view().child(
            text(message)
                .typeset(TextStyle::Caption)
                .text_color(theme::muted)
                .selectable(true),
        )
    } else {
        let last = items.len().saturating_sub(1);
        // The reference list opens with a hairline; each card closes with one.
        view()
            .w_full()
            .min_w(px(0.))
            .border_t_1()
            .border_color(theme::line)
            .pt(px(12.))
            .child(items.iter().enumerate().map(|(index, event)| {
                let when = event_when(event.last_seen, event.count, crate::worker::now());
                let mut card = view()
                    .pb(px(16.))
                    .mb(px(if index == last { 0. } else { 16. }))
                    .gap(px(6.))
                    .border_b_1()
                    .border_color(theme::line)
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(8.))
                            .child(status_text(
                                event.kind.clone(),
                                if event.warning {
                                    theme::warning()
                                } else {
                                    theme::muted()
                                },
                            ))
                            .child(view().flex_1())
                            .child(caption(when)),
                    );
                if !event.object.is_empty() {
                    card = card.child(
                        text(event.object.clone())
                            .typeset(TextStyle::Caption)
                            .text_color(theme::muted)
                            .selectable(true),
                    );
                }
                if !event.reason.is_empty() {
                    card = card.child(
                        text(event.reason.clone())
                            .typeset(TextStyle::Label)
                            .selectable(true),
                    );
                }
                if !event.message.is_empty() {
                    card = card.child(
                        text(event.message.clone())
                            .typeset(TextStyle::Caption)
                            .text_color(theme::muted)
                            .selectable(true),
                    );
                }
                card
            }))
    };
    section(
        "Events for this resource",
        view().w_full().min_w(px(0.)).child(notice).child(body),
    )
}

/// Inspector Events for the selected original UID.
pub(crate) fn events(c: State, uid: String) -> impl IntoElement {
    // Only this resource's Events: a list watch or metrics publish leaves them
    // equal and the cards (and any text selected in them) in place.
    let shown = computed(move || {
        c.kube_view.with(|view| {
            (
                view.detail_uid.as_deref() == Some(uid.as_str()),
                view.event_items.clone(),
                view.events.clone(),
                view.event_notice.clone(),
            )
        })
    });
    dynamic(move || {
        let (current, items, message, notice) = shown.get();
        let content = if current {
            events_section(&items, message.to_string(), notice.to_string()).into_element()
        } else {
            caption("Loading selected resource…").into_element()
        };
        view()
            .label("Live resource events")
            .w_full()
            .min_w(px(0.))
            .flex_shrink_0()
            .child(content)
            .into_element()
    })
}

#[cfg(test)]
mod tests {
    use crate::resource_workflow_tests::{Fixture, connect};
    use crate::test_wait::StateWait;
    use serde_json::json;
    use std::time::Duration;

    /// Named resources in the native Pod inspector open in their own tab, as
    /// a generic detail page's links do; a failure stays beside its link.
    #[test]
    fn actual_native_pod_inspector_links_open_node_and_owner_in_their_own_tabs() {
        let fixture = Fixture::new();
        fixture.control("legacy-lists.json", &json!(true));
        fixture.control("legacy-object.json", &json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Pod","resourceVersion":"legacy-rv","ownerReferences":[{"apiVersion":"apps/v1","kind":"ReplicaSet","name":"owned-rs","uid":"owned-rs-uid","controller":true}]},"spec":{"nodeName":"owned-node","serviceAccountName":"reader","containers":[{"name":"app","image":"fixture:owned","env":[{"name":"PASSWORD","valueFrom":{"secretKeyRef":{"name":"private-values","key":"password"}}}]}],"volumes":[{"name":"data","persistentVolumeClaim":{"claimName":"data-claim"}}]},"status":{"phase":"Running"}}));
        fixture.control("workloads-audit.json", &json!({"replicasets":[{"apiVersion":"apps/v1","kind":"ReplicaSet","metadata":{"name":"owned-rs","namespace":"test","uid":"owned-rs-uid","resourceVersion":"rs-rv"},"spec":{"replicas":1,"selector":{"matchLabels":{"app":"owned"}}},"status":{"replicas":1,"readyReplicas":1}}]}));
        let mut app = crate::tsx::tests::start();
        connect(&mut app, &fixture);
        app.press("label:Pods").unwrap();
        app.wait_state("text:owned-legacy-resource").unwrap();
        app.press("text:owned-legacy-resource").unwrap();
        // Node, owner chain, account, environment source and claim are links.
        app.wait_state("label:Open Node owned-node").unwrap();
        app.wait_state("label:Open Controlled by ReplicaSet owned-rs")
            .unwrap();
        app.wait_state("label:Open Service account reader").unwrap();
        app.wait_state("label:Open PASSWORD Secret private-values / password")
            .unwrap();
        app.wait_state("label:Open Source data-claim").unwrap();
        // A kind this connection does not serve says so beside its link.
        app.press("label:Open Service account reader").unwrap();
        app.wait_state("text:ServiceAccount is not served on this connection.")
            .unwrap();
        app.press("label:Open Node owned-node").unwrap();
        app.wait_state("label:Work tab Node · owned-node").unwrap();
        // The opened tab is the one on screen: the native inspector is hidden.
        app.wait_for_gone("label:Open Node owned-node", Duration::from_secs(10))
            .unwrap();
        app.press("label:Pods").unwrap();
        app.wait_state("text:owned-legacy-resource").unwrap();
        if !app
            .screen()
            .matches("label:Open Controlled by ReplicaSet owned-rs")
            .unwrap()
        {
            app.press("text:owned-legacy-resource").unwrap();
        }
        app.wait_state("label:Open Controlled by ReplicaSet owned-rs")
            .unwrap();
        app.press("label:Open Controlled by ReplicaSet owned-rs")
            .unwrap();
        app.wait_state("label:Work tab ReplicaSet · owned-rs")
            .unwrap();
        let requests = fixture.requests();
        for path in [
            "/api/v1/nodes/owned-node",
            "/apis/apps/v1/namespaces/test/replicasets/owned-rs",
        ] {
            assert!(
                requests.iter().any(|r| r["path"] == path),
                "{path} was read to resolve the link"
            );
        }
        assert!(requests.iter().all(|r| r["method"] == "GET"));
    }

    /// A Deployment's selector is chips, an expression kept whole in one.
    #[test]
    fn actual_native_deployment_inspector_selector_is_chips() {
        let fixture = Fixture::new();
        fixture.control("legacy-lists.json", &json!(true));
        fixture.control("legacy-object.json", &json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"owned-legacy-resource","namespace":"test","uid":"owned-legacy-Deployment","resourceVersion":"1","generation":1},"spec":{"replicas":1,"selector":{"matchLabels":{"app":"owned"},"matchExpressions":[{"key":"tier","operator":"In","values":["a","b"]}]},"template":{"metadata":{"labels":{"app":"owned","tier":"a"}},"spec":{"containers":[{"name":"app","image":"fixture:v1"}]}}},"status":{"replicas":1,"readyReplicas":1,"updatedReplicas":1,"availableReplicas":1,"observedGeneration":1}}));
        let mut app = crate::tsx::tests::start();
        connect(&mut app, &fixture);
        app.press("label:Deployments").unwrap();
        app.wait_state("text:owned-legacy-resource").unwrap();
        app.press("text:owned-legacy-resource").unwrap();
        app.wait_state("text:tier in (a, b)").unwrap();
        app.wait_state("text:app=owned").unwrap();
        assert!(fixture.requests().iter().all(|r| r["method"] == "GET"));
    }
}
