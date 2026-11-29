//! Presentation controls for the persistent reader. These functions introduce
//! no reader/session owner: the dock keeps source generations and native state.
use crate::presentation::{TextStyle, Typeset};
use crate::{appearance as theme, presentation::*, workspace::State};
use kithscope_core::log_format::{Severity, SeverityFilter, TimestampDisplay};
use nsh_base::{ButtonElement, PopoverEvent, button, checkbox, popover};
use nsh_core::{
    element::{input, scroll},
    prelude::*,
};

/// A toolbar trigger that opens a menu: its label plus a chevron, so it
/// reads as a menu rather than a toggle.
fn menu_action(label: impl Into<SharedString>, value: &'static str) -> ButtonElement {
    let label: SharedString = label.into();
    button()
        .app_class(control_class)
        .h(px(24.))
        .px(px(6.))
        .flex_shrink_0()
        .accessibility_label(label)
        .child(
            control_content(2.)
                .child(text(value).typeset(TextStyle::Caption))
                .child(icon("chevron-down").w(px(10.)).h(px(10.))),
        )
}

/// One segment of a two-way switch: the selected segment is raised.
fn segment(
    label: &'static str,
    value: &'static str,
    selected: impl Fn() -> bool + Copy + 'static,
    press: impl Fn() + 'static,
) -> ButtonElement {
    button()
        .app_class(control_class)
        .h(px(22.))
        .px(px(8.))
        .rounded(px(4.))
        .accessibility_label(label)
        .selected(selected)
        .bg(move || {
            if selected() {
                theme::raised()
            } else {
                nsh_core::color::rgba(0).into()
            }
        })
        .text_color(move || {
            if selected() {
                theme::text()
            } else {
                theme::muted()
            }
        })
        .on_press(press)
        .child(control_content(0.).child(text(value).typeset(TextStyle::Caption)))
}

/// A toolbar command's icon, by its label and current value.
fn glyph(label: &str, value: &str) -> &'static str {
    match label {
        "Export retained logs" => "download",
        "Show original log target" => "info",
        "Expand or collapse logs" => "maximize-2",
        "Older retained logs" => "arrow-left",
        "Newer retained logs" => "arrow-right",
        "Pause or follow logs" if matches!(value, "Resume live" | "Jump to end" | "Live tail") => {
            "play"
        }
        "Pause or follow logs" => "pause",
        "Wrap logs" => "wrap-text",
        "Stop log stream" => "square",
        "Resume log stream" | "Load live log tail" => "play",
        "Jump to loaded log time" | "Load logs from exact time" => "clock",
        "Show logs around first match" => "logs",
        _ => "sliders-horizontal",
    }
}

fn action(
    label: impl IntoReactive<SharedString>,
    value: impl IntoReactive<SharedString>,
    press: impl Fn() + 'static,
) -> ButtonElement {
    let label = label.into_reactive();
    let value = value.into_reactive();
    // Read without subscribing the caller: a bound label is never icon-only.
    let icon_only = matches!(
        &label,
        nsh_core::element::Reactive::Static(label) if matches!(label.as_str(),
        "Show original log target"
            | "Expand or collapse logs"
            | "Older retained logs"
            | "Newer retained logs")
    );
    let glyph_value = value.clone();
    let glyph_label = label.clone();
    let tooltip_label = label.clone();
    button()
        .app_class(control_class)
        .h(px(26.))
        .px(px(if icon_only { 6. } else { 8. }))
        .rounded(px(5.))
        .border_1()
        .border_color(theme::border)
        .bg(theme::background)
        .flex_shrink_0()
        .accessibility_label(move || label.get())
        .on_press(press)
        .child(
            control_content(6.)
                .tooltip(nsh_base::tooltip().app_class("bg-popover text-foreground border border-line rounded px-2 py-1 shadow-lg").child(text(move || tooltip_label.get()).typeset(TextStyle::Caption)))
                .child(dynamic(move || icon(glyph(&glyph_label.get(), &glyph_value.get())).size(px(14.))))
                .child(when(
                    move || !icon_only,
                    move || {
                        let value = value.clone();
                        text(move || value.get())
                            .typeset(TextStyle::Caption)
                            .text_color(theme::text)
                    },
                )),
        )
}

pub fn header(c: State) -> impl IntoElement {
    let target_open = signal(false);
    effect(move || {
        if !c.logs_open.get()
            || c.settings_open.get()
            || c.edit.open.get()
            || c.overview_open.get()
            || c.generic_route.get()
            || c.connections_open.get()
            || c.detail_full.get()
        {
            target_open.set(false);
        }
    });
    view()
        .label("Log header")
        .h(px(34.))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .px(px(12.))
        .border_b_1()
        .border_color(theme::border)
        .child(icon("logs"))
        .child(
            text(move || {
                let kind = c.log_kind.get();
                c.session_target.with(|p| {
                    p.as_ref().map_or_else(
                        || format!("Logs · {}", c.session.get()),
                        |p| {
                            if kind.is_empty() {
                                format!("Logs · {} / {}", p.namespace, p.name)
                            } else {
                                format!("Logs · {} / {kind} {}", p.namespace, p.name)
                            }
                        },
                    )
                })
            })
            .test_id("Log title")
            .typeset(TextStyle::Label)
            .flex_1()
            .min_w(px(0.))
            .truncate(),
        )
        .child(
            popover()
                .open(move || Some(target_open.get()))
                .on_open_change(move |event: &PopoverEvent| {
                    if let PopoverEvent::OpenChange(open, _) = event {
                        target_open.set(*open);
                    }
                })
                .popup_style(popup_style)
                .trigger(action("Show original log target", "Target", || {}))
                .child(
                    view()
                        .w(px(420.))
                        .p(px(12.))
                        .gap(px(6.))
                        .label("Original log target")
                        .child(caption(move || {
                            if c.log_live.get() {
                                format!(
                                    "{} · {}",
                                    c.log_origin_name.get(),
                                    c.log_view.with(|v| v.context.clone())
                                )
                            } else {
                                "Generated sample stream · fixture-sg-01".into()
                            }
                        }))
                        .child(dynamic(move || {
                            c.log_view.with(|v| {
                                (v.sources.len() > 1).then(|| caption(v.ordering.clone()))
                            })
                        }))
                        .child(
                            text(move || {
                                c.session_target.with(|p| {
                                    p.as_ref().map_or_else(String::new, |p| {
                                        format!("{} / {} · UID {}", p.namespace, p.name, p.uid)
                                    })
                                })
                            })
                            .typeset(TextStyle::Caption)
                            .selectable(true),
                        ),
                ),
        )
        .child(
            action(
                "Export retained logs",
                move || {
                    if c.export_busy.get() {
                        "Exporting…"
                    } else {
                        "Export"
                    }
                },
                move || c.export_logs(),
            )
            .h(px(26.))
            .disabled(c.export_busy),
        )
        .child(divider())
        .child(
            action(
                "Expand or collapse logs",
                move || {
                    if c.logs_expanded.get() {
                        "Collapse"
                    } else {
                        "Expand"
                    }
                },
                move || {
                    c.logs_expanded.set(!c.logs_expanded.get());
                    c.blur_table();
                },
            )
            .selected(c.logs_expanded)
            .h(px(26.)),
        )
        .child(divider())
        .child(
            // Stop while ingesting; Resume once a live session stopped, ended
            // or failed and can continue on its original connection.
            action(
                move || {
                    if resumable(c) {
                        "Resume log stream"
                    } else {
                        "Stop log stream"
                    }
                },
                move || if resumable(c) { "Resume" } else { "Stop" },
                move || {
                    if !c.log_live.get() {
                        c.service.with(|s| s.change(|r| r.log_stopped = true));
                    } else if resumable(c) {
                        c.kube_service
                            .with(|s| s.log_action(crate::live::LogAction::Resume));
                    } else {
                        c.kube_service
                            .with(|s| s.log_action(crate::live::LogAction::Stop));
                    }
                },
            )
            .disabled(move || c.log_live.get() && c.log_view.with(|v| !v.stoppable && !v.resumable))
            .h(px(26.)),
        )
        .child(quiet_button("Close logs", "x", move || {
            c.close_shown_logs()
        }))
}

