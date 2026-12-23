//! Namespace scope is committed only by an explicit choice, never by typing.
use crate::presentation::{TextStyle, Typeset};
use crate::{appearance, presentation::icon};
use nsh_core::{
    AccessibilityValue, Checked,
    element::{input, overlay, scroll},
    keymap::When,
    prelude::*,
};

const MAX_SUGGESTIONS: usize = 80;
const ROW_HEIGHT: f32 = 30.0;

pub fn summary(spaces: &[SharedString]) -> String {
    match spaces {
        [] => "All namespaces".into(),
        [only] => only.to_string(),
        [first, rest @ ..] => format!("{first} +{}", rest.len()),
    }
}

pub fn valid_namespace(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 63
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value.as_bytes()[value.len() - 1].is_ascii_alphanumeric()
}

/// Every query searches the complete suggestion set before mounting a bounded prefix.
pub fn ranked(query: &str) -> Vec<String> {
    let query = query.trim().to_ascii_lowercase();
    let mut names = kithscope_core::namespaces(2000)
        .into_iter()
        .filter(|name| name.contains(&query))
        .collect::<Vec<_>>();
    names.sort_unstable_by(|a, b| {
        (!a.starts_with(&query))
            .cmp(&(!b.starts_with(&query)))
            .then(a.cmp(b))
    });
    names
}

#[derive(Clone, PartialEq)]
struct Choice {
    value: String,
    title: String,
    manual: bool,
}

#[derive(Clone, Copy)]
pub struct Catalog(pub Signal<Vec<String>>);

fn choices_from(query: &str, mut names: Vec<String>) -> Vec<Choice> {
    let query = query.trim();
    let filter = query.to_ascii_lowercase();
    names.retain(|name| name.contains(&filter));
    // Reserve room for the exact query whether it's known or entered by name,
    // so a checkbox edit keeps the row visible even in a shortened list.
    let exact = valid_namespace(query).then(|| {
        let known = names.iter().position(|name| name == query);
        if let Some(index) = known {
            names.swap_remove(index);
        }
        Choice {
            value: query.into(),
            title: query.into(),
            manual: known.is_none(),
        }
    });
    names.sort_unstable();

    let mut options = Vec::new();
    if query.is_empty() {
        options.push(Choice {
            value: String::new(),
            title: "All namespaces".into(),
            manual: false,
        });
    }
    options.extend(
        names
            .into_iter()
            .take(MAX_SUGGESTIONS - options.len() - usize::from(exact.is_some()))
            .map(|name| Choice {
                title: name.clone(),
                value: name,
                manual: false,
            }),
    );
    if let Some(exact) = exact {
        let index = options.partition_point(|choice| choice.value < exact.value);
        options.insert(index, exact);
    }
    options
}

/// Focus within this long of the list becoming visible is restored focus.
const RESTORE_GRACE: std::time::Duration = std::time::Duration::from_millis(400);

pub fn namespace_picker(
    spaces: Signal<Vec<SharedString>>,
    on_commit: impl Fn() + Copy + 'static,
    on_focus: impl Fn() + Copy + 'static,
    is_active: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    namespace_picker_named(
        spaces,
        on_commit,
        on_focus,
        is_active,
        "Namespaces",
        "Namespace scope",
        "Namespace suggestions",
    )
}

