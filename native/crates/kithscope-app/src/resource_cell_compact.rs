//! Experimental retained cells with one structural branch per current slot kind.
//! Integration candidate; native memory and full acceptance remain pending.
use crate::{
    appearance as theme,
    presentation::{TextStyle, Typeset, control_content, icon},
    resource_cell::{CellAction, CellMetadata},
};
use nsh_base::{DataTableCell, button};
use nsh_core::prelude::*;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Status,
    Logs,
    Details,
}
impl Kind {
    fn of(cell: &DataTableCell) -> Self {
        match cell.key.as_str() {
            "status" => Self::Status,
            "logs" => Self::Logs,
            "actions" => Self::Details,
            _ => Self::Text,
        }
    }
}

pub(crate) fn render(
    value: Memo<Option<DataTableCell>>,
    metadata: Memo<Option<CellMetadata>>,
    on_action: impl Fn(CellAction, String) + 'static,
) -> AnyElement {
    let modern_actions = use_context::<crate::resource_actions::Controller>().is_some();
    // While the inspector covers the row's trailing columns, their buttons
    // leave the keyboard focus order: focus never lands under the card.
    // Shift+F10 and the row menu still reach the same actions.
    // Only an inspector actually showing covers them: with no selection (its
    // Pod was replaced or deleted) the inspector is gone, so they act again.
    let state = use_context::<crate::workspace::State>();
    let covered = computed(move || {
        state.is_some_and(|c| c.details.get() && c.snapshot.with(|s| s.selected.is_some()))
    });
    // Column pool slots can change keys after horizontal scroll/resize. Retain
    // their last structure while inactive, but never freeze the initial key.
    let kind = signal(value.get_untracked().as_ref().map_or(Kind::Text, Kind::of));
    effect(move || {
        if let Some(cell) = value.get() {
            let next = Kind::of(&cell);
            if next != kind.get_untracked() {
                kind.set(next);
            }
        }
    });
    let on_action = Rc::new(on_action);
    let current_action = computed(move || {
        let cell = value.get()?;
        let metadata = metadata.get()?;
        if cell.text.as_str() != metadata.uid {
            return None;
        }
        let action = match Kind::of(&cell) {
            Kind::Logs if metadata.logs_allowed => CellAction::Logs,
            Kind::Details => CellAction::Details,
            _ => return None,
        };
        Some((action, metadata.uid, metadata.name))
    });
    dynamic(move || {
        // This dynamic observes only the equality-filtered structural kind.
        // Values, UIDs, metadata and recovery deadlines are leaf bindings.
        let shape = kind.get();
        let frame = || {
            view()
                .flex_1()
                .w_full()
                .h_full()
                .min_w(px(0.))
                .flex_row()
                .items_center()
        };
        match shape {
            Kind::Text => frame()
                .style_when(
                    move || {
                        value.get().is_some_and(|v| {
                            matches!(
                                v.key.as_str(),
                                "cpu"
                                    | "memory"
                                    | "restarts"
                                    | "ready"
                                    | "updated"
                                    | "available"
                                    | "age"
                            )
                        })
                    },
                    |s| s.justify_end().tabular_nums(),
                )
                .child(
                    text(move || {
                        value
                            .get()
                            .filter(|v| Kind::of(v) == Kind::Text)
                            .map(|v| v.text)
                            .unwrap_or_default()
                    })
                    .min_w(px(0.))
                    // Yoga's default does not shrink: without this a long
                    // name overflows and is clipped instead of ellipsized.
                    .flex_shrink(1.)
                    .truncate()
                    .font_weight(FontWeight::NORMAL)
                    .typeset(TextStyle::Body)
                    .text_color(theme::text),
                )
                .into_element(),
            Kind::Status => {
                let active = move || value.get().is_some_and(|v| Kind::of(&v) == Kind::Status);
                let recovered = move || active() && metadata.get().is_some_and(|m| m.recovered);
                // One tone for the list and the inspector header.
                let tone = move || {
                    crate::presentation::status_tone(
                        value.get().map(|v| v.text).as_deref().unwrap_or_default(),
                    )
                };
                frame()
                    .gap(px(6.))
                    // A tinted pill (dot and words in one tone over
                    // a 12% wash of it), so state still never relies on colour.
                    .child(
                        view()
                            .h(px(20.))
                            .min_w(px(0.))
                            .flex_shrink(1.)
                            .flex_row()
                            .items_center()
                            .gap(px(6.))
                            .pl(px(7.))
                            .pr(px(8.))
                            .rounded(px(10.))
                            .bg(move || crate::presentation::status_wash(tone()))
                            .style_when(move || !active(), |s| s.hidden())
                            .child(view().w(px(6.)).h(px(6.)).rounded(px(3.)).bg(tone))
                            .child(
                                text(move || {
                                    value
                                        .get()
                                        .filter(|v| Kind::of(v) == Kind::Status)
                                        .map(|v| v.text)
                                        .unwrap_or_default()
                                })
                                .min_w(px(0.))
                                .flex_shrink(1.)
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .typeset(TextStyle::Caption)
                                .text_color(tone),
                            ),
                    )
                    .child(
                        view()
                            .label(move || {
                                if recovered() {
                                    "Recently recovered"
                                } else {
                                    ""
                                }
                            })
                            .style_when(move || !recovered(), |s| s.hidden())
                            .child(icon("activity")),
                    )
                    .into_element()
            }
            Kind::Logs | Kind::Details => {
                let expected = if shape == Kind::Logs {
                    CellAction::Logs
                } else {
                    CellAction::Details
                };
                let action = move || {
                    current_action
                        .get()
                        .filter(|(kind, _, _)| *kind == expected)
                };
                let on_action = on_action.clone();
                frame()
                    .child(
                        button()
                            .app_class(crate::presentation::control_class)
                            .h(px(26.))
                            .w(px(28.))
                            .rounded(px(4.))
                            .text_color(theme::muted)
                            .hover(|s| s.bg(theme::hover()))
                            .disabled(move || action().is_none() || covered.get())
                            .accessibility_label(move || {
                                action().map(|(_, _, name)| {
                                    format!(
                                        "{} for {name}",
                                        if expected == CellAction::Logs {
                                            "Logs"
                                        } else if modern_actions {
                                            "Actions"
                                        } else {
                                            "Details"
                                        }
                                    )
                                    .into()
                                })
                            })
                            .on_press(move || {
                                // A queued event on an obsolete shape must not acquire
                                // the new shape's action while reconciliation is pending.
                                if let Some((kind, uid, _)) = action() {
                                    on_action(kind, uid);
                                }
                            })
                            .child(control_content(0.).justify_center().child(icon(
                                if shape == Kind::Logs {
                                    "logs"
                                } else {
                                    "ellipsis"
                                },
                            ))),
                    )
                    .into_element()
            }
        }
    })
    .into_element()
}