/// A thin rule between toolbar clusters.
fn divider() -> impl IntoElement {
    view()
        .w(px(1.))
        .h(px(16.))
        .mx(px(4.))
        .flex_shrink_0()
        .bg(theme::border)
}

/// Whether the shown live session can continue in place.
fn resumable(c: State) -> bool {
    c.log_live.get() && c.log_view.with(|v| v.resumable)
}

/// Whether the live source has no more lines to deliver, so following has
/// nothing to follow.
fn stream_finished(c: State) -> bool {
    c.log_live.get()
        && c.log_view.with(|v| {
            v.status.starts_with("End of available stream") || v.status.starts_with("Stopped")
        })
}

pub fn search(
    c: State,
    reset: impl Fn() + Copy + 'static,
    options: impl Fn() + Copy + 'static,
    editing: Signal<bool>,
    composing: Signal<bool>,
    controls: SourceDisplay,
) -> impl IntoElement {
    view()
        .label("Log search tools")
        .h(px(34.))
        .flex_shrink_0()
        .px(px(12.))
        .flex_row()
        .items_center()
        .gap(px(6.))
        .child(dynamic(move || {
            c.log_live.get().then(|| {
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .flex_shrink_0()
                    .child(source_tools(c, controls, reset, options))
                    .child(divider())
            })
        }))
        .child(
            view()
                .label("Log find field")
                .max_w(px(340.))
                .flex_row()
                .items_center()
                .gap(px(6.))
                .flex_1()
                .h(px(26.))
                .px(px(8.))
                // The reader is an inset card (16pt narrower), so
                // the find field yields first at compact widths, down to
                // room for its placeholder beside Regex.
                .min_w(px(160.))
                .rounded(px(6.))
                .border_1()
                .border_color(theme::border)
                .bg(theme::background)
                .text_color(theme::muted)
                .child(icon("search").w(px(13.)).h(px(13.)))
                .child(
                    input()
                        .flex_1()
                        .min_w(px(0.))
                        .h(px(24.))
                        .typeset(TextStyle::Caption)
                        .placeholder("Find in logs")
                        .label("Find in logs")
                        .element_ref(&c.log_search_ref)
                        .on_focus(move || {
                            editing.set(true);
                            c.blur_table();
                        })
                        .on_blur(move || editing.set(false))
                        .on_composition_change(move |value: &Composition| {
                            composing.set(value.composing)
                        })
                        .value(c.log_search)
                        .on_change(move |value: &str| {
                            reset();
                            c.log_search
                                .set(kithscope_core::log_session::bounded_query(value).to_owned());
                            c.service
                                .with(|s| s.change(|r| r.log_search = c.log_search.get()));
                            options();
                        }),
                )
                .child(dynamic(move || {
                    c.log_live.get().then(|| {
                        button()
                            .app_class(control_class)
                            .h(px(24.))
                            .px(px(6.))
                            .accessibility_label("Regex")
                            .selected(controls.regex)
                            .on_press(move || {
                                reset();
                                controls.regex.set(!controls.regex.get());
                                options();
                            })
                            .child(
                                control_content(0.).child(text("Regex").typeset(TextStyle::Meta)),
                            )
                    })
                })),
        )
        .child(view().flex_1().min_w(px(0.)))
        .child(dynamic(move || {
            c.log_live
                .get()
                .then(|| level_tools(c, controls.severity, reset, options))
        }))
        .child(dynamic(move || {
            (c.log_live.get()
                && (!c.log_search.get().is_empty()
                    || controls.severity.get() != SeverityFilter::All))
                .then(|| {
                    action("Show logs around first match", "Context", move || {
                        reset();
                        c.log_follow.set(false);
                        c.log_search.set(String::new());
                        controls.regex.set(false);
                        controls.severity.set(SeverityFilter::All);
                        c.kube_service
                            .with(|s| s.log_action(crate::live::LogAction::Context));
                    })
                })
        }))
        .child(dynamic(move || {
            (!c.log_live.get()).then(|| {
                action("Wrap logs", "Wrap", move || {
                    c.log_wrap.set(!c.log_wrap.get())
                })
                .selected(c.log_wrap)
            })
        }))
        .child(dynamic(move || {
            c.log_live.get().then(|| time_tools(c, reset, options))
        }))
        .child(dynamic(move || {
            c.log_live
                .get()
                .then(|| display_tools(c, controls, reset, options))
        }))
        .child(
            action(
                "Pause or follow logs",
                move || {
                    if c.log_live.get()
                        && c.log_view
                            .with(|v| !matches!(v.window, kithscope_kube::LogWindow::Live))
                    {
                        return "Live tail";
                    }
                    // A finished stream has nothing to follow: say where the
                    // reader is rather than offering to pause.
                    match (stream_finished(c), c.log_follow.get()) {
                        (true, true) => "At end of stream",
                        (true, false) => "Jump to end",
                        (false, true) => "Pause",
                        (false, false) => "Resume live",
                    }
                },
                move || {
                    if c.log_live.get()
                        && c.log_view
                            .with(|v| !matches!(v.window, kithscope_kube::LogWindow::Live))
                    {
                        if c.kube_service
                            .with(|s| s.load_log_window(kithscope_kube::LogWindow::Live))
                            .is_ok()
                        {
                            reset();
                            c.log_follow.set(true);
                            options();
                        }
                        return;
                    }
                    if !c.log_follow.get() {
                        reset();
                    }
                    c.log_follow.set(!c.log_follow.get());
                    c.service
                        .with(|s| s.change(|r| r.log_paused = !c.log_follow.get()));
                    c.kube_service
                        .with(|s| s.log_action(crate::live::LogAction::Follow(c.log_follow.get())));
                },
            )
            .selected(c.log_follow)
            // A finished stream's state reads as status, not a pressed button.
            .app_class(move || {
                if stream_finished(c) {
                    let class = control_class().to_string();
                    let plain: Vec<&str> = class
                        .split(' ')
                        .filter(|part| !part.starts_with("selected:"))
                        .collect();
                    SharedString::from(plain.join(" "))
                } else {
                    control_class()
                }
            }),
        )
}

