//! Compact native Settings surface. Preference storage stays in `appearance`.
use crate::presentation::{TextStyle, Typeset};
use crate::{appearance as theme, presentation::*};
use nsh_base::{button, switch};
use nsh_core::{color::rgba, prelude::*};

thread_local! {
    /// Whether Customize colors is open, kept across the page's rebuilds.
    static COLORS_OPEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn save(settings: Signal<theme::Settings>, warning: Signal<String>, next: theme::Settings) {
    settings.set(next);
    warning.set(theme::save(next).err().unwrap_or_default());
}

fn preference_row(
    label: &'static str,
    index: u8,
    last: bool,
    settings: Signal<theme::Settings>,
    warning: Signal<String>,
) -> impl IntoElement {
    // Reduce motion's own switch animates by the system setting only, so it moves
    // the same way whether it is being turned on or off.
    let still = move || reduce_motion() || (index != 0 && settings.get().reduce_motion);
    let enabled = move || {
        let current = settings.get();
        match index {
            0 => current.reduce_motion,
            2 => current.unwrapped_logs,
            4 => current.reduce_transparency,
            _ => current.hide_timestamps,
        }
    };
    switch()
        .app_class(move || {
            SharedString::from(format!("{} flex-row-reverse rounded-none", control_class()))
        })
        .gap(px(10.))
        .h(px(46.))
        .px(px(14.))
        .map(|row| {
            if last {
                row
            } else {
                row.border_b_1().border_color(theme::line)
            }
        })
        .accessibility_label(label)
        .checked(enabled)
        .track_style(move |s| {
            s.w(px(36.))
                .flex_shrink_0()
                .p(px(2.))
                .rounded_full()
                .transition_colors()
                .duration(move || if still() { 0. } else { 120.0_f32 })
                .bg(move || {
                    if enabled() {
                        theme::accent()
                    } else {
                        theme::border()
                    }
                })
        })
        .thumb_style(move |s| {
            s.size(px(16.))
                .rounded_full()
                .bg(theme::background)
                .translate_x(move || px(if enabled() { 16. } else { 0. }))
                .transition_transform()
                .duration(move || if still() { 0. } else { 150.0_f32 })
        })
        .on_change(move |_: &bool| {
            let mut next = settings.get();
            match index {
                0 => next.reduce_motion = !next.reduce_motion,
                2 => next.unwrapped_logs = !next.unwrapped_logs,
                4 => next.reduce_transparency = !next.reduce_transparency,
                _ => next.hide_timestamps = !next.hide_timestamps,
            }
            save(settings, warning, next);
        })
        .child(
            text(label)
                .typeset(TextStyle::Body)
                .flex_1()
                .min_w(px(0.))
                .truncate(),
        )
}

fn effective_dark(settings: theme::Settings) -> bool {
    match settings.appearance {
        theme::Appearance::Dark => true,
        theme::Appearance::Light => false,
        theme::Appearance::System => nsh_core::element::dark(),
    }
}
/// A Settings group: rows on one raised, outlined card.
/// It floats like the window's other cards: a hairline and a soft shadow.
fn group() -> nsh_core::element::View {
    view()
        .rounded(px(11.))
        .bg(theme::raised)
        .border_1()
        .border_color(theme::line)
        .app_class("shadow-sm")
        .overflow_hidden()
}
fn group_title(title: &'static str, first: bool) -> impl IntoElement {
    text(title)
        .typeset(TextStyle::Label)
        .text_color(theme::muted)
        .mt(px(if first { 4. } else { 20. }))
        .mb(px(7.))
        .px(px(2.))
}
/// One row of a group: its label on the left, its control on the right.
fn row(last: bool) -> nsh_core::element::View {
    view()
        .min_h(px(46.))
        .px(px(14.))
        .py(px(8.))
        .flex_row()
        .items_center()
        .gap(px(16.))
        .map(|r| {
            if last {
                r
            } else {
                r.border_b_1().border_color(theme::line)
            }
        })
}
fn row_label(label: &'static str) -> impl IntoElement {
    text(label)
        .typeset(TextStyle::Body)
        .text_color(theme::text)
        .flex_1()
        .min_w(px(0.))
}
fn setting_value_row(title: &'static str, control: impl IntoElement) -> impl IntoElement {
    row(false).child(row_label(title)).child(control)
}
fn link_button(
    label: &'static str,
    open: Signal<bool>,
    closed_text: &'static str,
    open_text: &'static str,
) -> impl IntoElement {
    button()
        .app_class(control_class)
        .h(px(28.))
        .px_2()
        .flex_shrink_0()
        .accessibility_label(label)
        .selected(open)
        .on_press(move || open.set(!open.get()))
        .child(
            control_content(0.).child(
                text(move || if open.get() { open_text } else { closed_text })
                    .typeset(TextStyle::Label)
                    .text_color(theme::accent),
            ),
        )
}
/// Every theme the mode supports, as small chips named on hover.
fn theme_chips(settings: Signal<theme::Settings>, warning: Signal<String>) -> impl IntoElement {
    use nsh_base::radio_group;
    // Rebuild only when the mode changes, never on a pick, so keyboard focus
    // stays on the chosen chip.
    let dark = computed(move || effective_dark(settings.get()));
    dynamic(move || {
        let dark = dark.get();
        radio_group()
            .flex_row()
            .flex_wrap()
            .justify_end()
            .items_center()
            .gap(px(4.))
            .children(
                theme::Accent::ALL
                    .into_iter()
                    .filter(move |p| crate::custom_palette::supports(*p, dark))
                    .map(move |preset| theme_chip(preset, dark, settings, warning)),
            )
            .into_element()
    })
}
fn theme_chip(
    preset: theme::Accent,
    dark: bool,
    settings: Signal<theme::Settings>,
    warning: Signal<String>,
) -> impl IntoElement {
    use nsh_base::radio;
    let role = move |name: &str| {
        let value = preset.theme().color(name).expect("theme preview role");
        if dark { value.dark } else { value.light }
    };
    let selected = move || settings.get().preset(effective_dark(settings.get())) == preset;
    let chip = radio()
        .accessibility_label(format!("Theme {}", preset.label()))
        .checked(selected)
        // A round target: the accent ring marks the choice, never a fill.
        .app_class(|| {
            SharedString::from(
                control_class()
                    .split_whitespace()
                    .filter(|c| !c.starts_with("selected:bg-") && !c.starts_with("active:bg-"))
                    .map(|c| {
                        if c == "rounded-[4px]" {
                            "rounded-full"
                        } else {
                            c
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" "),
            )
        })
        .size(px(28.))
        .p(px(2.))
        .rounded_full()
        .border_2()
        .border_color(move || {
            if selected() {
                theme::accent()
            } else {
                rgba(0).into()
            }
        })
        .on_change(move |_: &bool| {
            let mut next = settings.get();
            next.set_preset(effective_dark(next), preset);
            save(settings, warning, next);
        })
        .child(
            view()
                .w_full()
                .h_full()
                .rounded_full()
                .bg(role("background"))
                .border_1()
                .border_color(theme::border)
                .items_center()
                .justify_center()
                .child(view().size(px(10.)).rounded_full().bg(role("primary"))),
        );
    // The name on hover; the row's caption names the chosen one.
    view()
        .tooltip(
            nsh_base::tooltip()
                .app_class(
                    "bg-popover text-foreground border border-line rounded px-2 py-1 shadow-lg",
                )
                .child(text(preset.label()).typeset(TextStyle::Caption)),
        )
        .child(chip)
}
fn color_control(
    label: &'static str,
    role: &'static str,
    settings: Signal<theme::Settings>,
    warning: Signal<String>,
) -> impl IntoElement {
    use nsh_base::{
        ColorChannel, ColorPickerEvent, color_area, color_field, color_picker, color_slider,
        popover,
    };
    let open = signal(false);
    let error = signal(String::new());
    let mode = signal(false);
    let current = move || {
        let s = settings.get();
        let c = s.palette().color(role).expect("customizable role");
        if effective_dark(s) { c.dark } else { c.light }
    };
    // Initialization must not subscribe the parent Settings branch to preferences.
    let draft = signal(untracked(current));
    let set_color = move |value: Option<u32>| {
        let mut next = settings.get();
        let colors = next.colors_mut(mode.get());
        match role {
            "primary" => colors.accent = value,
            "background" => colors.background = value,
            _ => colors.foreground = value,
        }
        match crate::custom_palette::validate(next, mode.get()) {
            Ok(()) => {
                // Closing may dispose this editor when a host replaces its section.
                open.set(false);
                save(settings, warning, next);
            }
            Err(message) => error.set(message.into()),
        }
    };
    popover().open(move ||Some(open.get())).on_open_change(move |event:&nsh_base::PopoverEvent| {
        let nsh_base::PopoverEvent::OpenChange(next,_) = event else {return;};
        if *next { mode.set(effective_dark(settings.get())); draft.set(current());error.set(String::new()); } open.set(*next);
    }).align(nsh_core::element::Align::End).offset(px(4.)).popup_style(popup_style)
        .trigger(button().app_class(outlined_control_class).accessibility_label(format!("Customize {label}"))
            .selected(open).h(px(32.)).w(px(148.)).px_3()
            .child(control_content(8.)
                .child(view().size(px(14.)).rounded_full().bg(current).border_1().border_color(theme::line))
                .child(text(move ||crate::custom_palette::hex(current())).typeset(TextStyle::Caption).text_color(theme::text))))
        .child(view().label(format!("{label} color editor")).w(px(252.)).p_3().gap_3()
            .child(text(move ||format!("{label} · {}",if mode.get(){"Dark"}else{"Light"})).typeset(TextStyle::BodyStrong).text_color(theme::text))
            .child(color_picker().value(move ||Some(draft.get()))
                .on_change(move |event:&ColorPickerEvent|{if let ColorPickerEvent::Change(value,_)=event {draft.set(*value);error.set(String::new());}})
                .gap_3()
                .child(color_area().accessibility_label(format!("{label} saturation and brightness")).h(px(132.)).w_full()
                    .panel_class("rounded-md").thumb_class("size-3 rounded-full border-2 border-foreground focus-visible:outline-2 focus-visible:outline-ring").fill_thumb(true))
                .child(color_slider().channel(ColorChannel::Hue).accessibility_label(format!("{label} hue")).h(px(24.)).w_full().justify_center()
                    .track_class("h-3 rounded-full").thumb_class("size-4 rounded-full border-2 border-foreground focus-visible:outline-2 focus-visible:outline-ring").fill_thumb(true))
                .child(color_field().accessibility_label(format!("{label} hex color")).app_class(field_class).h(px(32.)).text_color(theme::text)))
            .child(dynamic(move ||(!error.get().is_empty()).then(||text(move ||error.get()).typeset(TextStyle::Caption).text_color(theme::danger))))
            .child(view().flex_row().gap_2()
                .child(button().app_class(control_class).h(px(30.)).px_2().accessibility_label(format!("Reset {label} color"))
                    .on_press(move ||set_color(None)).child(control_content(0.).child(text("Use theme color").typeset(TextStyle::Caption).text_color(theme::text))))
                .child(view().flex_1())
                .child(button().app_class(primary_control_class).h(px(30.)).px_3().accessibility_label(format!("Apply {label} color"))
                    .on_press(move ||set_color(Some(crate::custom_palette::packed(draft.get()))))
                    .child(control_content(0.).child(text("Apply").typeset(TextStyle::Caption).text_color(theme::primary_foreground))))))
}

pub(crate) fn appearance_controls(
    settings: Signal<theme::Settings>,
    warning: Signal<String>,
) -> impl IntoElement {
    use nsh_base::{radio, radio_group};
    let choice_class = || {
        SharedString::from(control_class().replace(
            "flex-row items-center justify-center rounded-[4px]",
            "flex-col items-stretch justify-start rounded-[10px]",
        ))
    };
    let preview = move |appearance: theme::Appearance| {
        // Real palette roles, resolved for each preview's mode. System shows
        // both halves so the option remains recognizable in either appearance.
        let dark = appearance == theme::Appearance::Dark;
        let color = move |name: &str| {
            let value = theme::Accent::Blue
                .theme()
                .color(name)
                .expect("preview role");
            if dark { value.dark } else { value.light }
        };
        view()
            .h(px(44.))
            .flex_shrink_0()
            .test_id(&format!("mode-preview-{}", appearance.label()))
            .flex_row()
            .rounded(px(7.))
            .overflow_hidden()
            .border_1()
            .border_color(theme::line)
            .child(view().w(px(16.)).bg(color("sidebar")))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.))
                    .p(px(6.))
                    .gap(px(4.))
                    .bg(color("background"))
                    .child(
                        view()
                            .h(px(4.))
                            .w(px(22.))
                            .rounded(px(2.))
                            .bg(color("foreground")),
                    )
                    .child(
                        view()
                            .h(px(3.))
                            .w(px(30.))
                            .rounded(px(2.))
                            .bg(color("border")),
                    ),
            )
            .child(when(
                move || appearance == theme::Appearance::System,
                || {
                    view()
                        .w(px(28.))
                        .bg(theme::Accent::Blue.theme().background.dark)
                },
            ))
    };
    let mode_tiles =
        radio_group()
            .flex_row()
            .gap(px(8.))
            .child(theme::Appearance::ALL.into_iter().map(move |mode| {
                let chosen = move || settings.get().appearance == mode;
                radio()
                    .accessibility_label(format!("Appearance {}", mode.label()))
                    .checked(chosen)
                    .app_class(choice_class)
                    .w(px(80.))
                    .p(px(2.))
                    .gap(px(4.))
                    .on_change(move |_: &bool| {
                        let mut next = settings.get();
                        next.appearance = mode;
                        save(settings, warning, next);
                    })
                    .child(
                        view()
                            .rounded(px(9.))
                            .border_2()
                            .border_color(move || {
                                if chosen() {
                                    theme::accent()
                                } else {
                                    rgba(0).into()
                                }
                            })
                            .child(preview(mode)),
                    )
                    .child(
                        view()
                            .test_id(&format!("mode-label-{}", mode.label()))
                            .items_center()
                            .child(text(mode.label()).typeset(TextStyle::Caption).text_color(
                                move || {
                                    if chosen() {
                                        theme::text()
                                    } else {
                                        theme::muted()
                                    }
                                },
                            )),
                    )
            }));
    // A palette change rebuilds this page; Customize colors keeps its state for the session.
    // Custom colours are a rarely used refinement of the theme: closed by
    // default, open when this mode already has some.
    let colors = signal(
        COLORS_OPEN.with(std::cell::Cell::get)
            || untracked(move || {
                let current = settings.get();
                current.colors(effective_dark(current)) != theme::ColorOverrides::default()
            }),
    );
    effect(move || COLORS_OPEN.with(|c| c.set(colors.get())));
    view()
        .max_w(px(600.))
        .child(
            group()
                .child(
                    row(false)
                        .py(px(12.))
                        .child(row_label("Color mode"))
                        .child(mode_tiles),
                )
                .child(
                    view().border_b_1().border_color(theme::line).child(
                        row(true)
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .gap(px(1.))
                                    .child(
                                        text("Theme")
                                            .typeset(TextStyle::Body)
                                            .text_color(theme::text),
                                    )
                                    .child(
                                        text(move || {
                                            settings
                                                .get()
                                                .preset(effective_dark(settings.get()))
                                                .label()
                                                .to_string()
                                        })
                                        .typeset(TextStyle::Caption)
                                        .text_color(theme::muted),
                                    ),
                            )
                            .child(theme_chips(settings, warning)),
                    ),
                )
                .child(
                    row(true)
                        .map(|r| r.border_color(theme::line))
                        .style_when(move || colors.get(), |s| s.border_b_1())
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.))
                                .gap(px(1.))
                                .child(
                                    text("Customize colors")
                                        .typeset(TextStyle::Body)
                                        .text_color(theme::text),
                                )
                                .child(
                                    text(move || {
                                        if effective_dark(settings.get()) {
                                            "Dark mode"
                                        } else {
                                            "Light mode"
                                        }
                                    })
                                    .typeset(TextStyle::Caption)
                                    .text_color(theme::muted),
                                ),
                        )
                        .child(link_button("Customize colors", colors, "Edit", "Done")),
                )
                .child(when(
                    move || colors.get(),
                    move || {
                        view()
                            .child(setting_value_row(
                                "Accent",
                                color_control("Accent", "primary", settings, warning),
                            ))
                            .child(setting_value_row(
                                "Background",
                                color_control("Background", "background", settings, warning),
                            ))
                            .child(setting_value_row(
                                "Foreground",
                                color_control("Foreground", "foreground", settings, warning),
                            ))
                            .child(
                                row(true).justify_end().child(
                                    button()
                                        .app_class(control_class)
                                        .h(px(28.))
                                        .px_2()
                                        .accessibility_label("Reset theme colors")
                                        .disabled(move || {
                                            settings.get().colors(effective_dark(settings.get()))
                                                == theme::ColorOverrides::default()
                                        })
                                        .on_press(move || {
                                            let mut next = settings.get();
                                            *next.colors_mut(effective_dark(next)) =
                                                Default::default();
                                            save(settings, warning, next);
                                        })
                                        .child(
                                            control_content(0.).child(
                                                text("Reset colors")
                                                    .typeset(TextStyle::Caption)
                                                    .text_color(theme::text),
                                            ),
                                        ),
                                ),
                            )
                    },
                )),
        )
        .child(group_title("Window", false))
        .child(
            group()
                .child(preference_row(
                    "Reduce transparency",
                    4,
                    false,
                    settings,
                    warning,
                ))
                .child(preference_row("Reduce motion", 0, true, settings, warning)),
        )
        .child(dynamic(move || {
            (!warning.get().is_empty()).then(|| {
                view()
                    .mt(px(20.))
                    .gap(px(5.))
                    .p(px(12.))
                    .rounded(px(11.))
                    .bg(theme::warning_surface)
                    .child(text("Changes could not be saved").typeset(TextStyle::Label))
                    .child(
                        text(move || warning.get())
                            .typeset(TextStyle::Caption)
                            .text_color(theme::warning),
                    )
            })
        }))
}

