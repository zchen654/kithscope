//! One compact resource header: title, joined namespace/search and list tools.
use crate::presentation::space;
use crate::presentation::{TextStyle, Typeset};
use crate::{
    appearance as theme, namespace::namespace_picker, presentation::*, worker::Snapshot,
    workspace::State,
};
use nsh_base::{button, popover};
use nsh_core::{
    color::rgba,
    element::{color, input},
    prelude::*,
};
use std::sync::Arc;

fn view_toggle(
    label: &'static str,
    selected: impl Fn() -> bool + Copy + 'static,
    press: impl Fn() + 'static,
    count: Option<Signal<Arc<Snapshot>>>,
    measured: impl Fn(f32) + 'static,
) -> impl IntoElement {
    let width = use_context::<Signal<f32>>();
    button()
        .app_class(crate::presentation::control_class)
        .h(px(26.))
        .px(px(8.))
        .rounded(px(4.))
        .accessibility_label(label)
        .selected(selected)
        // The switch's sliding thumb draws the selected fill behind both options.
        .bg(rgba(0))
        .text_color(move || {
            if selected() {
                theme::text()
            } else {
                theme::muted()
            }
        })
        .hover(|s| s.bg(theme::hover()))
        .on_press(press)
        .child(
            control_content(5.)
                .h(px(24.))
                // The button adds 8pt of padding on each side of its content.
                .on_layout(move |b: &Bounds<Points>| measured(b.size.width.0 + 16.))
                .child(dynamic(move || {
                    let compact = width.is_some_and(|w| w.get() < 900.);
                    if label == "Needs attention" && width.is_some_and(|w| w.get() < 650.) {
                        icon("activity").into_element()
                    } else {
                        text(if label == "Needs attention" && compact {
                            "Attention"
                        } else {
                            label
                        })
                        .typeset(TextStyle::Caption)
                        .into_element()
                    }
                }))
                .child(dynamic(move || {
                    count.map(|s| {
                        text(move || s.with(|v| v.attention.to_string()))
                            .typeset(TextStyle::Meta)
                            .tabular_nums()
                            .text_color(theme::warning)
                    })
                })),
        )
}
pub(crate) fn render(
    c: State,
    status: Signal<String>,
    extras: Signal<u8>,
) -> nsh_core::element::View {
    let status_open = signal(false);
    let counts = stored(Vec::<(
        (u64, kithscope_kube::Kind, kithscope_core::Query),
        usize,
    )>::new());
    effect(move || {
        let _kind = c.resource_kind.get();
        status_open.set(false);
    });
    view()
        .h(px(space::HEADER))
        .label("Resource header")
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(10.))
        .px(px(space::GUTTER))
        .window_drag(true)
        .border_b_1()
        .border_color(theme::border)
        // One fixed 222pt lane (the former 124pt title + 10pt gap + 88pt count)
        // keeps namespace and search in place across kinds and counts. Inside
        // it the count hugs its title; the unused width stays invisible.
        .child(
            view()
                .w(px(222.))
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .child(
                    text(move || {
                        if c.resource_kind.get() == kithscope_kube::Kind::Deployments {
                            "Deployments"
                        } else {
                            "Pods"
                        }
                    })
                    .min_w(px(0.))
                    .truncate()
                    .test_id("Resource title")
                    .typeset(TextStyle::Title),
                )
                .child(
                    view()
                        .h(px(20.))
                        .px(px(6.))
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .bg(theme::surface)
                        .child(
                            text(move || {
                                let shown = c.snapshot.get();
                                let current = c.service.with(|s| s.current_snapshot(&shown));
                                let known = if c.live_mode.get() {
                                    let live = c.kube_service.with(|s| s.view());
                                    current
                                        && !live.resources_loading
                                        && matches!(
                                            live.resource_state,
                                            Some(kithscope_kube::State::Ready)
                                        )
                                        && live.epoch == shown.source_epoch
                                        && c.kube_view.with(|polled| {
                                            !polled.resources_loading
                                                && matches!(
                                                    polled.resource_state,
                                                    Some(kithscope_kube::State::Ready)
                                                )
                                                && live.epoch == polled.epoch
                                                && live.generation == polled.generation
                                        })
                                } else {
                                    current && c.developer_fixtures
                                };
                                // A count, once known for this connection, kind and query,
                                // stays through relists and returns with a cached kind.
                                let kind = c.resource_kind.get();
                                if known {
                                    let key = (shown.source_epoch, kind, shown.query.clone());
                                    counts.with(|r| {
                                        r.retain(|(k, _)| *k != key);
                                        r.insert(0, (key, shown.count));
                                        r.truncate(8);
                                    });
                                    return shown.count.to_string();
                                }
                                let (epoch, query) = c.service.with(|s| s.request_scope());
                                if let Some(count) = counts.with(|r| {
                                    r.iter()
                                        .find(|((e, k, q), _)| {
                                            *e == epoch && *k == kind && *q == query
                                        })
                                        .map(|(_, n)| *n)
                                }) {
                                    count.to_string()
                                } else if c.live_mode.get()
                                    && c.kube_view
                                        .with(|v| v.resources_loading || v.resource_state.is_none())
                                {
                                    "Loading".into()
                                } else {
                                    "Count unknown".into()
                                }
                            })
                            .test_id("Resource count")
                            .typeset(TextStyle::Meta)
                            .tabular_nums()
                            .flex_shrink_0()
                            .truncate()
                            .text_color(theme::muted),
                        ),
                ),
        )
        .child(
            view()
                .label("Namespace and search")
                .app_class(crate::presentation::SCOPE_BAR)
                .w(move || px((c.workspace_width.get() - 580.).clamp(260., 540.)))
                .flex_shrink_0()
                .child(namespace_picker(
                    c.spaces,
                    move || c.query(),
                    move || c.blur_table(),
                    move || !c.settings_open.get() && !c.detail_full.get(),
                ))
                .child(view().w(px(1.)).h_full().bg(theme::input))
                .child(
                    view()
                        .flex_1()
                        .flex_row()
                        .items_center()
                        .gap(px(6.))
                        .px(px(9.))
                        .text_color(theme::muted)
                        .child(crate::input_focus::dismiss_outside(c.search_ref))
                        .child(icon("search"))
                        .child(
                            input()
                                .element_ref(&c.search_ref)
                                .flex_1()
                                .h(px(26.))
                                .typeset(TextStyle::Caption)
                                .placeholder(move || {
                                    if c.resource_kind.get() == kithscope_kube::Kind::Pods {
                                        "Search pods…  ⌘K"
                                    } else {
                                        "Search deployments…  ⌘K"
                                    }
                                })
                                .label(move || {
                                    if c.resource_kind.get() == kithscope_kube::Kind::Pods {
                                        "Search pods"
                                    } else {
                                        "Search deployments"
                                    }
                                })
                                .text_color(theme::text)
                                .placeholder_color(move || color(theme::muted()))
                                .value(c.query_text)
                                .on_focus(move || c.blur_table())
                                .on_change(move |v: &str| {
                                    c.query_text.set(v.to_owned());
                                    c.query();
                                }),
                        ),
                ),
        )
        .child(view().flex_1())
        .child(dynamic(move || {
            (c.resource_kind.get() == kithscope_kube::Kind::Pods).then(|| {
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .label("Pod list tools")
                    // All / Needs attention: the user-approved list switch
                    // (prototype direction of 2 November 2026).
                    .child({
                        // One raised thumb slides between the two options
                        // on the surface spring; Reduce Motion places it at once.
                        let widths = signal([0_f32; 2]);
                        let offset = animated_value(0.);
                        let placed = stored(false);
                        let thumb = move || {
                            let [all, attention] = widths.get();
                            if c.attention.get() {
                                (2. + all, attention)
                            } else {
                                (2., all)
                            }
                        };
                        effect(move || {
                            let (x, w) = thumb();
                            if w <= 0. {
                                return;
                            }
                            if crate::presentation::motion_reduced() || !placed.get() {
                                placed.replace(true);
                                offset.set(x);
                            } else {
                                offset.spring(x, crate::presentation::motion::surface_spring());
                            }
                        });
                        let measure = move |slot: usize| {
                            move |width: f32| {
                                if widths.with(|w| w[slot] != width) {
                                    widths.update(|w| w[slot] = width);
                                }
                            }
                        };
                        view()
                            .flex_row()
                            .items_center()
                            .h(px(space::CONTROL))
                            .p(px(2.))
                            .rounded(px(5.))
                            .bg(theme::surface)
                            .child(
                                view()
                                    .absolute()
                                    .left(px(0.))
                                    .top(px(2.))
                                    .h(px(26.))
                                    .rounded(px(4.))
                                    .w(move || px(thumb().1))
                                    .bg(theme::raised)
                                    .bind_translate_x(&offset)
                                    .pointer_events(PointerEvents::None)
                                    .accessibility_elements_hidden(true),
                            )
                            .child(view_toggle(
                                "All",
                                move || !c.attention.get(),
                                move || {
                                    c.attention.set(false);
                                    c.query();
                                },
                                None,
                                measure(0),
                            ))
                            .child(view_toggle(
                                "Needs attention",
                                move || c.attention.get(),
                                move || {
                                    c.attention.set(true);
                                    c.query();
                                },
                                Some(c.snapshot),
                                measure(1),
                            ))
                    })
                    .child(
                        popover()
                            .open(move || Some(status_open.get()))
                            .on_open_change(move |event: &nsh_base::PopoverEvent| {
                                if let nsh_base::PopoverEvent::OpenChange(open, _) = event {
                                    status_open.set(*open);
                                }
                            })
                            .popup_class(crate::presentation::popup_motion_class)
                            .popup_starting_class(crate::presentation::popup_entrance_class)
                            .popup_ending_class(crate::presentation::popup_exit_class)
                            .align(Align::End)
                            .offset(px(5.))
                            .popup_style(popup_style)
                            .trigger(
                                button()
                                    .app_class(crate::presentation::control_class)
                                    .h(px(26.))
                                    .px(px(3.))
                                    .accessibility_label("Filter status")
                                    .selected(move || !status.get().is_empty())
                                    .text_color(theme::muted)
                                    .child(
                                        control_content(4.)
                                            .child(icon("list-filter"))
                                            .child(caption("Status")),
                                    ),
                            )
                            .child(view().w(px(180.)).child(dynamic(move || {
                                // Statuses this kind can have; a Deployment
                                // is never CrashLoopBackOff.
                                if c.resource_kind.get() == kithscope_kube::Kind::Deployments {
                                    &["All statuses", "Available", "Unavailable", "Scaled to 0"][..]
                                } else {
                                    &[
                                        "All statuses",
                                        "Running",
                                        "CrashLoopBackOff",
                                        "Init:CrashLoopBackOff",
                                        "Pending",
                                    ][..]
                                }
                                .iter()
                                .copied()
                                // Offer only statuses some row in scope has,
                                // and the current choice, each with its count.
                                .filter(move |value| {
                                    *value == "All statuses"
                                        || status.get() == *value
                                        || c.snapshot.with(|shown| {
                                            shown
                                                .status_counts
                                                .iter()
                                                .any(|(name, count)| name == value && *count > 0)
                                        })
                                })
                                .map(move |value| {
                                    button()
                                        .app_class(crate::presentation::control_class)
                                        .h(px(30.))
                                        .px(px(8.))
                                        .rounded(px(6.))
                                        .accessibility_label(value)
                                        .selected(move || {
                                            status.get()
                                                == if value == "All statuses" { "" } else { value }
                                        })
                                        .hover(|s| s.bg(theme::hover()))
                                        .child(
                                            crate::presentation::navigation_content(8.)
                                                .child(
                                                    view()
                                                        .w(px(12.))
                                                        .h(px(12.))
                                                        .flex_shrink_0()
                                                        .child(dynamic(move || {
                                                            (status.get()
                                                                == if value == "All statuses" {
                                                                    ""
                                                                } else {
                                                                    value
                                                                })
                                                            .then(|| {
                                                                icon("check").w(px(12.)).h(px(12.))
                                                            })
                                                        })),
                                                )
                                                .child(
                                                    text(value)
                                                        .typeset(TextStyle::Caption)
                                                        .flex_1()
                                                        .min_w(px(0.)),
                                                )
                                                .child(
                                                    text(move || {
                                                        c.snapshot.with(|shown| {
                                                            let counts = &shown.status_counts;
                                                            if value == "All statuses" {
                                                                counts
                                                                    .iter()
                                                                    .map(|(_, n)| n)
                                                                    .sum::<usize>()
                                                            } else {
                                                                counts
                                                                    .iter()
                                                                    .find(|(name, _)| name == value)
                                                                    .map_or(0, |(_, n)| *n)
                                                            }
                                                            .to_string()
                                                        })
                                                    })
                                                    .typeset(TextStyle::Meta)
                                                    .tabular_nums()
                                                    .text_color(theme::muted),
                                                ),
                                        )
                                        .on_press(move || {
                                            status.set(if value == "All statuses" {
                                                String::new()
                                            } else {
                                                value.into()
                                            });
                                            c.service.with(|s| {
                                                s.change(|r| {
                                                    r.query.status = status.get();
                                                    r.start = 0;
                                                    r.selected = None;
                                                })
                                            });
                                            c.details.set(false);
                                            status_open.set(false);
                                        })
                                })
                                .collect::<Vec<_>>()
                            }))),
                    )
                    .child(
                        popover()
                            .popup_class(crate::presentation::popup_motion_class)
                            .popup_starting_class(crate::presentation::popup_entrance_class)
                            .popup_ending_class(crate::presentation::popup_exit_class)
                            .align(Align::End)
                            .offset(px(5.))
                            .popup_style(popup_style)
                            .trigger(quiet_button("Columns", "columns-3", || {}))
                            .child(
                                view()
                                    .w(px(180.))
                                    .child(
                                        text("Visible columns").typeset(TextStyle::Label).p(px(7.)),
                                    )
                                    .child(
                                        [("CPU", 1u8), ("Memory", 2), ("Node", 4), ("Age", 8)]
                                            .into_iter()
                                            .map(move |(name, bit)| {
                                                button()
                                                    .app_class(crate::presentation::control_class)
                                                    .h(px(30.))
                                                    .px(px(8.))
                                                    .accessibility_label(format!("Show {name}"))
                                                    .selected(move || extras.get() & bit != 0)
                                                    // Live rows carry no per-row metrics yet.
                                                    .disabled(move || bit < 4 && c.live_mode.get())
                                                    .on_press(move || {
                                                        extras.set(extras.get() ^ bit)
                                                    })
                                                    .child(
                                                        navigation_content(0.)
                                                            .child(
                                                                text(name)
                                                                    .typeset(TextStyle::Caption)
                                                                    .flex_1(),
                                                            )
                                                            .child(dynamic(move || {
                                                                (extras.get() & bit != 0)
                                                                    .then(|| icon("check"))
                                                            })),
                                                    )
                                            }),
                                    ),
                            ),
                    )
            })
        }))
}