#[derive(Clone, Copy)]
pub struct SourceDisplay {
    pub regex: Signal<bool>,
    pub severity: Signal<SeverityFilter>,
    pub timestamps: Signal<TimestampDisplay>,
    pub timeline: Signal<bool>,
    pub structured: Signal<bool>,
    pub aggregation: Signal<Vec<String>>,
    pub aggregation_open: Signal<bool>,
    pub container_open: Signal<bool>,
    /// A workload session's last published Pods; kept across a generation's
    /// first empty view so the toolbar never blanks.
    pub workload: Signal<Option<std::sync::Arc<crate::workload_logs::WorkloadView>>>,
    pub sources_open: Signal<bool>,
}

fn level_title(value: SeverityFilter) -> &'static str {
    match value {
        SeverityFilter::All => "All levels",
        SeverityFilter::Unknown => "Unknown",
        SeverityFilter::AtLeast(_) => "Warn & error",
        SeverityFilter::Only(level) => match level {
            Severity::Trace => "Trace",
            Severity::Debug => "Debug",
            Severity::Info => "Info",
            Severity::Warn => "Warn",
            Severity::Error => "Error",
            Severity::Fatal => "Fatal",
        },
    }
}

fn level_tools(
    c: State,
    value: Signal<SeverityFilter>,
    reset: impl Fn() + Copy + 'static,
    options: impl Fn() + Copy + 'static,
) -> impl IntoElement {
    let open = signal(false);
    effect(move || {
        if !c.logs_open.get()
            || c.settings_open.get()
            || c.connections_open.get()
            || c.overview_open.get()
            || c.generic_route.get()
            || c.detail_full.get()
            || c.edit.open.get()
        {
            open.set(false);
        }
    });
    popover()
        .open(move || Some(open.get()))
        .on_open_change(move |event: &PopoverEvent| {
            if let PopoverEvent::OpenChange(next, _) = event {
                open.set(*next);
            }
        })
        .popup_style(popup_style)
        .trigger(
            button()
                .app_class(control_class)
                .h(px(26.))
                .px(px(6.))
                .flex_shrink_0()
                .accessibility_label("Log level filter")
                .selected(open)
                .child(
                    control_content(4.)
                        .child(icon("list-filter").size(px(14.)))
                        .child(text(move || level_title(value.get())).typeset(TextStyle::Caption))
                        .child(icon("chevron-down").size(px(10.))),
                ),
        )
        .child(
            view()
                .label("Log level choices")
                .w(px(170.))
                .p(px(4.))
                .child(
                    [
                        SeverityFilter::All,
                        SeverityFilter::AtLeast(Severity::Warn),
                        SeverityFilter::Only(Severity::Trace),
                        SeverityFilter::Only(Severity::Debug),
                        SeverityFilter::Only(Severity::Info),
                        SeverityFilter::Only(Severity::Warn),
                        SeverityFilter::Only(Severity::Error),
                        SeverityFilter::Only(Severity::Fatal),
                        SeverityFilter::Unknown,
                    ]
                    .into_iter()
                    .map(move |level| {
                        button()
                            .app_class(control_class)
                            .h(px(28.))
                            .px(px(8.))
                            .accessibility_label(format!("Filter logs: {}", level_title(level)))
                            .selected(move || value.get() == level)
                            .on_press(move || {
                                reset();
                                value.set(level);
                                options();
                                open.set(false);
                            })
                            .child(
                                navigation_content(6.)
                                    .child(view().size(px(14.)).child(dynamic(move || {
                                        (value.get() == level).then(|| icon("check").size(px(14.)))
                                    })))
                                    .child(text(level_title(level)).typeset(TextStyle::Caption)),
                            )
                    })
                    .collect::<Vec<_>>(),
                ),
        )
}

fn time_title(window: &kithscope_kube::LogWindow) -> String {
    use kithscope_kube::LogWindow;
    match window {
        LogWindow::Live | LogWindow::LiveFrom(_) | LogWindow::ResumeFrom(_) => "Live".into(),
        LogWindow::Recent(seconds) if *seconds < 3600 => format!("{}m", seconds / 60),
        LogWindow::Recent(seconds) => format!("{}h", seconds / 3600),
        LogWindow::Since(_) => "From time".into(),
    }
}

