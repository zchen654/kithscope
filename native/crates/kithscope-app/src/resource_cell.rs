//! Retained table cells: leaf bindings follow the current slot, never its first UID.
#[cfg(test)]
use crate::{
    appearance as theme,
    presentation::{control_content, icon},
};
#[cfg(test)]
use nsh_base::{DataTableCell, button};
#[cfg(test)]
use nsh_core::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CellMetadata {
    pub uid: String,
    pub name: String,
    pub recovered: bool,
    pub logs_allowed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CellAction {
    Logs,
    Details,
}

#[cfg(test)]
pub(crate) fn render(
    value: Memo<Option<DataTableCell>>,
    metadata: Memo<Option<CellMetadata>>,
    on_action: impl Fn(CellAction, String) + 'static,
) -> AnyElement {
    let is_status = move || value.get().is_some_and(|v| v.key.as_str() == "status");
    let is_action = move || {
        value
            .get()
            .is_some_and(|v| matches!(v.key.as_str(), "logs" | "actions"))
    };
    let current_action = computed(move || {
        let value = value.get()?;
        let metadata = metadata.get()?;
        if value.text.as_str() != metadata.uid {
            return None;
        }
        let action = match value.key.as_str() {
            "logs" if metadata.logs_allowed => CellAction::Logs,
            "actions" => CellAction::Details,
            _ => return None,
        };
        Some((action, metadata.uid, metadata.name))
    });
    let recovered = move || is_status() && metadata.get().is_some_and(|m| m.recovered);
    let tone = move || {
        if !is_status() {
            theme::text()
        } else {
            match value.get().map(|v| v.text).as_deref() {
                Some("Running") => theme::success(),
                Some("Pending") => theme::warning(),
                _ => theme::danger(),
            }
        }
    };
    view()
        .flex_1()
        .h_full()
        .min_w(px(0.))
        .flex_row()
        .items_center()
        .gap(move || px(if is_status() { 7. } else { 0. }))
        .child(
            view()
                .w(px(5.))
                .h(px(5.))
                .rounded(px(3.))
                .bg(tone)
                .style_when(move || !is_status(), |s| s.hidden()),
        )
        .child(
            text(move || {
                value
                    .get()
                    .filter(|_| !is_action())
                    .map(|v| v.text)
                    .unwrap_or_default()
            })
            .min_w(px(0.))
            .truncate()
            .font_weight(FontWeight::NORMAL)
            .text_size(move || px(if is_status() { 12. } else { 13. }))
            .text_color(tone)
            .style_when(is_action, |s| s.hidden()),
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
        .child(
            button()
                .h(px(26.))
                .w(px(28.))
                .rounded(px(4.))
                .text_color(theme::muted)
                .hover(|s| s.bg(theme::hover()))
                .style_when(move || !is_action(), |s| s.hidden())
                .disabled(move || current_action.get().is_none())
                .accessibility_label(move || {
                    current_action.get().map(|(kind, _, name)| {
                        format!(
                            "{} for {name}",
                            if kind == CellAction::Logs {
                                "Logs"
                            } else {
                                "Details"
                            }
                        )
                        .into()
                    })
                })
                .on_press(move || {
                    if let Some((kind, uid, _)) = current_action.get() {
                        on_action(kind, uid);
                    }
                })
                .child(
                    control_content(0.)
                        .justify_center()
                        .child(
                            view()
                                .style_when(
                                    move || value.get().is_none_or(|v| v.key.as_str() != "logs"),
                                    |s| s.hidden(),
                                )
                                .child(icon("logs")),
                        )
                        .child(
                            view()
                                .style_when(
                                    move || value.get().is_none_or(|v| v.key.as_str() != "actions"),
                                    |s| s.hidden(),
                                )
                                .child(icon("ellipsis")),
                        ),
                ),
        )
        .into_element()
}