/// A labelled row of mutually exclusive choices (a segmented control).
fn segmented<T: Copy + PartialEq + 'static>(
    title: &'static str,
    options: Vec<(T, &'static str)>,
    last: bool,
    current: impl Fn() -> T + Copy + 'static,
    choose: impl Fn(T) + Copy + 'static,
) -> impl IntoElement {
    use nsh_base::{radio, radio_group};
    row(last).child(row_label(title)).child(
        view().label(title).child(
            radio_group()
                .flex_row()
                .p(px(2.))
                .gap(px(2.))
                .rounded(px(8.))
                .bg(theme::surface)
                .border_1()
                .border_color(theme::line)
                .children(options.into_iter().map(move |(value, label)| {
                    radio()
                        .accessibility_label(format!("{title} {label}"))
                        .checked(move || current() == value)
                        .app_class(crate::presentation::control_class)
                        .h(px(24.))
                        .px(px(11.))
                        .rounded(px(6.))
                        .bg(move || {
                            if current() == value {
                                theme::raised()
                            } else {
                                rgba(0).into()
                            }
                        })
                        .border_1()
                        .border_color(move || {
                            if current() == value {
                                theme::line()
                            } else {
                                rgba(0).into()
                            }
                        })
                        .text_color(move || {
                            if current() == value {
                                theme::text()
                            } else {
                                theme::muted()
                            }
                        })
                        .on_change(move |_: &bool| choose(value))
                        .child(text(label).typeset(TextStyle::Caption))
                })),
        ),
    )
}