fn time_tools(
    c: State,
    reset: impl Fn() + Copy + 'static,
    options: impl Fn() + Copy + 'static,
) -> impl IntoElement {
    use kithscope_core::log_format::{current_time_input, parse_time_input};
    use kithscope_kube::LogWindow;
    let open = signal(false);
    let local = signal(true);
    let entry = signal(current_time_input(true));
    let error = signal(String::new());
    let jump = move || match parse_time_input(&entry.get(), local.get()) {
        Ok(stamp) => {
            reset();
            c.log_follow.set(false);
            c.kube_service
                .with(|s| s.log_action(crate::live::LogAction::JumpToTime(stamp)));
            error.set(String::new());
            open.set(false);
        }
        Err(message) => error.set(message),
    };
    let load = move |window: LogWindow| {
        let live = matches!(window, LogWindow::Live);
        match c.kube_service.with(|s| s.load_log_window(window)) {
            Ok(()) => {
                reset();
                c.log_follow.set(live);
                options();
                error.set(String::new());
                open.set(false);
            }
            Err(message) => error.set(message),
        }
    };
    effect(move || {
        if !c.logs_open.get()
            || c.settings_open.get()
            || c.connections_open.get()
            || c.overview_open.get()
            || c.generic_route.get()
            || c.detail_full.get()
            || c.edit.open.get()
        {
            open.set(false);
        }
    });
    popover()
        .open(move || Some(open.get()))
        .on_open_change(move |event: &PopoverEvent| {
            if let PopoverEvent::OpenChange(value, _) = event {
                open.set(*value);
            }
        })
        .popup_style(popup_style)
        .trigger(
            button()
                .app_class(control_class)
                .h(px(26.))
                .px(px(6.))
                .flex_shrink_0()
                .selected(open)
                .accessibility_label("Log time navigation")
                .child(
                    control_content(4.)
                        .child(icon("clock").size(px(14.)))
                        .child(
                            text(move || c.log_view.with(|v| time_title(&v.window)))
                                .typeset(TextStyle::Caption),
                        )
                        .child(icon("chevron-down").size(px(10.))),
                ),
        )
        .child(
            view()
                .label("Log time controls")
                .w(px(350.))
                .p(px(12.))
                .gap(px(8.))
                .child(action("Load live log tail", "Live tail", move || {
                    load(LogWindow::Live)
                }))
                .child(caption(move || {
                    c.log_view.with(|v| {
                        match (
                            v.timeline.first.and_then(|t| t.timestamp()),
                            v.timeline.last.and_then(|t| t.timestamp()),
                        ) {
                            (Some(first), Some(last)) => format!(
                                "Loaded {} — {} UTC",
                                kithscope_core::log_format::display_timestamp(
                                    &first,
                                    TimestampDisplay::Utc
                                ),
                                kithscope_core::log_format::display_timestamp(
                                    &last,
                                    TimestampDisplay::Utc
                                )
                            ),
                            _ => "No timestamped logs loaded".into(),
                        }
                    })
                }))
                .child(caption("Load recent history"))
                .child(
                    view().flex_row().gap(px(4.)).child(
                        [
                            (300, "5m"),
                            (600, "10m"),
                            (1800, "30m"),
                            (3600, "1h"),
                            (21600, "6h"),
                            (86400, "24h"),
                        ]
                        .into_iter()
                        .map(move |(seconds, label)| {
                            button()
                                .app_class(control_class)
                                .h(px(28.))
                                .flex_1()
                                .accessibility_label(format!("Load last {label} of logs"))
                                .selected(move || {
                                    c.log_view.with(|v| v.window == LogWindow::Recent(seconds))
                                })
                                .on_press(move || load(LogWindow::Recent(seconds)))
                                .child(
                                    control_content(0.)
                                        .child(text(label).typeset(TextStyle::Caption)),
                                )
                        })
                        .collect::<Vec<_>>(),
                    ),
                )
                .child(caption("Exact date and time").pt(px(4.)))
                .child(
                    view()
                        .flex_row()
                        .gap(px(4.))
                        .child(segment(
                            "Interpret log time as local",
                            "Local",
                            move || local.get(),
                            move || local.set(true),
                        ))
                        .child(segment(
                            "Interpret log time as UTC",
                            "UTC",
                            move || !local.get(),
                            move || local.set(false),
                        )),
                )
                .child(
                    input()
                        .h(px(30.))
                        .px(px(8.))
                        .rounded(px(5.))
                        .border_1()
                        .border_color(theme::border)
                        .bg(theme::background)
                        .text_color(theme::text)
                        .typeset(TextStyle::Caption)
                        .label("Exact log date and time")
                        .placeholder("YYYY-MM-DD HH:MM:SS")
                        .value(entry)
                        .on_change(move |value: &str| {
                            entry.set(value.chars().take(40).collect());
                            error.set(String::new());
                        })
                        .on_submit(move |_: &str| jump()),
                )
                .child(
                    view()
                        .flex_row()
                        .gap(px(6.))
                        .child(action(
                            "Jump to loaded log time",
                            "Jump in loaded logs",
                            jump,
                        ))
                        .child(action(
                            "Load logs from exact time",
                            "Load from time",
                            move || match parse_time_input(&entry.get(), local.get()) {
                                Ok(stamp) => load(LogWindow::Since(stamp.raw)),
                                Err(message) => error.set(message),
                            },
                        )),
                )
                .child(dynamic(move || {
                    (!error.get().is_empty())
                        .then(|| caption(move || error.get()).text_color(theme::warning))
                })),
        )
}

pub fn timeline(
    c: State,
    show: Signal<bool>,
    timestamps: Signal<TimestampDisplay>,
    reset: impl Fn() + Copy + 'static,
) -> impl IntoElement {
    dynamic(move || {
        if !c.log_live.get() || !show.get() {
            return None;
        }
        let summary = c.log_view.with(|v| v.timeline);
        let mode = if timestamps.get() == TimestampDisplay::Utc {
            TimestampDisplay::Utc
        } else {
            TimestampDisplay::Local
        };
        let stamp = move |instant: kithscope_core::log_session::LogInstant| {
            instant
                .timestamp()
                .map(|t| kithscope_core::log_format::display_timestamp(&t, mode))
                .unwrap_or_default()
        };
        let maximum = summary.counts.iter().copied().max().unwrap_or(0).max(1);
        let title = match (summary.first, summary.last) {
            (Some(first), Some(last)) => format!(
                "Loaded {} — {} · {} · {} matching lines{}",
                stamp(first),
                stamp(last),
                if mode == TimestampDisplay::Utc {
                    "UTC"
                } else {
                    "Local"
                },
                summary.timestamped,
                if summary.unknown > 0 {
                    format!(" · {} without timestamps", summary.unknown)
                } else {
                    String::new()
                }
            ),
            _ => format!(
                "Loaded logs: no matching timestamped lines · {} without timestamps",
                summary.unknown
            ),
        };
        Some(view().label("Loaded log timeline").flex_shrink_0().px(px(12.)).pb(px(4.)).gap(px(3.))
            .child(caption(title).typeset(TextStyle::Meta))
            .child(when(move || summary.timestamped > 0, move || {
                view().flex_row().items_end().h(px(26.)).gap(px(2.)).child(summary.counts.into_iter().enumerate().map(move |(index, count)| {
                    let instant = summary.bin_start(index);
                    let label = format!("{}: {count} loaded matching lines; jump to time", instant.map(stamp).unwrap_or_default());
                    button().app_class(move || SharedString::from(control_class().as_str().replace("items-center", "items-end"))).flex_1().min_w(px(0.)).h(px(26.)).accessibility_label(label.clone())
                        .disabled(count == 0).on_press(move || {
                            if let Some(timestamp) = instant.and_then(|at|at.timestamp()) {
                                reset(); c.log_follow.set(false); c.kube_service.with(|s|s.log_action(crate::live::LogAction::JumpToTime(timestamp)));
                            }
                        })
                        .child(view().w_full().h(px(if count==0 {0.} else {2. + 22. * count as f32 / maximum as f32})).bg(theme::muted)
                            .tooltip(nsh_base::tooltip().app_class("bg-popover text-foreground border border-line rounded px-2 py-1").child(text(label).typeset(TextStyle::Caption))))
                }).collect::<Vec<_>>())
            })))
    })
}

