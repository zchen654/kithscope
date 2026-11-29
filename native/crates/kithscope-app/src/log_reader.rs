//! The persistent, read-only NSH log surface. The worker owns the retained log.
use nsh_base::{
    Editor, EditorApi, EditorDecoration, EditorPosition, EditorRange, EditorScrollBeyond,
    EditorSelection, EditorTextPressEvent, editor,
};
use nsh_core::{element::NativeEvent, prelude::*};
use serde_json::{Value, json};

#[cfg(test)]
pub(crate) const TEST_PROBE: &str = "kithscope.test.log-reader";

#[derive(Clone, Copy, PartialEq)]
struct Anchor {
    character: u32,
    inset: f32,
    x: Points,
}

fn capture(ed: &EditorApi) -> Option<Anchor> {
    let first = ed.visible_range().start;
    let scroll = ed.scroll_offset();
    Some(Anchor {
        character: ed.position_to_offset(first),
        inset: scroll.y.0 - ed.document_y(first).0,
        x: scroll.x,
    })
}

fn restore(ed: &EditorApi, anchor: Anchor, wrap: bool) {
    let y = ed.document_y(ed.offset_to_position(anchor.character)).0;
    ed.set_scroll_offset(Point::new(
        if wrap { px(0.) } else { anchor.x },
        px(y + anchor.inset).max(px(0.)).min(ed.bottom_offset()),
    ));
}

// The worker gives byte ranges. The Editor addresses UTF-16 columns within a line.
// Resolve each UTF-8 boundary once, including the end of the bounded page.
fn positions(text: &str) -> Vec<EditorPosition> {
    let mut at = EditorPosition::new(0, 0);
    let mut out = vec![at; text.len() + 1];
    for (i, c) in text.char_indices() {
        out[i] = at;
        if c == '\n' {
            at.line += 1;
            at.column = 0;
        } else {
            at.column += c.len_utf16() as u32;
        }
    }
    out[text.len()] = at;
    out
}

fn paragraph_layout(page: &Value) -> nsh_base::editor::EditorParagraphLayout {
    use nsh_base::editor::{EditorLineNote, EditorParagraphLayout};
    let mut layout = EditorParagraphLayout::default();
    let text = page["text"].as_str().unwrap_or("");
    let mut starts = vec![0];
    starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    for indent in page["indents"].as_array().into_iter().flatten().take(100) {
        let (Some(from), Some(end), Some(prefix)) =
            (indent[0].as_u64(), indent[1].as_u64(), indent[2].as_u64())
        else {
            continue;
        };
        let (from, end, prefix) = (from as usize, end as usize, prefix as usize);
        if let Ok(line) = starts.binary_search(&from)
            && text.get(from..end).and_then(|s| s.get(..prefix)).is_some()
        {
            layout.prefixes.insert(line, prefix);
        }
    }
    for mark in page["markers"].as_array().into_iter().flatten().take(16) {
        let (Some(at), Some(name), Some(detail), Some(tint)) = (
            mark[0].as_u64(),
            mark[1].as_str(),
            mark[2].as_str(),
            mark[3].as_str(),
        ) else {
            continue;
        };
        let before_line = if at as usize == text.len() {
            starts.len()
        } else if let Ok(line) = starts.binary_search(&(at as usize)) {
            line
        } else {
            continue;
        };
        if let Some(color) = page["colors"][tint].as_str() {
            layout.notes.push(EditorLineNote {
                before_line,
                label: name.to_owned(),
                detail: detail.to_owned(),
                label_class: format!("text-[{color}]"),
            });
        }
    }
    layout
}