/// Open Terminal's app: Automatic (named once detected) and each installed
/// supported terminal. A chosen app that is gone shows as Automatic.
fn terminal_row(settings: Signal<theme::Settings>, warning: Signal<String>) -> impl IntoElement {
    use crate::terminal::{Detected, TerminalApp};
    use nsh_base::{SelectItem, select};
    const AUTOMATIC: &str = "automatic";
    let detected = signal(None::<Detected>);
    spawn(async move {
        if let Ok(found) =
            crate::connections::background(crate::terminal::detect_for_settings).await
        {
            detected.set(Some(found));
        }
    });
    let trigger = element_ref();
    let automatic = move || match detected.get() {
        Some(found) => format!("Automatic ({})", found.automatic().label()),
        None => "Automatic".into(),
    };
    let current = move || {
        let choice = settings.get().terminal_app;
        detected.with(|found| match found {
            Some(found) => choice.filter(|app| found.installed.contains(app)),
            None => choice,
        })
    };
    let title = move || match current() {
        Some(app) => app.label().to_string(),
        None => automatic(),
    };
    row(true).child(row_label("Terminal")).child(
        select()
            .accessibility_label("Terminal")
            .items(move || {
                let installed = detected.with(|found| {
                    found
                        .as_ref()
                        .map(|found| found.installed.clone())
                        .unwrap_or_default()
                });
                std::iter::once(SelectItem::new(AUTOMATIC, automatic()))
                    .chain(
                        installed
                            .into_iter()
                            .map(|app| SelectItem::new(app.bundle_id(), app.label())),
                    )
                    .collect::<Vec<_>>()
            })
            .value(move || {
                Some(SharedString::from(
                    current().map_or(AUTOMATIC, TerminalApp::bundle_id),
                ))
            })
            .popup_class(GLASS_POPUP)
            .item_class(crate::presentation::MENU_ITEM)
            .render_item(move |entry: &nsh_base::SelectEntry| {
                let chosen = untracked(current).map_or(AUTOMATIC, TerminalApp::bundle_id);
                marked_choice_item(entry, entry.value.as_str() == chosen)
            })
            .on_open(move || crate::presentation::release_select_focus(trigger))
            .trigger(
                button()
                    .element_ref(&trigger)
                    .app_class(outlined_control_class)
                    .h(px(32.))
                    .w(px(200.))
                    .px(px(10.))
                    .child(
                        navigation_content(8.)
                            .child(
                                text(title)
                                    .typeset(TextStyle::Caption)
                                    .text_color(theme::text)
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate(),
                            )
                            .child(icon("chevron-down")),
                    ),
            )
            .on_change(move |value: &Option<SharedString>| {
                let Some(value) = value else { return };
                let mut next = settings.get();
                next.terminal_app = TerminalApp::from_bundle_id(value);
                if next != settings.get() {
                    save(settings, warning, next);
                }
            }),
    )
}