/// Source cluster: original container, instance and aggregation.
pub fn source_tools(
    c: State,
    controls: SourceDisplay,
    reset: impl Fn() + Copy + 'static,
    options: impl Fn() + Copy + 'static,
) -> impl IntoElement {
    let SourceDisplay {
        aggregation,
        aggregation_open,
        container_open,
        ..
    } = controls;
    view()
        .label("Log source tools")
        .flex_row()
        .items_center()
        .gap(px(6.))
        .flex_shrink_0()
        .child(dynamic(move || {
            (!c.log_kind.get().is_empty()).then(|| workload_sources(c, controls))
        }))
        .child(dynamic(move || {
            c.log_kind.get().is_empty().then(|| {
                popover()
                    .open(move || Some(container_open.get()))
                    .on_open_change(move |event: &PopoverEvent| {
                        if let PopoverEvent::OpenChange(open, _) = event {
                            container_open.set(*open);
                        }
                    })
                    .popup_style(popup_style)
                    .popup_class(popup_motion_class)
                    .popup_starting_class(crate::presentation::popup_entrance_class)
                    .popup_ending_class(crate::presentation::popup_exit_class)
                    .trigger(
                        button()
                            .app_class(control_class)
                            .h(px(28.))
                            .disabled(move || c.log_containers.with(Vec::len) < 2)
                            // Size to the original container name; only a
                            // name beyond 220pt is truncated (bounded data).
                            .min_w(px(96.))
                            .max_w(px(220.))
                            .px(px(8.))
                            .accessibility_label("Log container")
                            .child(
                                navigation_content(6.)
                                    .child(
                                        text(move || {
                                            let sources =
                                                c.log_view.with(|view| view.sources.len());
                                            if c.log_live.get() && sources > 1 {
                                                format!("{sources} containers")
                                            } else {
                                                c.log_container.get()
                                            }
                                        })
                                        .typeset(TextStyle::Caption)
                                        .min_w(px(0.))
                                        .flex_shrink(1.)
                                        .truncate(),
                                    )
                                    // Keeps the chevron on the trailing edge.
                                    .child(view().flex_1())
                                    .child(dynamic(move || {
                                        (c.log_containers.with(Vec::len) > 1)
                                            .then(|| icon("chevron-down"))
                                    })),
                            ),
                    )
                    .child(
                        scroll()
                            .label("Log container choices scroll")
                            .w(px(320.))
                            .h(move || {
                                px((c.log_containers.with(Vec::len) as f32 * 26. + 16.)
                                    .clamp(42., 240.))
                            })
                            .child(dynamic(move || {
                                view()
                                    .flex_shrink_0()
                                    .p(px(8.))
                                    .label("Log container choices")
                                    .child(
                                        c.log_containers
                                            .get()
                                            .into_iter()
                                            .map(move |container| {
                                                let title = container.clone();
                                                let current = container.clone();
                                                let display = container.clone();
                                                button()
                                                    .app_class(control_class)
                                                    .h(px(26.))
                                                    .flex_shrink_0()
                                                    .px(px(8.))
                                                    .accessibility_label(format!(
                                                        "Use log container {container}"
                                                    ))
                                                    .selected(move || {
                                                        c.log_container.get() == current
                                                            && (!c.log_live.get()
                                                                || c.log_view.with(|view| {
                                                                    view.sources.len() < 2
                                                                }))
                                                    })
                                                    .on_press(move || {
                                                        c.log_container.set(container.clone());
                                                        c.change_log_source();
                                                        options();
                                                        container_open.set(false);
                                                    })
                                                    .child(
                                                        navigation_content(8.)
                                                            .child(view().size(px(14.)).child(
                                                                dynamic(move || {
                                                                    (c.log_container.get() == title
                                                                        && (!c.log_live.get()
                                                                            || c.log_view.with(
                                                                                |view| {
                                                                                    view.sources
                                                                                        .len()
                                                                                        < 2
                                                                                },
                                                                            )))
                                                                    .then(|| {
                                                                        icon("check").size(px(14.))
                                                                    })
                                                                }),
                                                            ))
                                                            .child(
                                                                text(display)
                                                                    .typeset(TextStyle::Caption)
                                                                    .flex_1()
                                                                    .min_w(px(0.))
                                                                    .truncate(),
                                                            ),
                                                    )
                                            })
                                            .collect::<Vec<_>>(),
                                    )
                            })),
                    )
            })
        }))
        // Current and Previous are one switch that always shows which
        // instance the reader follows.
        .child(
            view()
                .flex_row()
                .items_center()
                .h(px(26.))
                .p(px(2.))
                .rounded(px(5.))
                .bg(theme::surface)
                .flex_shrink_0()
                .child(segment(
                    "Current container logs",
                    "Current",
                    move || !c.log_previous.get(),
                    move || {
                        if c.log_previous.get() {
                            c.log_previous.set(false);
                            c.change_log_source();
                            options();
                        }
                    },
                ))
                .child(segment(
                    "Previous container logs",
                    "Previous",
                    move || c.log_previous.get(),
                    move || {
                        if !c.log_previous.get() {
                            c.log_previous.set(true);
                            c.change_log_source();
                            options();
                        }
                    },
                )),
        )
        .child(dynamic(move || {
            let workload = controls.workload.get()?;
            let uid = workload.only.clone()?;
            let pod = workload.pods.iter().find(|p| p.uid == uid)?.clone();
            Some(only_chip(c, pod))
        }))
        .child(dynamic(move || {
            let workload = controls.workload.get()?;
            let present = workload.pods.iter().filter(|p| p.present).count();
            let total = workload.total.max(present);
            (total > crate::workload_logs::MAX_STREAMED).then(|| {
                view()
                    .label("Streamed Pods")
                    .flex_row()
                    .items_center()
                    .gap(px(5.))
                    .flex_shrink_0()
                    .text_color(theme::warning)
                    .child(icon("triangle-alert").size(px(13.)))
                    .child(
                        text(format!("{} of {total} Pods", workload.streamed))
                            .typeset(TextStyle::Caption)
                            .text_color(theme::warning),
                    )
            })
        }))
        .child(dynamic(move || {
            (c.log_containers.with(Vec::len) > 1).then(|| {
                popover()
                    .open(move || Some(aggregation_open.get()))
                    .on_open_change(move |event: &PopoverEvent| {
                        if let PopoverEvent::OpenChange(open, _) = event {
                            aggregation_open.set(*open);
                        }
                    })
                    .popup_style(popup_style)
                    .popup_class(popup_motion_class)
                    .popup_starting_class(crate::presentation::popup_entrance_class)
                    .popup_ending_class(crate::presentation::popup_exit_class)
                    .trigger(menu_action(
                        "Select containers to aggregate",
                        "Combine logs",
                    ))
                    .child(
                        view()
                            .w(px(280.))
                            .p(px(10.))
                            .gap(px(6.))
                            .label("Aggregate container choices")
                            .child(text("Combine container logs").typeset(TextStyle::Section))
                            .child(caption("Choose 2–8 containers from this Pod."))
                            .child(
                                scroll()
                                    .label("Aggregate container choices scroll")
                                    .h(move || {
                                        px((c.log_containers.with(Vec::len) as f32 * 36. - 4.)
                                            .clamp(28., 224.))
                                    })
                                    .child(dynamic(move || {
                                        view().flex_shrink_0().gap(px(4.)).child(
                                            c.log_containers
                                                .get()
                                                .into_iter()
                                                .map(move |container| {
                                                    let title = container.clone();
                                                    let selected = container.clone();
                                                    let marked = container.clone();
                                                    checkbox()
                                                        .app_class(control_class)
                                                        .h(px(32.))
                                                        .flex_shrink_0()
                                                        .px(px(8.))
                                                        .gap(px(8.))
                                                        .accessibility_label(format!(
                                                            "Aggregate container {container}"
                                                        ))
                                                        .checked(move || {
                                                            aggregation
                                                                .with(|a| a.contains(&selected))
                                                        })
                                                        .indicator_style(|s| {
                                                            s.size(px(14.))
                                                                .items_center()
                                                                .justify_center()
                                                                .border_1()
                                                                .border_color(theme::input)
                                                                .rounded(px(3.))
                                                        })
                                                        .indicator(dynamic(move || {
                                                            aggregation
                                                                .with(|a| a.contains(&marked))
                                                                .then(|| {
                                                                    icon("check").size(px(12.))
                                                                })
                                                        }))
                                                        .on_change(move |checked: &bool| {
                                                            aggregation.update(|a| {
                                                                if !checked {
                                                                    a.retain(|name| {
                                                                        name != &container
                                                                    });
                                                                } else if a.len() < 8
                                                                    && !a.contains(&container)
                                                                {
                                                                    a.push(container.clone());
                                                                }
                                                            });
                                                        })
                                                        .child(
                                                            text(title)
                                                                .typeset(TextStyle::Caption)
                                                                .flex_1()
                                                                .min_w(px(0.))
                                                                .truncate(),
                                                        )
                                                })
                                                .collect::<Vec<_>>(),
                                        )
                                    })),
                            )
                            .child(
                                action("Show combined logs", "Show combined logs", move || match c
                                    .kube_service
                                    .with(|s| s.change_log_aggregation(aggregation.get()))
                                {
                                    Ok(()) => {
                                        reset();
                                        c.log_follow.set(c.kube_service.with(|s| {
                                            matches!(
                                                s.log_view().window,
                                                kithscope_kube::LogWindow::Live
                                            )
                                        }));
                                        options();
                                        aggregation_open.set(false);
                                    }
                                    Err(error) => c.export_status.set(error),
                                })
                                .h(px(32.))
                                .app_class(primary_control_class)
                                .disabled(move || aggregation.with(|a| a.len() < 2)),
                            ),
                    )
            })
        }))
}