// Appending a paragraph or moving an end-of-page note below the current text
// does not reflow any earlier record. Leave the user's scroll gesture alone.
fn changed_before_end(old: &Value, new: &Value, key: &str, end: usize) -> bool {
    let earlier = |entry: &&Value| entry[0].as_u64().is_some_and(|offset| offset < end as u64);
    old[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter(earlier)
        .ne(new[key].as_array().into_iter().flatten().filter(earlier))
}

// A paused page can lose records at its head or interleave another Pod's lines.
fn rebase(character: u32, old: &Value, next: &Value) -> u32 {
    let Some(records) = old["records"].as_array().filter(|r| !r.is_empty()) else {
        return character;
    };
    let Some(record) = records
        .iter()
        .rev()
        .find(|r| r[1].as_u64().is_some_and(|n| n <= u64::from(character)))
    else {
        return 0;
    };
    let Some(new) = next["records"].as_array() else {
        return 0;
    };
    let Some(at) = new.iter().position(|r| r[0] == record[0]) else {
        return 0;
    };
    let Some(start) = new[at][1].as_u64() else {
        return 0;
    };
    let end = new
        .get(at + 1)
        .and_then(|r| r[1].as_u64())
        .map(|v| v.saturating_sub(1))
        .unwrap_or_else(|| next["text"].as_str().unwrap_or("").encode_utf16().count() as u64);
    (start + (u64::from(character) - record[1].as_u64().unwrap())).min(end) as u32
}

fn press_offset(text: &str, position: EditorPosition) -> Option<usize> {
    let mut lines = text.split_inclusive('\n');
    let mut start = 0;
    for _ in 0..position.line {
        start += lines.next()?.len();
    }
    let mut column = 0;
    for (i, ch) in lines.next()?.char_indices() {
        if column == position.column {
            return Some(start + i);
        }
        column += ch.len_utf16() as u32;
    }
    None
}

fn decorations(page: &Value) -> Vec<EditorDecoration> {
    let text = page["text"].as_str().unwrap_or("");
    let spans = page["highlights"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if spans.is_empty() {
        return vec![];
    }
    let pos = positions(text);
    spans
        .iter()
        .take(1024)
        .filter_map(|span| {
            let from = span[0].as_u64()? as usize;
            let to = span[1].as_u64()? as usize;
            if from >= to || text.get(from..to).is_none() {
                return None;
            }
            let name = span[2].as_str()?;
            let color = page["colors"][name].as_str()?;
            let mut decoration = EditorDecoration::default();
            decoration.range = EditorRange::new(pos[from], pos[to]);
            decoration.class = Some(
                if name == "search" {
                    format!(
                        "bg-[{color}] text-[{}]",
                        page["colors"]["searchText"].as_str()?
                    )
                } else {
                    format!("text-[{color}]")
                }
                .into(),
            );
            Some(decoration)
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Default)]
pub(crate) struct Layout {
    pub expanded: bool,
    pub dock_height: f32,
    pub workspace_width: f32,
    pub workspace_height: f32,
    pub timeline: bool,
    pub visible: bool,
}

pub(crate) fn reader(
    reference: ComponentRef<Editor>,
    state: impl Fn() -> Value + Copy + 'static,
    layout: impl Fn() -> Layout + Copy + 'static,
    handle: impl Fn(&NativeEvent) + Copy + 'static,
) -> impl IntoElement {
    let incoming = computed(move || {
        let mut revision = state();
        if let Some(Value::String(text)) = revision.get_mut("text") {
            text.truncate(text.floor_char_boundary(32 * 1024));
        }
        revision
    });
    let page = signal(Value::Null);
    let size = signal((0., 0.));
    let paragraphs = computed(move || page.with(paragraph_layout));
    let last = stored(None::<(Anchor, Anchor)>);
    let geometry = computed(move || (layout(), size.get()));
    let previous_geometry = stored(None);
    let pending = signal(None::<(u64, Option<Anchor>, bool, bool)>);
    let token = stored(0_u64);
    let issued = stored(None::<(u64, f32)>);
    let clear_selection = stored(false);
    let send = move |name: &str, value: Value| {
        if clear_selection.get() && matches!(name, "selection" | "pod") {
            return;
        }
        page.with_untracked(|p| {
            handle(&NativeEvent {
                name: name.into(),
                data: json!({"generation":p["generation"],"reset":p["reset"],"value":value}),
            })
        });
    };
    effect(move || {
        let geometry = geometry.get();
        let resized = previous_geometry.replace(Some(geometry)) != Some(geometry);
        if !geometry.0.visible {
            return;
        }
        let mut next = incoming.get();
        if reference
            .api::<EditorApi>()
            .is_some_and(|ed| ed.selection_in_progress())
        {
            page.with_untracked(|old| {
                if old["generation"] == next["generation"]
                    && old["reset"] == next["reset"]
                    && old["text"] != next["text"]
                {
                    for field in ["text", "indents", "highlights", "markers", "records"] {
                        next[field] = old[field].clone();
                    }
                }
            });
        }
        let (reset, reflow) = page.with_untracked(|p| {
            (
                p["generation"] != next["generation"] || p["reset"] != next["reset"],
                p["wrap"] != next["wrap"]
                    || p["follow"] != next["follow"]
                    || changed_before_end(
                        p,
                        &next,
                        "indents",
                        p["text"].as_str().map_or(0, str::len),
                    )
                    || changed_before_end(
                        p,
                        &next,
                        "markers",
                        p["text"].as_str().map_or(0, str::len),
                    )
                    || !next["text"]
                        .as_str()
                        .unwrap_or("")
                        .starts_with(p["text"].as_str().unwrap_or("")),
            )
        });
        let follow = next["follow"] == true;
        let wrap = next["wrap"] == true;
        if reset {
            clear_selection.replace(true);
        }
        if reset || resized || reflow || follow {
            let saved = if reset || follow {
                last.replace(None);
                None
            } else if let Some((_, Some(old), _, _)) = pending.get_untracked() {
                Some(old)
            } else {
                reference
                    .api::<EditorApi>()
                    .and_then(|ed| capture(&ed))
                    .map(|current| {
                        last.get()
                            .filter(|(_, prev)| {
                                prev.character == current.character
                                    && (prev.inset - current.inset).abs() < 1.
                                    && (prev.x.0 - current.x.0).abs() < 1.
                            })
                            .map_or(current, |(logical, _)| logical)
                    })
            };
            let saved = saved.map(|mut a| {
                page.with_untracked(|old| {
                    if old["records"] != next["records"] {
                        a.character = rebase(a.character, old, &next);
                    }
                });
                a
            });
            let revision = token.get().wrapping_add(1);
            token.replace(revision);
            pending.set(Some((revision, saved, follow, wrap)));
        }
        if page.with_untracked(|p| *p != next) {
            page.set(next);
        }
    });
    effect(move || {
        let _ = size.get();
        let data = paragraphs.get();
        if let Some(ed) = reference.api::<EditorApi>() {
            ed.set_paragraph_layout(data);
        }
    });
    let measured = signal(None::<nsh_core::element::ScrollEvent>);
    nsh_core::element::watch_scroll(
        move || {
            reference
                .api::<EditorApi>()
                .and_then(|ed| ed.vertical_scroll_node())
        },
        move |event| measured.set(Some(*event)),
    );
    effect(move || {
        let _ = size.get();
        let actual = measured.get();
        let Some((revision, saved, follow, wrap)) = pending.get() else {
            return;
        };
        let Some(ed) = reference.api::<EditorApi>() else {
            return;
        };
        if !ed.layout_ready(wrap) {
            return;
        }
        if clear_selection.replace(false) {
            ed.reset_reading_selection();
        }
        if follow {
            ed.follow_end();
            pending.set(None);
            return;
        }
        let Some(actual) = actual else { return };
        let physical_limit = (actual.content_size.height - actual.size.height).max(px(0.));
        if (physical_limit.0 - ed.bottom_offset().0).abs() > 1. {
            return;
        }
        let target = saved.map_or(0., |a| {
            (ed.document_y(ed.offset_to_position(a.character)).0 + a.inset)
                .clamp(0., physical_limit.0)
        });
        if issued.get() != Some((revision, target)) {
            issued.replace(Some((revision, target)));
            if let Some(saved) = saved {
                restore(&ed, saved, wrap);
            } else {
                ed.set_scroll_offset(Point::new(px(0.), px(0.)));
            }
        }
        if (actual.offset.y.0 - target).abs() < 1. && (ed.scroll_offset().y.0 - target).abs() < 1. {
            if let Some(saved) = saved
                && let Some(observed) = capture(&ed)
            {
                last.replace(Some((saved, observed)));
            }
            pending.set(None);
        }
    });
    let body = editor()
        .component_ref(&reference)
        .read_only(true)
        .transient_value(true)
        .line_numbers(false)
        .folding(false)
        .active_line(false)
        .indent_guides(false)
        .highlighting(false)
        .scroll_beyond_last_line(EditorScrollBeyond::None)
        .accessibility_label(Some("Retained log text".into()))
        .font_size(px(11.))
        .line_height(px(16.))
        .value(move || page.with(|p| p["text"].as_str().map(|s| SharedString::from(s.to_owned()))))
        .soft_wrap(move || page.with(|p| p["wrap"] == true))
        .classes(move || {
            page.with(|p| {
                let mut classes = nsh_base::EditorClasses::default();
                classes.line = p["colors"]["text"]
                    .as_str()
                    .map(|hex| format!("text-[{hex}]").into());
                classes
            })
        })
        .decorations(move || page.with(decorations))
        .on_focus(move || send("focus", json!(true)))
        .on_blur(move || send("focus", json!(false)))
        .on_selection_change(move |selections: &Vec<EditorSelection>| {
            let Some(ed) = reference.api::<EditorApi>() else {
                return;
            };
            if ed.selections() != *selections {
                return;
            }
            let mut ranges = selections
                .iter()
                .filter(|s| s.anchor != s.head)
                .flat_map(|s| {
                    [
                        ed.position_to_offset(s.anchor),
                        ed.position_to_offset(s.head),
                    ]
                });
            let first = ranges.next().unwrap_or(0);
            let (a, b) = ranges.fold((first, first), |(a, b), p| (a.min(p), b.max(p)));
            send("selection", json!({"start":a,"end":b}));
        })
        .on_text_press(move |press: &EditorTextPressEvent| {
            page.with_untracked(|p| {
                let text = p["text"].as_str().unwrap_or("");
                let byte = press_offset(text, press.position);
                if let Some(uid) = byte.and_then(|at| {
                    p["highlights"].as_array()?.iter().find_map(|s| {
                        let from = s[0].as_u64()? as usize;
                        let to = s[1].as_u64()? as usize;
                        (from <= at && at < to)
                            .then(|| s.get(3)?.as_str())
                            .flatten()
                    })
                }) {
                    send("pod", json!(uid));
                }
            });
        })
        .flex_1()
        .min_h(px(0.));
    let surface = view()
        .label("Retained log reader")
        .on_layout(move |b: &Bounds<Points>| size.set((b.size.width.0, b.size.height.0)))
        .w_full()
        .h_full()
        .child(body);
    #[cfg(target_os = "macos")]
    let has_notes = computed(move || paragraphs.with(|p| !p.notes.is_empty()));
    #[cfg(target_os = "macos")]
    let surface = surface.child(dynamic(move || {
        has_notes.get().then(|| {
            nsh_core::element::native(crate::log_rotor::NAME)
                .absolute()
                .inset_0()
                .pointer_events(PointerEvents::None)
                .prop("annotations", move || {
                    let notes = paragraphs.get();
                    let rows = reference
                        .api::<EditorApi>()
                        .map(|ed| {
                            ed.visible_note_positions()
                                .into_iter()
                                .filter_map(|(i, y)| {
                                    let note = notes.notes.get(i)?;
                                    Some(json!([i, format!("{} {}", note.label, note.detail), y.0]))
                                })
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    page.with(|p| {
                        json!({
                            "generation": p["generation"], "reset": p["reset"],
                            "rows": rows, "height": 16
                        })
                    })
                })
                .on_native_event(move |event: &NativeEvent| {
                    let current = page.with_untracked(|p| {
                        p["generation"] == event.data["generation"]
                            && p["reset"] == event.data["reset"]
                    });
                    if event.name.as_ref() != "reveal" || !current {
                        return;
                    }
                    let Some(slot) = event.data["slot"].as_u64() else {
                        return;
                    };
                    if let Some(ed) = reference.api::<EditorApi>()
                        && let Some((_, y)) = ed
                            .visible_note_positions()
                            .into_iter()
                            .find(|(i, _)| *i == slot as usize)
                    {
                        let mut scroll = ed.scroll_offset();
                        scroll.y = (scroll.y + y).max(px(0.)).min(ed.bottom_offset());
                        ed.set_scroll_offset(scroll);
                    }
                })
        })
    }));
    // Headless tests observe the actual bounded page and inject delayed notifications
    // at the same identity check. This zero-sized probe is absent in production.
    #[cfg(test)]
    let surface = surface.child(
        nsh_core::element::native(TEST_PROBE)
            .absolute()
            .w(px(0.))
            .h(px(0.))
            .prop("state", move || page.get())
            .on_native_event(move |e: &NativeEvent| handle(e)),
    );
    surface
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_spans_and_prefixes_address_the_displayed_page() {
        let page = json!({"text":"前 😀\nWARN café","colors":{"warn":"#773311","pod0":"#114455"},
            "highlights":[[9,13,"warn"],[1,2,"warn"],[0,300,"warn"]],
            "indents":[[9,19,5],[1,9,3]],
            "markers":[[9,"pod-A","started","pod0"],[19,"pod-B","resumed","pod0"],[8,"bad","invalid","pod0"]]});
        let marks = decorations(&page);
        assert_eq!(marks.len(), 1);
        assert_eq!(
            marks[0].range,
            EditorRange::new(EditorPosition::new(1, 0), EditorPosition::new(1, 4))
        );
        let layout = paragraph_layout(&page);
        assert_eq!(layout.prefixes.into_iter().collect::<Vec<_>>(), [(1, 5)]);
        assert_eq!(
            layout
                .notes
                .iter()
                .map(|n| n.before_line)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(positions(page["text"].as_str().unwrap())[8].column, 4);
        assert_eq!(
            press_offset(page["text"].as_str().unwrap(), EditorPosition::new(0, 2)),
            Some(4)
        );
        assert_eq!(
            press_offset(page["text"].as_str().unwrap(), EditorPosition::new(0, 3)),
            None
        );
    }

    #[test]
    fn eviction_and_out_of_order_workload_records_preserve_record_identity() {
        let old = json!({"records":[[42,0],[17,5],[90,12]],"text":"zero\nabcdef\ntail"});
        let new = json!({"records":[[90,0],[17,5],[110,8]],"text":"tail\nab\nlast"});
        assert_eq!(rebase(13, &old, &new), 1);
        assert_eq!(rebase(10, &old, &new), 7);
        assert_eq!(rebase(2, &old, &new), 0);
    }
}