/// Shell and log defaults: what a new session or reader starts with.
pub(crate) fn shell_controls(
    settings: Signal<theme::Settings>,
    warning: Signal<String>,
) -> impl IntoElement {
    view()
        .max_w(px(600.))
        .child(group_title("Shell", true))
        .child(
            group()
                .child(segmented(
                    "Default shell",
                    theme::DefaultShell::ALL
                        .into_iter()
                        .map(|s| (s, s.label()))
                        .collect(),
                    false,
                    move || settings.get().default_shell,
                    move |value| {
                        let mut next = settings.get();
                        next.default_shell = value;
                        save(settings, warning, next);
                    },
                ))
                .child(segmented(
                    "Terminal text size",
                    theme::TerminalText::ALL
                        .into_iter()
                        .map(|t| (t, t.label()))
                        .collect(),
                    false,
                    move || settings.get().terminal_text,
                    move |value| {
                        let mut next = settings.get();
                        next.terminal_text = value;
                        save(settings, warning, next);
                    },
                ))
                .child(cfg!(target_os = "macos").then(|| terminal_row(settings, warning))),
        )
        .child(group_title("Logs", false))
        .child(
            group()
                .child(preference_row(
                    "Start logs unwrapped",
                    2,
                    false,
                    settings,
                    warning,
                ))
                .child(preference_row(
                    "Hide log timestamps by default",
                    3,
                    true,
                    settings,
                    warning,
                )),
        )
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_wait::StateWait;
    use nsh_core::element::Root;
    use nsh_engine::EngineConfig;
    use nsh_testing::Headless;
    use std::time::Duration;

    #[component]
    fn SettingsHarness() -> impl IntoElement {
        let settings = signal(theme::Settings::default());
        let warning = signal(String::new());
        let open = signal(true);
        let width = signal(850.);
        provide_context(settings);
        provide_context(width);
        view()
            .flex_1()
            .on_layout(move |bounds: &Bounds<Points>| width.set(bounds.size.width.0))
            .child(dynamic(move || {
                // The shared controls the TSX Settings page hosts.
                open.get().then(|| {
                    view()
                        .child(crate::presentation::quiet_button(
                            "Close settings",
                            "x",
                            move || open.set(false),
                        ))
                        .child(appearance_controls(settings, warning))
                })
            }))
            .child(text(move || {
                format!(
                    "Saved choice: {} / {}",
                    settings.get().appearance.label(),
                    settings
                        .get()
                        .preset(effective_dark(settings.get()))
                        .label()
                )
            }))
    }

    fn start() -> Headless {
        let mut app = Headless::start(EngineConfig {
            viewport: Size::new(px(850.), px(650.)),
            ..EngineConfig::new(Root::of::<SettingsHarness>())
        })
        .expect("start actual settings surface");
        app.first_render().unwrap();
        app
    }

    #[test]
    fn changing_theme_and_accent_preserves_other_preference_and_survives_close() {
        let mut app = start();
        app.press("label:Appearance Dark").unwrap();
        app.wait_state("text:Saved choice: Dark / Default").unwrap();
        app.press("label:Theme Dracula").unwrap();
        app.wait_state("text:Saved choice: Dark / Dracula").unwrap();
        app.press("label:Appearance System").unwrap();
        app.wait_state("text:Saved choice: System / Default")
            .unwrap();
        app.press("Close settings").unwrap();
        app.wait_for_gone("label:Settings page", Duration::from_secs(2))
            .unwrap();
        assert!(app.shows("Saved choice: System / Default"));
    }

    #[test]
    fn themes_and_custom_colors_are_scoped_to_each_mode() {
        let mut app = start();
        app.press("label:Appearance Dark").unwrap();
        app.wait_state("text:Saved choice: Dark / Default").unwrap();
        // Every theme is a chip in both modes; each mode keeps its own choice.
        assert!(!app.screen().matches("label:Find a theme").unwrap());
        app.press("label:Theme Nord").unwrap();
        app.wait_state("text:Saved choice: Dark / Nord").unwrap();
        app.press("label:Customize colors").unwrap();
        app.press("label:Customize Accent").unwrap();
        app.clear("label:Accent hex color").unwrap();
        app.type_text("label:Accent hex color", "#AABBCC").unwrap();
        app.submit("label:Accent hex color").unwrap();
        app.press("label:Apply Accent color").unwrap();
        app.wait_state("text:#AABBCC").unwrap();
        app.press("label:Appearance Light").unwrap();
        app.wait_state("text:Saved choice: Light / Default")
            .unwrap();
        assert!(!app.shows("#AABBCC"));
        app.press("label:Appearance Dark").unwrap();
        app.wait_state("text:Saved choice: Dark / Nord").unwrap();
        // The colour group opens on request in each mode's page.
        app.wait_state("label:Customize colors").unwrap();
        if !app.shows("#AABBCC") {
            app.press("label:Customize colors").unwrap();
        }
        app.wait_state("text:#AABBCC").unwrap();
        app.press("label:Reset theme colors").unwrap();
        app.wait_state("text:#88C0D0").unwrap();
        app.press("label:Customize Foreground").unwrap();
        app.clear("label:Foreground hex color").unwrap();
        app.type_text("label:Foreground hex color", "#2E3440")
            .unwrap();
        app.submit("label:Foreground hex color").unwrap();
        app.press("label:Apply Foreground color").unwrap();
        app.wait_state(
            "text:Choose foreground and background colors with at least 4.5:1 contrast.",
        )
        .unwrap();
        app.press_key("escape").unwrap();
        app.wait_state("text:#D8DEE9").unwrap();
    }

    #[test]
    fn reduce_transparency_is_a_saved_preference_beside_reduce_motion() {
        let mut app = start();
        assert_eq!(
            app.screen()
                .accessibility_state("label:Reduce transparency")
                .unwrap()
                .checked,
            Some(nsh_core::Checked::False)
        );
        app.press("label:Reduce transparency").unwrap();
        app.wait(Duration::from_millis(100)).unwrap();
        assert_eq!(
            app.screen()
                .accessibility_state("label:Reduce transparency")
                .unwrap()
                .checked,
            Some(nsh_core::Checked::True)
        );
        assert_eq!(
            app.screen()
                .accessibility_state("label:Reduce motion")
                .unwrap()
                .checked,
            Some(nsh_core::Checked::False),
            "the two switches are independent"
        );
    }

    #[component]
    fn ShellHarness() -> impl IntoElement {
        let settings = signal(theme::Settings::default());
        let warning = signal(String::new());
        provide_context(settings);
        view()
            .flex_1()
            .child(shell_controls(settings, warning))
            .child(text(move || {
                format!(
                    "Saved terminal: {}",
                    settings
                        .get()
                        .terminal_app
                        .map_or("automatic", |app| app.bundle_id())
                )
            }))
    }

    /// The test Mac has Ghostty beside Terminal, which opens `.command` files.
    #[test]
    fn terminal_choice_names_automatic_and_lists_installed_terminals() {
        let mut app = Headless::start(EngineConfig {
            viewport: Size::new(px(850.), px(650.)),
            ..EngineConfig::new(Root::of::<ShellHarness>())
        })
        .expect("start shell settings");
        app.first_render().unwrap();
        app.wait_state("text:Automatic (Ghostty)").unwrap();
        app.press("label:Terminal").unwrap();
        app.wait_state("role:option[Terminal]").unwrap();
        assert!(app.screen().matches("role:option[Ghostty]").unwrap());
        assert!(!app.screen().matches("role:option[iTerm2]").unwrap());
        app.press("role:option[Terminal]").unwrap();
        app.wait_state("text:Saved terminal: com.apple.Terminal")
            .unwrap();
        // The menu fades out; its Terminal option is pressable until it closes.
        let closing = std::time::Instant::now();
        while app.screen().matches("role:option[Terminal]").unwrap() {
            assert!(
                closing.elapsed().as_secs() < 5,
                "the terminal menu stayed open"
            );
            app.wait(std::time::Duration::from_millis(25)).unwrap();
        }
        app.press("label:Terminal").unwrap();
        app.wait_state("role:option[Automatic (Ghostty)]").unwrap();
        app.press("role:option[Automatic (Ghostty)]").unwrap();
        app.wait_state("text:Saved terminal: automatic").unwrap();
    }

    #[test]
    fn narrow_settings_keeps_all_controls_reachable() {
        let mut app = start();
        app.set_viewport(Size::new(px(400.), px(650.))).unwrap();
        app.press("label:Appearance Dark").unwrap();
        app.wait_state("text:Saved choice: Dark / Default").unwrap();
        app.press("label:Theme Dracula").unwrap();
        app.wait_state("text:Saved choice: Dark / Dracula").unwrap();
        app.press("label:Appearance System").unwrap();
        app.wait_state("text:Saved choice: System / Default")
            .unwrap();
    }
}