/// One compact presentation choice, with real checkbox semantics and a stable label lane.
fn display_choice(
    label: &'static str,
    title: &'static str,
    checked: Signal<bool>,
    change: impl Fn() + 'static,
) -> impl IntoElement {
    checkbox()
        .app_class(move || {
            SharedString::from(
                control_class()
                    .as_str()
                    .replace("justify-center", "justify-start"),
            )
        })
        .h(px(30.))
        .px(px(8.))
        .gap(px(8.))
        .accessibility_label(label)
        .checked(checked)
        .indicator_style(|s| {
            s.size(px(14.))
                .items_center()
                .justify_center()
                .border_1()
                .border_color(theme::input)
                .rounded(px(3.))
        })
        .indicator(dynamic(move || {
            checked.get().then(|| icon("check").size(px(12.)))
        }))
        .on_change(move |_: &bool| change())
        .child(text(title).typeset(TextStyle::Caption))
}

/// Display contains presentation only; query mode and level filtering stay by the query.
pub fn display_tools(
    c: State,
    controls: SourceDisplay,
    reset: impl Fn() + Copy + 'static,
    options: impl Fn() + Copy + 'static,
) -> impl IntoElement {
    let display_open = signal(false);
    effect(move || {
        if !c.logs_open.get()
            || c.settings_open.get()
            || c.edit.open.get()
            || c.overview_open.get()
            || c.generic_route.get()
            || c.connections_open.get()
            || c.detail_full.get()
        {
            display_open.set(false);
        }
    });
    popover()
        .open(move || Some(display_open.get()))
        .on_open_change(move |event: &PopoverEvent| {
            if let PopoverEvent::OpenChange(open, _) = event {
                display_open.set(*open);
            }
        })
        .popup_style(popup_style)
        .trigger(menu_action("Log display options", "Display").selected(display_open))
        .child(
            view()
                .label("Log display tools")
                .w(px(220.))
                .p(px(4.))
                .gap(px(2.))
                .child(display_choice(
                    "Wrap logs",
                    "Wrap lines",
                    c.log_wrap,
                    move || {
                        c.log_wrap.set(!c.log_wrap.get());
                    },
                ))
                .child(display_choice(
                    "Log timeline",
                    "Timeline",
                    controls.timeline,
                    move || {
                        controls.timeline.set(!controls.timeline.get());
                        if controls.timeline.get() && !c.logs_expanded.get() {
                            c.log_height.set(c.log_height.get().max(360.));
                        }
                    },
                ))
                .child(caption("Format").px(px(8.)).pt(px(8.)))
                .child(
                    view()
                        .flex_row()
                        .h(px(28.))
                        .gap(px(2.))
                        .px(px(4.))
                        .child(segment(
                            "Structured log format",
                            "Structured",
                            move || controls.structured.get(),
                            move || {
                                reset();
                                controls.structured.set(true);
                                options();
                            },
                        ))
                        .child(segment(
                            "Raw log format",
                            "Raw",
                            move || !controls.structured.get(),
                            move || {
                                reset();
                                controls.structured.set(false);
                                options();
                            },
                        )),
                )
                .child(caption("Timestamp").px(px(8.)).pt(px(8.)))
                .child(
                    view().flex_row().h(px(28.)).gap(px(2.)).px(px(4.)).child(
                        [
                            ("Hide log timestamps", "Off", TimestampDisplay::Hidden),
                            ("UTC log timestamps", "UTC", TimestampDisplay::Utc),
                            ("Local log timestamps", "Local", TimestampDisplay::Local),
                        ]
                        .into_iter()
                        .map(move |(label, title, mode)| {
                            segment(
                                label,
                                title,
                                move || controls.timestamps.get() == mode,
                                move || {
                                    reset();
                                    controls.timestamps.set(mode);
                                    options();
                                },
                            )
                        })
                        .collect::<Vec<_>>(),
                    ),
                ),
        )
}