/// Shared resource-scope picker, with distinct accessible names for its owner.
pub(crate) fn namespace_picker_named(
    spaces: Signal<Vec<SharedString>>,
    on_commit: impl Fn() + Copy + 'static,
    on_focus: impl Fn() + Copy + 'static,
    is_active: impl Fn() -> bool + Copy + 'static,
    field_label: &'static str,
    scope_label: &'static str,
    popup_label: &'static str,
) -> impl IntoElement {
    // A list may publish data while the user is typing. Rebind the picker
    // shortcuts only when the surface itself enters or leaves the workspace.
    let active = computed(is_active);
    let is_active = move || active.get();
    let open = signal(false);
    // Checkmarks update immediately; a short quiet period coalesces scope requests.
    let draft = signal(spaces.get_untracked());
    let all = signal(spaces.get_untracked().is_empty());
    let selection_error = signal(String::new());
    let pending = stored(None::<Spawned<()>>);
    effect(move || {
        if open.get() {
            let committed = spaces.get();
            all.set(committed.is_empty());
            draft.set(committed);
            selection_error.set(String::new());
        }
    });
    // Allocate the bounded native suggestion tree only when first needed, then
    // reuse it. Repeated popup recreation showed retained memory in native
    // lifecycle measurements. Hidden suggestions must remain inert, including
    // the overlay's independently registered outside-press callback.
    let popup_mounted = signal(false);
    effect(move || {
        if open.get() {
            popup_mounted.set(true);
        }
    });
    let focused = signal(false);
    let field_focused = signal(false);
    let query = signal(String::new());
    let highlighted = signal(0usize);
    let composing = signal(false);
    let anchor = element_ref();
    let field = element_ref();
    // When the list last became visible; focus arriving with it is restored.
    let active_since = stored(None::<std::time::Instant>);
    let list = element_ref();
    field.on_focus_in(move || field_focused.set(true));
    field.on_focus_out(move || field_focused.set(false));
    let placeholder = signal(summary(&spaces.get_untracked()));
    effect(move || {
        let current = spaces.get();
        if !field_focused.get() {
            placeholder.set(summary(&current));
        }
    });
    let catalog = use_context::<Catalog>();
    let options = computed(move || {
        let mut names = catalog.map_or_else(|| ranked(""), |c| c.0.get());
        for name in spaces.get().iter() {
            if !names.iter().any(|known| known == name.as_ref()) {
                names.push(name.to_string());
            }
        }
        choices_from(&query.get(), names)
    });
    let commit = move || {
        if !is_active() || (!all.get() && draft.with(Vec::is_empty)) {
            return;
        }
        let next = if all.get() { Vec::new() } else { draft.get() };
        if next != spaces.get_untracked() {
            spaces.set(next);
            on_commit();
        }
    };
    let flush = move || {
        if let Some(task) = pending.replace(None) {
            task.cancel();
            commit();
        }
    };
    let schedule = move || {
        if let Some(task) = pending.replace(None) {
            task.cancel();
        }
        pending.replace(Some(set_timeout(
            std::time::Duration::from_millis(150),
            move || {
                pending.replace(None);
                commit();
            },
        )));
    };
    let close = move || {
        flush();
        open.set(false);
        field_focused.set(false);
        query.set(String::new());
        highlighted.set(0);
    };
    // Treat the input and its popup as one focus region. A raw input Blur
    // callback can arrive after a newer focus/change event, and also occurs
    // when focus moves to a control inside the popup. The core's focus-within
    // observer reconciles platform focus state at the end of the commit round;
    // only leaving this complete region cancels an uncommitted search.
    anchor.on_focus_in(move || {
        if !is_active() {
            return;
        }
        // A click or Tab into the field opens the list (AppKit gives the click
        // to the field, so focus is the click). Focus restored as the list
        // becomes visible does not: that is not the user entering the field.
        focused.set(true);
        on_focus();
        let settled = active_since
            .get()
            .is_some_and(|since| since.elapsed() >= RESTORE_GRACE);
        if settled && !open.get() {
            query.set(String::new());
            highlighted.set(0);
            open.set(true);
        }
    });
    anchor.on_focus_out(move || {
        focused.set(false);
        close();
    });
    effect(move || {
        let active = is_active();
        if active != active_since.get().is_some() {
            active_since.replace(active.then(std::time::Instant::now));
        }
    });
    effect(move || {
        if !is_active() {
            // The list can stay mounted behind Settings or expanded details.
            // Release its popup and keys without blurring the new destination.
            focused.set(false);
            close();
        }
    });
    let choose = move |value: String, additive: bool| {
        // Retained native rows can have a callback already in flight when the
        // popup closes. Visibility prevents new input; this guards late input.
        if !is_active() || !open.get() {
            return;
        }
        if additive {
            field_focused.set(true);
            field.focus();
            selection_error.set(String::new());
            if value.is_empty() {
                all.set(true);
                draft.set(Vec::new());
                schedule();
                return;
            }
            let mut current = if all.get() {
                // All is a wildcard, including namespaces not yet enumerated.
                // An exception becomes an explicit, bounded known selection.
                let names = catalog.map_or_else(|| ranked(""), |c| c.0.get());
                let remaining = names
                    .into_iter()
                    .filter(|n| n != &value)
                    .map(SharedString::from)
                    .collect::<Vec<_>>();
                if remaining.is_empty() {
                    selection_error
                        .set("Select at least one namespace, or choose All namespaces.".into());
                    return;
                }
                if remaining.len() > 32 {
                    selection_error.set("Choose up to 32 namespaces, or use All namespaces. Click a name to select just one.".into());
                    return;
                }
                all.set(false);
                draft.set(remaining);
                schedule();
                return;
            } else {
                draft.get()
            };
            if let Some(index) = current.iter().position(|name| name.as_ref() == value) {
                current.remove(index);
            } else {
                if current.len() >= 32 {
                    selection_error
                        .set("Choose up to 32 namespaces, or use All namespaces.".into());
                    return;
                }
                current.push(value.into());
            }
            if current.is_empty() {
                selection_error
                    .set("Select at least one namespace, or choose All namespaces.".into());
                return;
            }
            draft.set(current);
            schedule();
        } else {
            if let Some(task) = pending.replace(None) {
                task.cancel();
            }
            let next = if value.is_empty() {
                Vec::new()
            } else {
                vec![value.into()]
            };
            if spaces.get_untracked() != next {
                spaces.set(next);
                on_commit();
            }
            close();
            focused.set(false);
            field.blur();
        }
    };
    effect(move || {
        // Keep this binding stable across closing the suggestions after a
        // choice. Replacing it on `open` changes can leave an already delivered
        // platform keymap referring to the just-disposed Escape handler.
        if !is_active() || !focused.get() || composing.get() {
            return;
        }
        on_key_with(
            "escape",
            KeyOptions {
                when: When::Always,
                repeat: false,
                ..Default::default()
            },
            move |_| {
                close();
                // Relinquish our shortcuts immediately. Programmatic focus
                // may not have produced a native focus-within transition, so
                // waiting for a later Blur can leave Escape owned forever.
                focused.set(false);
                field.blur();
            },
        );
    });
    effect(move || {
        if !is_active() || open.get() || composing.get() || !field_focused.get() {
            return;
        }
        on_key_with(
            "down",
            KeyOptions {
                when: When::Always,
                repeat: false,
                ..Default::default()
            },
            move |_| {
                query.set(String::new());
                highlighted.set(0);
                open.set(true);
            },
        );
    });
    effect(move || {
        if !is_active() || !open.get() || composing.get() {
            return;
        }
        if !field_focused.get() {
            return;
        }
        for key in ["down", "up"] {
            on_key_with(
                key,
                KeyOptions {
                    when: When::Always,
                    repeat: true,
                    ..Default::default()
                },
                move |_| {
                    let len = options.with(Vec::len);
                    if len == 0 {
                        return;
                    }
                    let next = if key == "down" {
                        (highlighted.get() + 1) % len
                    } else {
                        (highlighted.get() + len - 1) % len
                    };
                    highlighted.set(next);
                    list.scroll_to(
                        Point::new(px(0.), px((next.saturating_sub(5)) as f32 * ROW_HEIGHT)),
                        false,
                    );
                },
            );
        }
        for (key, additive) in [("enter", false), ("space", true), ("shift+enter", true)] {
            on_key_with(
                key,
                KeyOptions {
                    when: When::Always,
                    repeat: false,
                    ..Default::default()
                },
                move |_| {
                    if let Some(option) =
                        options.with(|items| items.get(highlighted.get()).cloned())
                    {
                        choose(option.value, additive);
                    }
                },
            );
        }
    });
    view()
        .element_ref(&anchor)
        .role(AccessibilityRole::Combobox)
        .label(scope_label)
        .accessibility_state(move || AccessibilityState {
            expanded: Some(open.get()),
            ..Default::default()
        })
        .accessibility_value(move || {
            Some(AccessibilityValue {
                text: Some(summary(&spaces.get()).into()),
                ..Default::default()
            })
        })
        .w(move || {
            px(
                if use_context::<Signal<f32>>().is_some_and(|w| w.get() < 850.) {
                    140.
                } else {
                    184.
                },
            )
        })
        .h(px(28.))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(7.))
        .px(px(9.))
        .text_color(appearance::muted())
        .child(icon("folder"))
        .child(
            input()
                .element_ref(&field)
                .flex_1()
                .min_w(px(0.))
                .h(px(26.))
                .typeset(TextStyle::Caption)
                .text_color(appearance::text())
                .label(field_label)
                .hint(move || {
                    format!(
                        "Current scope: {}. Type to search; Enter selects one. Space toggles namespaces. Changes update the list automatically.",
                        summary(&spaces.get())
                    )
                })
                // Changing an AppKit field's placeholder as it gains focus
                // refreshes its field editor and can immediately end editing.
                // Menu visibility must not change the editor's configuration.
                .placeholder(placeholder)
                .placeholder_color(move || nsh_core::element::color(appearance::text()))
                .value(query)
                .on_press(move || {
                    if is_active() && !open.get() {
                        focused.set(true);
                        field_focused.set(true);
                        query.set(String::new());
                        highlighted.set(0);
                        open.set(true);
                        on_focus();
                    }
                })
                .on_focus(move || {
                    // Reconciled focus-within owns entry. A late raw native
                    // Focus callback after a choice must not reopen the popup.
                })
                .on_change(move |value: &str| {
                    field_focused.set(true);
                    if !is_active() {
                        return;
                    }
                    focused.set(true);
                    query.set(value.to_owned());
                    // Keep the first suggestion as the default keyboard
                    // target when a manually entered name sorts ahead of it.
                    highlighted.set(options.with(|items| {
                        items.iter().position(|option| !option.manual).unwrap_or(0)
                    }));
                    open.set(true);
                    list.scroll_to(Point::new(px(0.), px(0.)), false);
                })
                .on_composition_change(move |value: &Composition| composing.set(value.composing)),
        )
        .child(
            view()
                .w(px(16.))
                .h(px(24.))
                .justify_center()
                .items_center()
                .role(AccessibilityRole::Button)
                .label("Show namespace suggestions")
                .focusable(false)
                .on_press(move || {
                    if !is_active() {
                        return;
                    }
                    // Opening is idempotent: native input focus can arrive before
                    // this same pointer release. Never toggle that new popup shut.
                    on_focus();
                    if !open.get() {
                        query.set(String::new());
                        highlighted.set(0);
                        open.set(true);
                    }
                    focused.set(true);
                    field_focused.set(true);
                    field.focus();
                })
                .child(icon("chevron-down")),
        )
        .child(when(
            move || popup_mounted.get(),
            move || {
                // An ordinary hidden parent detaches the overlay host without
                // deleting its native descendants. Reopening reinserts it on
                // top and restores its outside listener, just like a new popup.
                let popup = overlay()
                    .anchor_content(&anchor)
                    .placement(Placement::Bottom)
                    .align(Align::Start)
                    .offset(px(5.))
                    .margin(px(8.))
                    .w(px(320.))
                    // The shared menu surface (frosted, 12pt, deep shadow).
                    .app_class(crate::presentation::popup_motion_class)
                    .label(popup_label)
                    .on_press_outside(move |_: &Point<Points>| {
                        if open.get() && is_active() {
                            close();
                            focused.set(false);
                            field.blur();
                        }
                    })
                    .child(
                        scroll()
                            .element_ref(&list)
                            .h(move || {
                                px((options.with(Vec::len) as f32 * ROW_HEIGHT).clamp(30., 300.))
                            })
                            .child(dynamic(move || {
                                Some(view().children(options.get().into_iter().enumerate().map(
                                    move |(index, option)| {
                                        let value = option.value.clone();
                                        let checked_value = option.value.clone();
                                        let clicked_value = option.value.clone();
                                        let all_choice = option.value.is_empty();
                                        let selected = computed(move || {
                                            draft.with(|names| {
                                                if all.get() {
                                                    true
                                                } else if checked_value.is_empty() {
                                                    false
                                                } else {
                                                    names
                                                        .iter()
                                                        .any(|name| name.as_ref() == checked_value)
                                                }
                                            })
                                        });
                                        view()
                                            .h(px(ROW_HEIGHT))
                                            .flex_row()
                                            .items_center()
                                            .gap(px(7.))
                                            .px(px(8.))
                                            .bg(move || {
                                                if highlighted.get() == index {
                                                    appearance::hover()
                                                } else {
                                                    appearance::raised()
                                                }
                                            })
                                            .child(
                                                view()
                                                    .w(px(18.))
                                                    .h(px(18.))
                                                    .rounded(px(3.))
                                                    .border_1()
                                                    .border_color(appearance::border())
                                                    .bg(move || if selected.get() { appearance::selection() } else { appearance::raised() })
                                                    .text_color(move || {
                                                        if selected.get() {
                                                            appearance::selection_text()
                                                        } else {
                                                            appearance::muted()
                                                        }
                                                    })
                                                    .role(AccessibilityRole::Checkbox)
                                                    .label(format!("Toggle {}", option.title))
                                                    .accessibility_state(move || {
                                                        AccessibilityState {
                                                            checked: Some(if all_choice && !all.get() && !draft.with(Vec::is_empty) {
                                                                Checked::Mixed
                                                            } else if selected.get() {
                                                                Checked::True
                                                            } else {
                                                                Checked::False
                                                            }),
                                                            ..Default::default()
                                                        }
                                                    })
                                                    .focusable(false)
                                                    .on_press(move || {
                                                        choose(value.clone(), true);
                                                    })
                                                    .child(when(
                                                        move || selected.get(),
                                                        || icon("check"),
                                                    ))
                                                    .child(when(move || all_choice && !all.get() && !draft.with(Vec::is_empty), || icon("minus"))),
                                            )
                                            .child(
                                                view()
                                                    .flex_1()
                                                    .h_full()
                                                    .flex_row()
                                                    .items_center()
                                                    .role(AccessibilityRole::Button)
                                                    .label(option.title.clone())
                                                    .focusable(false)
                                                    .on_press(move |event: &PressEvent| {
                                                        choose(
                                                            clicked_value.clone(),
                                                            event.modifiers.cmd
                                                                || event.modifiers.ctrl
                                                                || event.modifiers.shift,
                                                        )
                                                    })
                                                    .child(
                                                        text(option.title)
                                                            .typeset(TextStyle::Caption)
                                                            .text_color(appearance::text()),
                                                    )
                                                    .child(view().flex_1())
                                                    .child(option.manual.then(|| {
                                                        text("Enter by name")
                                                            .typeset(TextStyle::Meta)
                                                            .text_color(appearance::muted())
                                                    })),
                                            )
                                    },
                                )))
                            })),
                    )
                    .child(dynamic(move || {
                        options.with(Vec::is_empty).then(|| {
                            view().p(px(12.)).child(
                                text("No matching namespaces")
                                    .typeset(TextStyle::Caption)
                                    .text_color(appearance::muted()),
                            )
                        })
                    }))
                    // The footer appears only when it has something to say: a
                    // shortened list or a selection limit.
                    .child(dynamic(move || {
                        let query = query.get().to_ascii_lowercase();
                        let total = catalog.map_or_else(
                            || ranked(&query).len(),
                            |catalog| {
                                catalog.0.with(|names| {
                                    names
                                        .iter()
                                        .filter(|name| name.to_ascii_lowercase().contains(&query))
                                        .count()
                                })
                            },
                        );
                        let error = selection_error.get();
                        (total >= MAX_SUGGESTIONS || !error.is_empty()).then(|| {
                            view()
                                .border_t_1()
                                .border_color(appearance::border())
                                .px(px(10.))
                                .py(px(8.))
                                .gap(px(4.))
                                .child((total >= MAX_SUGGESTIONS).then(|| {
                                    text(format!("First {MAX_SUGGESTIONS} of {total} · Type to filter"))
                                        .typeset(TextStyle::Meta)
                                        .text_color(appearance::muted())
                                }))
                                .child((!error.is_empty()).then(|| {
                                    text(error).typeset(TextStyle::Meta).text_color(appearance::warning())
                                }))
                        })
                    }));
                view()
                    .absolute()
                    .w(px(0.))
                    .h(px(0.))
                    .style_when(move || !open.get(), |s| s.hidden())
                    .child(popup)
            },
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_wait::StateWait;
    use nsh_engine::EngineConfig;
    use nsh_testing::Headless;

    #[component]
    fn PickerHarness() -> impl IntoElement {
        provide_context(Catalog(signal(vec![
            "payments".into(),
            "kube-system".into(),
            "team-1999".into(),
        ])));
        let spaces = signal(Vec::<SharedString>::new());
        let commits = signal(0usize);
        view()
            .p(px(12.))
            .child(
                view()
                    .label("Outside picker")
                    .on_press(|| {})
                    .child(text("Outside picker")),
            )
            .child(namespace_picker(
                spaces,
                move || commits.update(|n| *n += 1),
                || {},
                || true,
            ))
            .child(text(move || format!("Scope: {}", summary(&spaces.get()))))
            .child(text(move || format!("Commits: {}", commits.get())))
            .child(input().label("Other field"))
    }

    #[component]
    fn PickerEscapeHarness() -> impl IntoElement {
        provide_context(Catalog(signal(vec![
            "payments".into(),
            "kube-system".into(),
            "team-1999".into(),
        ])));
        let spaces = signal(Vec::<SharedString>::new());
        let outer_escapes = signal(0usize);
        let active = signal(true);
        on_key_with(
            "escape",
            KeyOptions {
                when: When::NotEditing,
                repeat: false,
                ..Default::default()
            },
            move |_| outer_escapes.update(|count| *count += 1),
        );
        view()
            .p(px(12.))
            .child(
                view()
                    .label("Hide picker")
                    .role(AccessibilityRole::Button)
                    .on_press(move || active.set(false))
                    .child(text("Hide picker")),
            )
            .child(
                view()
                    .style_when(move || !active.get(), |s| s.invisible())
                    .child(namespace_picker(spaces, || {}, || {}, move || active.get())),
            )
            .child(text(move || format!("Scope: {}", summary(&spaces.get()))))
            .child(text(move || {
                format!("Outer escapes: {}", outer_escapes.get())
            }))
            .child(input().label("Other field"))
    }

    fn start_escape_harness() -> (Headless, nsh_core::NodeId) {
        use std::sync::{Arc, Mutex};
        let config = EngineConfig {
            viewport: Size::new(px(600.), px(500.)),
            environment: nsh_core::platform::Environment {
                os: nsh_core::platform::Os::MacOs,
                ..Default::default()
            },
            ..EngineConfig::new(crate::test_window::root::<PickerEscapeHarness>())
        };
        let mut app = Headless::start(config).expect("start escape ownership harness");
        let input_id = Arc::new(Mutex::new(None));
        let observed = input_id.clone();
        app.observe(move |_, batch| {
            for item in &batch.items {
                if let nsh_core::MountItem::ViewProps { id, props } = item
                    && props.accessibility.label.as_deref() == Some("Namespaces")
                {
                    *observed.lock().unwrap() = Some(*id);
                }
            }
        });
        app.first_render().unwrap();
        let id = input_id.lock().unwrap().expect("namespace input mounted");
        (app, id)
    }

    fn start() -> Headless {
        let config = EngineConfig {
            viewport: Size::new(px(600.), px(500.)),
            environment: nsh_core::platform::Environment {
                os: nsh_core::platform::Os::MacOs,
                ..Default::default()
            },
            ..EngineConfig::new(crate::test_window::root::<PickerHarness>())
        };
        let mut app = Headless::start(config).expect("start namespace picker harness");
        app.first_render().unwrap();
        app
    }

    #[test]
    fn reused_popup_is_hidden_when_closed_and_rejects_late_choice_events() {
        use std::sync::{Arc, Mutex};
        let mut app = start();
        let labels = Arc::new(Mutex::new(Vec::new()));
        let deleted = Arc::new(Mutex::new(Vec::new()));
        let observed_labels = labels.clone();
        let observed_deleted = deleted.clone();
        let attachment = Arc::new(Mutex::new(Vec::new()));
        let observed_attachment = attachment.clone();
        let checked = Arc::new(Mutex::new(Vec::new()));
        let observed_checked = checked.clone();
        app.observe(move |_, batch| {
            for item in &batch.items {
                match item {
                    nsh_core::MountItem::ViewProps { id, props } => {
                        if props.accessibility.label.as_deref() == Some("Toggle payments") {
                            observed_checked
                                .lock()
                                .unwrap()
                                .push(props.accessibility.state.checked);
                        }
                        if let Some(label) = &props.accessibility.label
                            && matches!(label.as_ref(), "Namespace suggestions" | "payments")
                        {
                            observed_labels
                                .lock()
                                .unwrap()
                                .push((*id, label.to_string()));
                        }
                    }
                    nsh_core::MountItem::Delete { id } => {
                        observed_deleted.lock().unwrap().push(*id);
                    }
                    nsh_core::MountItem::Remove { id } => {
                        observed_attachment.lock().unwrap().push((*id, false));
                    }
                    nsh_core::MountItem::Insert { child, .. } => {
                        observed_attachment.lock().unwrap().push((*child, true));
                    }
                    _ => {}
                }
            }
        });
        assert!(!app.screen().matches("label:Namespace suggestions").unwrap());
        app.press("label:Show namespace suggestions").unwrap();
        app.wait_state("label:payments").unwrap();
        let first = labels.lock().unwrap().clone();
        let popup_id = first
            .iter()
            .find(|(_, label)| label == "Namespace suggestions")
            .unwrap()
            .0;
        let choice_id = first
            .iter()
            .find(|(_, label)| label == "payments")
            .unwrap()
            .0;
        for _ in 0..3 {
            app.press_key("escape").unwrap();
            app.wait_for_gone(
                "label:Namespace suggestions",
                std::time::Duration::from_secs(2),
            )
            .unwrap();
            assert!(!app.screen().matches("label:payments").unwrap());
            // The native nodes still exist. A press delivered after dismissal
            // must not commit an invisible option just because its ID is valid.
            app.engine().control().dispatch_event(
                choice_id,
                nsh_core::EventKind::Press,
                nsh_core::EventPayload::Press(PressEvent::default()),
            );
            assert!(app.settle());
            assert!(app.shows("Scope: All namespaces"));
            app.type_text("label:Other field", "x").unwrap();
            app.press("label:Show namespace suggestions").unwrap();
            app.wait_state("label:payments").unwrap();
        }
        // A checkbox change applies itself shortly after (150ms), with the popup
        // still open; wait for each state rather than racing that timer.
        let without_payments = "Scope: kube-system +1";
        let settled =
            |app: &mut Headless, without: bool, want: Checked| {
                app.wait_until(
                    "scope applied",
                    std::time::Duration::from_secs(2),
                    |screen| {
                        screen.texts().iter().any(|t| {
                            t.starts_with("Scope: ") && (*t == without_payments) == without
                        }) && checked.lock().unwrap().last() == Some(&Some(want))
                    },
                )
                .unwrap();
            };
        app.press("label:Toggle payments").unwrap();
        settled(&mut app, true, Checked::False);
        assert!(app.screen().matches("label:Namespace suggestions").unwrap());
        app.press("label:Toggle payments").unwrap();
        settled(&mut app, false, Checked::True);
        let popup_attachment = attachment
            .lock()
            .unwrap()
            .iter()
            .filter(|(id, _)| *id == popup_id)
            .map(|(_, attached)| *attached)
            .collect::<Vec<_>>();
        assert_eq!(
            popup_attachment,
            [true, false, true, false, true, false, true]
        );
        assert!(!deleted.lock().unwrap().contains(&popup_id));
        assert!(!deleted.lock().unwrap().contains(&choice_id));
        assert!(labels.lock().unwrap().iter().all(|(id, label)| {
            *id == if label == "payments" {
                choice_id
            } else {
                popup_id
            }
        }));
        app.press("label:payments").unwrap();
        app.wait_state("text:Scope: payments").unwrap();
        app.wait_for_gone(
            "label:Namespace suggestions",
            std::time::Duration::from_secs(2),
        )
        .unwrap();
    }

    #[test]
    fn typing_cancelling_and_committing_keep_scope_honest() {
        let mut app = start();
        app.type_text("label:Namespaces", "pay").unwrap();
        app.wait_state("label:payments").unwrap();
        assert!(app.shows("Scope: All namespaces"));
        app.press_key("escape").unwrap();
        assert!(app.shows("Scope: All namespaces"));
        assert_eq!(
            app.screen().input_text("label:Namespaces").unwrap(),
            Some("")
        );
        app.type_text("label:Namespaces", "pay").unwrap();
        app.press("label:payments").unwrap();
        app.wait_state("text:Scope: payments").unwrap();
        assert_eq!(
            app.screen().input_text("label:Namespaces").unwrap(),
            Some("")
        );
        app.type_text("label:Namespaces", "kube").unwrap();
        app.press("label:Toggle kube-system").unwrap();
        assert!(app.shows("Scope: payments"));
        app.wait_state("text:Scope: payments +1").unwrap();
        app.press_key("escape").unwrap();
        assert_eq!(
            app.screen().input_text("label:Namespaces").unwrap(),
            Some("")
        );
    }

    #[test]
    fn explicit_enter_accepts_an_unlisted_valid_namespace() {
        let mut app = start();
        app.type_text("label:Namespaces", "private-team").unwrap();
        assert!(app.shows("Scope: All namespaces"));
        app.press_key("enter").unwrap();
        app.wait_state("text:Scope: private-team").unwrap();
        assert_eq!(
            app.screen().input_text("label:Namespaces").unwrap(),
            Some("")
        );
    }

    #[test]
    fn checking_an_unlisted_namespace_keeps_the_filtered_order() {
        let mut app = start();
        app.type_text("label:Namespaces", "team-1999").unwrap();
        app.press_key("enter").unwrap();
        app.wait_state("text:Scope: team-1999").unwrap();

        app.type_text("label:Namespaces", "team-199").unwrap();
        app.wait_state("text:Enter by name").unwrap();
        let assert_order = |app: &Headless| {
            let texts = app.screen().texts();
            let position = |name| texts.iter().position(|text| *text == name).unwrap();
            assert!(position("team-199") < position("team-1999"), "{texts:?}");
        };
        assert_order(&app);
        app.press("label:Toggle team-199").unwrap();
        app.wait_state("text:Scope: team-1999 +1").unwrap();
        assert_order(&app);
        app.press("label:Toggle team-199").unwrap();
        app.wait_for_gone(
            "text:Scope: team-1999 +1",
            std::time::Duration::from_secs(2),
        )
        .unwrap();
        assert_order(&app);
    }

    #[test]
    fn keyboard_toggle_stays_open_then_enter_commits_one_scope() {
        let mut app = start();
        app.type_text("label:Namespaces", "pay").unwrap();
        app.press_key("space").unwrap();
        assert!(app.shows("Scope: All namespaces"));
        assert_eq!(
            app.screen().input_text("label:Namespaces").unwrap(),
            Some("pay")
        );
        app.press_key("space").unwrap();
        app.wait_state("text:Scope: All namespaces").unwrap();
        app.press_key("enter").unwrap();
        app.wait_state("text:Scope: payments").unwrap();
        assert_eq!(
            app.screen().input_text("label:Namespaces").unwrap(),
            Some("")
        );
        app.type_text("label:Namespaces", "team-1999").unwrap();
        app.wait_state("label:team-1999").unwrap();
        app.press_key("enter").unwrap();
        app.wait_state("text:Scope: team-1999").unwrap();
    }

    #[test]
    fn moving_focus_outside_discards_query_and_releases_list_shortcuts() {
        let mut app = start();
        app.type_text("label:Namespaces", "pay").unwrap();
        app.wait_state("label:Namespace suggestions").unwrap();
        app.type_text("label:Other field", "x").unwrap();
        app.wait_for_gone(
            "label:Namespace suggestions",
            std::time::Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(
            app.screen().input_text("label:Namespaces").unwrap(),
            Some("")
        );
        assert_eq!(
            app.screen().input_text("label:Other field").unwrap(),
            Some("x")
        );
        app.press_key("space").unwrap();
        assert!(app.shows("Scope: All namespaces"));
    }

    #[test]
    fn selecting_all_after_a_single_namespace_commits_before_escape() {
        let mut app = start();
        app.clear("label:Namespaces").unwrap();
        app.type_text("label:Namespaces", "payments").unwrap();
        app.press("label:payments").unwrap();
        app.press_key("escape").unwrap();
        app.wait_state("text:Scope: payments").unwrap();
        app.press("label:Show namespace suggestions").unwrap();
        app.press("label:All namespaces").unwrap();
        app.press_key("escape").unwrap();
        app.wait_state("text:Scope: All namespaces").unwrap();
    }

    #[test]
    fn escape_releases_optimistic_focus_without_a_native_focus_notification() {
        let (mut app, input_id) = start_escape_harness();
        // Model a text callback without a preceding platform Focus/state
        // notification. The app opens suggestions optimistically, but no
        // focus-within transition exists for a later blur to undo.
        app.engine().control().dispatch_event(
            input_id,
            nsh_core::EventKind::ChangeText,
            nsh_core::EventPayload::Text {
                text: "pay".into(),
                count: 1,
            },
        );
        app.wait_state("label:payments").unwrap();
        app.press_key("escape").unwrap();
        app.wait_for_gone(
            "label:Namespace suggestions",
            std::time::Duration::from_secs(2),
        )
        .unwrap();
        assert!(app.shows("Outer escapes: 0"));
        assert!(app.shows("Scope: All namespaces"));
        app.press_key("escape").unwrap();
        app.wait_state("text:Outer escapes: 1").unwrap();
    }

    #[test]
    fn selection_releases_escape_to_the_outer_surface() {
        let (mut app, _) = start_escape_harness();
        app.type_text("label:Namespaces", "payments").unwrap();
        app.press("label:payments").unwrap();
        app.wait_state("text:Scope: payments").unwrap();
        app.press_key("escape").unwrap();
        assert!(app.shows("Outer escapes: 1"));
        app.press_key("escape").unwrap();
        app.wait_state("text:Outer escapes: 2").unwrap();
        assert!(app.shows("Scope: payments"));
    }

    #[test]
    fn inactive_picker_releases_keys_even_without_native_focus_notifications() {
        let (mut app, input_id) = start_escape_harness();
        app.engine().control().dispatch_event(
            input_id,
            nsh_core::EventKind::ChangeText,
            nsh_core::EventPayload::Text {
                text: "pay".into(),
                count: 1,
            },
        );
        app.wait_state("label:payments").unwrap();
        app.press("label:Hide picker").unwrap();
        app.wait_for_gone(
            "label:Namespace suggestions",
            std::time::Duration::from_secs(2),
        )
        .unwrap();
        // A callback already in flight must not reopen a hidden picker or
        // reinstall its shortcuts after the route transition.
        app.engine().control().dispatch_event(
            input_id,
            nsh_core::EventKind::ChangeText,
            nsh_core::EventPayload::Text {
                text: "payments".into(),
                count: 2,
            },
        );
        assert!(app.settle(), "inactive callback processed by the engine");
        app.press_key("down").unwrap();
        app.press_key("enter").unwrap();
        app.press_key("space").unwrap();
        assert!(app.shows("Scope: All namespaces"));
        app.press_key("escape").unwrap();
        app.wait_state("text:Outer escapes: 1").unwrap();
    }

    #[test]
    fn late_raw_blur_does_not_remove_escape_from_the_focused_picker() {
        let (mut app, input_id) = start_escape_harness();
        app.type_text("label:Namespaces", "pay").unwrap();
        app.wait_state("label:payments").unwrap();
        // A delayed raw Blur is not a new platform focus-state transition.
        // The reconciled focus region still owns the current input.
        app.engine().control().dispatch_event(
            input_id,
            nsh_core::EventKind::Blur,
            nsh_core::EventPayload::None,
        );
        assert!(app.settle(), "late blur processed by the engine");
        app.press_key("escape").unwrap();
        app.wait_for_gone(
            "label:Namespace suggestions",
            std::time::Duration::from_secs(2),
        )
        .unwrap();
        assert!(app.shows("Outer escapes: 0"));
        assert!(app.shows("Scope: All namespaces"));
        app.press_key("escape").unwrap();
        app.wait_state("text:Outer escapes: 1").unwrap();
    }

    #[test]
    fn duplicate_focus_after_selection_stays_closed_but_real_reentry_opens() {
        let (mut app, input_id) = start_escape_harness();
        app.press("label:Show namespace suggestions").unwrap();
        app.wait_state("label:payments").unwrap();
        app.press("label:payments").unwrap();
        app.wait_state("text:Scope: payments").unwrap();
        app.wait_for_gone(
            "label:Namespace suggestions",
            std::time::Duration::from_secs(2),
        )
        .unwrap();
        // Native focus notifications may arrive after selection has already
        // closed the popup. No new focus-state transition happened here.
        for _ in 0..2 {
            app.engine().control().dispatch_event(
                input_id,
                nsh_core::EventKind::Focus,
                nsh_core::EventPayload::None,
            );
        }
        assert!(app.settle(), "duplicate focus notifications processed");
        app.wait_for_gone(
            "label:Namespace suggestions",
            std::time::Duration::from_secs(2),
        )
        .unwrap();
        assert!(app.shows("Scope: payments"));
        assert_eq!(
            app.screen().input_text("label:Namespaces").unwrap(),
            Some("")
        );
        // Past the grace in which focus arriving with the list is a restore.
        std::thread::sleep(RESTORE_GRACE);
        // A real keyboard departure changes the reconciled focus region.
        app.type_text("label:Other field", "x").unwrap();
        assert_eq!(
            app.screen().input_text("label:Other field").unwrap(),
            Some("x")
        );
        app.press_key("shift+tab").unwrap();
        app.wait_state("label:Namespace suggestions").unwrap();
        app.wait_state("label:All namespaces").unwrap();
        assert!(app.shows("Scope: payments"));
    }

    #[test]
    fn selected_scope_reopens_on_click_and_outside_press_blurs_without_another_focus_target() {
        let mut app = start();
        app.type_text("label:Namespaces", "payments").unwrap();
        app.press("label:payments").unwrap();
        app.wait_state("text:Scope: payments").unwrap();
        app.wait_for_gone(
            "label:Namespace suggestions",
            std::time::Duration::from_secs(2),
        )
        .unwrap();
        app.press_key("k").unwrap();
        assert_eq!(
            app.screen().input_text("label:Namespaces").unwrap(),
            Some("")
        );
        app.press("label:Namespaces").unwrap();
        app.wait_state("label:Namespace suggestions").unwrap();
        app.press_key("k").unwrap();
        app.wait_state("label:kube-system").unwrap();
        app.press("label:Outside picker").unwrap();
        app.wait_for_gone(
            "label:Namespace suggestions",
            std::time::Duration::from_secs(2),
        )
        .unwrap();
        app.press_key("x").unwrap();
        assert_eq!(
            app.screen().input_text("label:Namespaces").unwrap(),
            Some("")
        );
        assert!(app.shows("Scope: payments"));
    }

    #[test]
    fn escape_dismisses_the_picker_and_flushes_the_latest_checkbox_selection() {
        let mut app = start();
        app.press("label:Show namespace suggestions").unwrap();
        app.press("label:Toggle payments").unwrap();
        app.press_key("escape").unwrap();
        app.wait_for_gone(
            "label:Namespace suggestions",
            std::time::Duration::from_secs(2),
        )
        .unwrap();
        app.wait_state("text:Scope: kube-system +1").unwrap();
        app.wait_state("text:Commits: 1").unwrap();
    }

    #[test]
    fn opening_from_an_already_focused_trigger_is_idempotent() {
        let mut app = start();
        app.press("label:Show namespace suggestions").unwrap();
        app.press("label:Show namespace suggestions").unwrap();
        app.wait_state("label:Namespace suggestions").unwrap();
        app.press("label:Namespaces").unwrap();
        app.wait_state("label:Namespace suggestions").unwrap();
        app.press_key("escape").unwrap();
        assert!(!app.screen().matches("label:Namespace suggestions").unwrap());
    }

    #[test]
    fn checkbox_changes_apply_automatically_and_all_checks_every_namespace() {
        use std::sync::{Arc, Mutex};
        let mut app = start();
        let checked = Arc::new(Mutex::new(std::collections::BTreeMap::new()));
        let observed = checked.clone();
        app.observe(move |_, batch| {
            for item in &batch.items {
                if let nsh_core::MountItem::ViewProps { props, .. } = item
                    && let Some(label) = &props.accessibility.label
                    && label.starts_with("Toggle ")
                {
                    observed
                        .lock()
                        .unwrap()
                        .insert(label.to_string(), props.accessibility.state.checked);
                }
            }
        });
        app.press("label:Show namespace suggestions").unwrap();
        app.wait_state("label:payments").unwrap();
        for label in ["All namespaces", "payments", "kube-system", "team-1999"] {
            assert_eq!(
                checked.lock().unwrap().get(&format!("Toggle {label}")),
                Some(&Some(Checked::True))
            );
        }
        app.press("label:Toggle kube-system").unwrap();
        // The popup no longer prints a selected count; the checkboxes say it.
        for _ in 0..40 {
            if checked.lock().unwrap().get("Toggle kube-system") == Some(&Some(Checked::False)) {
                break;
            }
            app.wait(std::time::Duration::from_millis(50)).unwrap();
        }
        assert!(app.shows("Scope: All namespaces"));
        assert!(app.shows("Commits: 0"));
        assert_eq!(
            checked.lock().unwrap().get("Toggle All namespaces"),
            Some(&Some(Checked::Mixed))
        );
        assert_eq!(
            checked.lock().unwrap().get("Toggle kube-system"),
            Some(&Some(Checked::False))
        );
        app.wait_state("text:Scope: payments +1").unwrap();
        app.wait_state("text:Commits: 1").unwrap();
        app.press("label:Namespaces").unwrap();
        app.wait_state("label:kube-system").unwrap();
        app.press("label:Toggle kube-system").unwrap();
        app.press_key("escape").unwrap();
        app.wait_state("text:Scope: payments +2").unwrap();
        app.wait_state("text:Commits: 2").unwrap();
    }

    #[test]
    fn summary_reports_the_actual_scope() {
        assert_eq!(summary(&[]), "All namespaces");
        assert_eq!(summary(&["payments".into()]), "payments");
        assert_eq!(
            summary(&["payments".into(), "kube-system".into()]),
            "payments +1"
        );
    }
    #[test]
    fn query_sorts_matches_and_searches_the_full_catalog() {
        let choices = |query| choices_from(query, ranked(""));
        let payments = choices("pay");
        assert_eq!(payments[0].value, "pay");
        assert_eq!(payments[1].value, "payments");
        let last = choices("team-1999");
        assert_eq!(last[0].value, "team-1999");
        assert!(!last[0].manual);
        assert!(
            choices("not-a-known-namespace")
                .iter()
                .any(|option| option.manual)
        );
        assert!(!choices("all").iter().any(|option| option.value.is_empty()));
        assert!(choices("").len() <= MAX_SUGGESTIONS);
    }

    #[test]
    fn a_shortened_list_keeps_the_exact_name_with_or_without_a_catalog_match() {
        let mut names = (0..MAX_SUGGESTIONS)
            .map(|index| format!("a{index:02}-c2"))
            .collect::<Vec<_>>();
        names.push("c2-dev".into());
        let before = choices_from("c2", names.clone());
        names.push("c2".into());
        let after = choices_from("c2", names);
        assert_eq!(before.len(), MAX_SUGGESTIONS);
        assert_eq!(before.last().unwrap().value, "c2");
        assert!(before.last().unwrap().manual);
        assert_eq!(after.len(), MAX_SUGGESTIONS);
        assert_eq!(after.last().unwrap().value, "c2");
        assert!(!after.last().unwrap().manual);
        assert!(before[..MAX_SUGGESTIONS - 1] == after[..MAX_SUGGESTIONS - 1]);
    }
    #[test]
    fn manual_names_are_dns_labels_not_arbitrary_input() {
        assert!(valid_namespace("my-team-2"));
        for value in [
            "",
            "MyTeam",
            "team_name",
            "-team",
            "team-",
            "team.name",
            "has space",
        ] {
            assert!(!valid_namespace(value), "{value}");
        }
        assert!(!valid_namespace(&"a".repeat(64)));
    }
}