/// Paging is application chrome, never part of selectable/copyable log content.
pub fn paging(
    c: State,
    severity: Signal<SeverityFilter>,
    options: impl Fn() + Copy + 'static,
    reset: impl Fn() + Copy + 'static,
    selected: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    view()
        .label("Log history navigation")
        .h(px(30.))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .px(px(12.))
        .border_t_1()
        .border_color(theme::line)
        .child(
            caption(move || {
                c.log_view.with(|v| match (v.first_id, v.last_id) {
                    _ if selected() => {
                        format!("{} · Selection paused · {} loaded", v.status, v.lines)
                    }
                    (Some(first), Some(last)) => format!(
                        "{} · Lines {first}–{last} · {} loaded{}{}",
                        v.status,
                        v.lines,
                        if v.unread > 0 {
                            format!(" · {} unread", v.unread)
                        } else {
                            String::new()
                        },
                        if selected() {
                            " · selection paused"
                        } else {
                            ""
                        }
                    ),
                    _ if v.lines > 0 && v.severity != SeverityFilter::All => format!(
                        "{} · {} loaded · 0 match {}",
                        v.status,
                        v.lines,
                        level_title(v.severity)
                    ),
                    _ if !c.log_search.get().is_empty() => {
                        format!("{} · {} loaded · No matching logs", v.status, v.lines)
                    }
                    _ => format!("{} · No log lines", v.status),
                })
            })
            .flex_1()
            .min_w(px(0.))
            .truncate(),
        )
        .child(dynamic(move || {
            c.log_view
                .with(|v| {
                    v.lines > 0
                        && v.first_id.is_none()
                        && (v.severity != SeverityFilter::All || !c.log_search.get().is_empty())
                })
                .then(|| {
                    button()
                        .app_class(control_class)
                        .accessibility_label("Clear log filters")
                        .on_press(move || {
                            reset();
                            severity.set(SeverityFilter::All);
                            c.log_search.set(String::new());
                            options();
                        })
                        .child(text("Clear filters").typeset(TextStyle::Caption))
                })
        }))
        .child(
            button()
                .app_class(control_class)
                .h(px(26.))
                .px(px(8.))
                .accessibility_label("Older retained logs")
                .disabled(move || !c.log_live.get() || !c.log_view.with(|v| v.has_older))
                .on_press(move || {
                    reset();
                    c.log_follow.set(false);
                    c.kube_service
                        .with(|s| s.log_action(crate::live::LogAction::Older));
                })
                .child(
                    control_content(4.)
                        .child(icon("arrow-left").size(px(12.)))
                        .child(text("Older").typeset(TextStyle::Caption)),
                ),
        )
        .child(
            button()
                .app_class(control_class)
                .h(px(26.))
                .px(px(8.))
                .accessibility_label("Newer retained logs")
                .disabled(move || !c.log_live.get() || !c.log_view.with(|v| v.has_newer))
                .on_press(move || {
                    reset();
                    c.log_follow.set(false);
                    c.kube_service
                        .with(|s| s.log_action(crate::live::LogAction::Newer));
                })
                .child(
                    control_content(4.)
                        .child(text("Newer").typeset(TextStyle::Caption))
                        .child(icon("arrow-right").size(px(12.))),
                ),
        )
        .child(
            button()
                .app_class(control_class)
                .h(px(26.))
                .px(px(8.))
                .accessibility_label("Jump to latest")
                .disabled(move || {
                    !c.log_live.get() || (c.log_follow.get() && !c.log_view.with(|v| v.has_newer))
                })
                .on_press(move || {
                    reset();
                    c.log_follow.set(true);
                    c.kube_service
                        .with(|s| s.log_action(crate::live::LogAction::Follow(true)));
                })
                .child(control_content(0.).child(text("Latest").typeset(TextStyle::Caption))),
        )
}

/// A Pod's tint dot.
fn tint_dot(tint: u8) -> impl IntoElement {
    view()
        .size(px(8.))
        .flex_shrink_0()
        .rounded_full()
        .bg(theme::pod_tint(tint))
}

/// "Only x2h8n ×": the reader shows one Pod's lines; × returns to all.
fn only_chip(c: State, pod: crate::workload_logs::PodChoice) -> impl IntoElement {
    let short = crate::workload_logs::short_name(&pod.name).to_owned();
    view()
        .label(format!("Only {short}"))
        .flex_row()
        .items_center()
        .gap(px(6.))
        .h(px(22.))
        .pl(px(8.))
        .pr(px(2.))
        .rounded(px(11.))
        .bg(theme::surface)
        .flex_shrink_0()
        .child(tint_dot(pod.tint))
        .child(text(format!("Only {short}")).typeset(TextStyle::Caption))
        .child(
            button()
                .app_class(control_class)
                .size(px(18.))
                .rounded_full()
                .accessibility_label("Show all Pods")
                .on_press(move || {
                    c.kube_service
                        .with(|s| s.log_action(crate::live::LogAction::OnlyPod(None)));
                })
                .child(
                    control_content(0.)
                        .justify_center()
                        .child(icon("x").size(px(11.))),
                ),
        )
}

/// One Pod in the Sources menu: check, tint, name with its tinted short
/// suffix, and status. Checking a Pod beyond the stream limit needs another
/// unchecked first.
fn pod_choice(c: State, pod: crate::workload_logs::PodChoice, full: bool) -> impl IntoElement {
    let short = crate::workload_logs::short_name(&pod.name).to_owned();
    let stem = pod.name[..pod.name.len() - short.len()].to_owned();
    let uid = pod.uid.clone();
    let checked = pod.checked;
    let bad = pod.present && !pod.ready;
    checkbox()
        .app_class(control_class)
        .h(px(30.))
        .flex_shrink_0()
        .px(px(8.))
        .gap(px(8.))
        .accessibility_label(format!("Pod {}", pod.name))
        .checked(move || checked)
        .disabled(!checked && pod.present && full)
        .indicator_style(|s| {
            s.size(px(14.))
                .items_center()
                .justify_center()
                .border_1()
                .border_color(theme::input)
                .rounded(px(3.))
        })
        .indicator(dynamic(move || {
            checked.then(|| icon("check").size(px(12.)))
        }))
        .on_change(move |next: &bool| {
            c.kube_service.with(|s| {
                s.log_action(crate::live::LogAction::WorkloadPod {
                    uid: uid.clone(),
                    checked: *next,
                })
            });
        })
        .child(tint_dot(pod.tint))
        .child(
            view()
                .flex_row()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .child(
                    text(stem)
                        .typeset(TextStyle::Code)
                        .text_color(theme::muted)
                        .flex_shrink(1.)
                        .min_w(px(0.))
                        .truncate(),
                )
                .child(
                    text(short)
                        .typeset(TextStyle::Code)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::pod_tint(pod.tint))
                        .flex_shrink_0(),
                ),
        )
        .child(
            text(pod.status)
                .typeset(TextStyle::Caption)
                .text_color(if bad { theme::danger() } else { theme::muted() })
                .flex_shrink_0(),
        )
}

/// A workload session's source: its Pods (checks filter and choose what
/// streams), their shared container and Follow new Pods.
fn workload_sources(c: State, controls: SourceDisplay) -> impl IntoElement {
    let open = controls.sources_open;
    let workload = controls.workload;
    popover()
        // Under the source button, from its leading edge: centred, the wide
        // menu ran past the dock under the sidebar.
        .align(Align::Start)
        .offset(px(4.))
        .open(move || Some(open.get()))
        .on_open_change(move |event: &PopoverEvent| {
            if let PopoverEvent::OpenChange(next, _) = event {
                open.set(*next);
            }
        })
        .popup_style(popup_style)
        .popup_class(popup_motion_class)
        .popup_starting_class(crate::presentation::popup_entrance_class)
        .popup_ending_class(crate::presentation::popup_exit_class)
        .trigger(
            button()
                .app_class(control_class)
                .h(px(28.))
                .min_w(px(96.))
                .max_w(px(200.))
                .px(px(8.))
                .accessibility_label("Log sources")
                .child(
                    navigation_content(7.)
                        .child(dynamic(move || {
                            let w = workload.get()?;
                            Some(
                                view().flex_row().items_center().gap(px(2.)).child(
                                    w.pods
                                        .iter()
                                        .filter(|p| p.checked && p.present)
                                        .take(3)
                                        .map(|p| tint_dot(p.tint).into_element())
                                        .collect::<Vec<_>>(),
                                ),
                            )
                        }))
                        .child(
                            text(move || {
                                workload.with(|w| match w {
                                    Some(w) if w.resolved => {
                                        let pods = if w.streamed == 1 { "Pod" } else { "Pods" };
                                        if w.container.is_empty() {
                                            format!("{} {pods}", w.streamed)
                                        } else {
                                            format!("{} {pods} · {}", w.streamed, w.container)
                                        }
                                    }
                                    _ => "Pods".into(),
                                })
                            })
                            .typeset(TextStyle::Caption)
                            .min_w(px(0.))
                            .truncate(),
                        )
                        .child(view().flex_1())
                        .child(icon("chevron-down")),
                ),
        )
        .child(
            view()
                .w(px(340.))
                .p(px(6.))
                .label("Log source Pods")
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .px(px(8.))
                        .pt(px(4.))
                        .pb(px(2.))
                        .child(caption("Pods").flex_1())
                        .child(dynamic(move || {
                            let w = workload.get()?;
                            let present = w.pods.iter().filter(|p| p.present).count();
                            let total = w.total.max(present);
                            (total > crate::workload_logs::MAX_STREAMED).then(|| {
                                caption(format!("{} of {total} streamed", w.streamed))
                                    .text_color(theme::warning)
                            })
                        })),
                )
                .child(dynamic(move || {
                    workload.with(|w| {
                        let w = w.as_ref()?;
                        (!w.error.is_empty()).then(|| {
                            caption(w.error.clone())
                                .text_color(theme::warning)
                                .px(px(8.))
                        })
                    })
                }))
                .child(
                    scroll()
                        .label("Log source Pods scroll")
                        .h(move || {
                            let rows = workload.with(|w| w.as_ref().map_or(0, |w| w.pods.len()));
                            px((rows as f32 * 30. + 4.).clamp(34., 300.))
                        })
                        .child(dynamic(move || {
                            let w = workload.get()?;
                            let full = w.streamed >= crate::workload_logs::MAX_STREAMED;
                            Some(
                                view().flex_shrink_0().child(
                                    w.pods
                                        .iter()
                                        .cloned()
                                        .map(|pod| pod_choice(c, pod, full).into_element())
                                        .collect::<Vec<_>>(),
                                ),
                            )
                        })),
                )
                .child(view().h(px(1.)).mx(px(6.)).my(px(5.)).bg(theme::line))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(10.))
                        .px(px(8.))
                        .py(px(4.))
                        .child(text("Container").typeset(TextStyle::Caption).flex_1())
                        .child(dynamic(move || {
                            let w = workload.get()?;
                            if w.containers.len() < 2 {
                                return Some(
                                    text(w.container.clone())
                                        .typeset(TextStyle::Caption)
                                        .text_color(theme::muted)
                                        .into_element(),
                                );
                            }
                            Some(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .h(px(26.))
                                    .p(px(2.))
                                    .rounded(px(5.))
                                    .bg(theme::surface)
                                    .child(
                                        w.containers
                                            .iter()
                                            .take(8)
                                            .cloned()
                                            .map(|name| {
                                                let selected = name == w.container;
                                                container_segment(c, name, move || selected)
                                                    .into_element()
                                            })
                                            .collect::<Vec<_>>(),
                                    )
                                    .into_element(),
                            )
                        })),
                )
                .child(follow_pods(c, workload)),
        )
}

fn container_segment(
    c: State,
    name: String,
    selected: impl Fn() -> bool + Copy + 'static,
) -> ButtonElement {
    let label = name.clone();
    button()
        .app_class(control_class)
        .h(px(22.))
        .px(px(8.))
        .rounded(px(4.))
        .accessibility_label(format!("Container {name}"))
        .selected(selected)
        .bg(move || {
            if selected() {
                theme::raised()
            } else {
                nsh_core::color::rgba(0).into()
            }
        })
        .text_color(move || {
            if selected() {
                theme::text()
            } else {
                theme::muted()
            }
        })
        .on_press(move || {
            if !selected() {
                c.log_container.set(name.clone());
                c.change_log_source();
            }
        })
        .child(control_content(0.).child(text(label).typeset(TextStyle::Caption)))
}

fn follow_pods(
    c: State,
    workload: Signal<Option<std::sync::Arc<crate::workload_logs::WorkloadView>>>,
) -> impl IntoElement {
    let on = move || workload.with(|w| w.as_ref().is_none_or(|w| w.follow));
    nsh_base::switch()
        .app_class(move || SharedString::from(format!("{} flex-row-reverse", control_class())))
        .gap(px(10.))
        .h(px(32.))
        .px(px(8.))
        .accessibility_label("Follow new Pods")
        .checked(on)
        .track_style(move |s| {
            s.w(px(28.))
                .flex_shrink_0()
                .p(px(2.))
                .rounded_full()
                .bg(move || {
                    if on() {
                        theme::accent()
                    } else {
                        theme::border()
                    }
                })
        })
        .thumb_style(move |s| {
            s.size(px(12.))
                .rounded_full()
                .bg(theme::background)
                .translate_x(move || px(if on() { 12. } else { 0. }))
        })
        .on_change(move |next: &bool| {
            c.kube_service
                .with(|s| s.log_action(crate::live::LogAction::FollowPods(*next)));
        })
        .child(text("Follow new Pods").typeset(TextStyle::Caption).flex_1())
}
