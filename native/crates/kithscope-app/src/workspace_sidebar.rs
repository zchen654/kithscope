//! A persistent, bounded native splitter around the TSX navigation content.
use crate::{appearance, workspace};
use nsh_core::prelude::*;

fn bounded(width: f32) -> f32 {
    width.clamp(
        200.,
        (nsh_core::element::window().width.0 - 640.).clamp(200., 440.),
    )
}

#[derive(Debug, Clone, PartialEq, Props)]
pub struct WorkspaceSidebarProps {
    /// Navigation content; the native owner supplies width, appearance and handle.
    pub children: Prop<Children>,
}

/// Sidebar with pointer and keyboard resizing, remembered after a completed drag.
#[component]
pub fn WorkspaceSidebar(props: WorkspaceSidebarProps) -> impl IntoElement {
    let c = use_context::<workspace::State>().expect("workspace sidebar owner");
    let width = signal(c.settings.get_untracked().sidebar_width.unwrap_or(224) as f32);
    let drag = stored(224_f32);
    let focused = signal(false);
    let handle = element_ref();
    effect(move || width.set(c.settings.get().sidebar_width.unwrap_or(224) as f32));
    let save = move || {
        let mut next = c.settings.get_untracked();
        next.sidebar_width = Some(bounded(width.get_untracked()).round() as u16);
        c.settings.set(next);
        c.settings_warning
            .set(appearance::save(next).err().unwrap_or_default());
    };
    effect(move || {
        if focused.get() {
            for (key, delta) in [
                ("left", -16.),
                ("right", 16.),
                ("home", -1000.),
                ("end", 1000.),
            ] {
                on_key_with(
                    key,
                    KeyOptions {
                        when: nsh_core::keymap::When::NotEditing,
                        repeat: true,
                        ..Default::default()
                    },
                    move |_| {
                        width.set(bounded(width.get_untracked() + delta));
                        save();
                    },
                );
            }
        }
    });
    // The sidebar floats as a rounded glass panel, inset 6pt (so the
    // window buttons clear its corner) over
    // the window's behind-window material. macOS 26 draws Liquid Glass; earlier
    // systems draw the blur and the translucent `glass` tint.
    view()
        .w(move || px(bounded(width.get())))
        .flex_shrink_0()
        .bg({
            let settings = use_context::<Signal<appearance::Settings>>();
            move || {
                if settings.is_some_and(|s| s.get().reduce_transparency) {
                    appearance::raised()
                } else {
                    appearance::glass()
                }
            }
        })
        .glass_effect(nsh_core::GlassEffect::Regular)
        .app_class("m-[6px] rounded-[12px] shadow-md backdrop-blur-xl")
        .label("Workspace sidebar")
        .child(props.children)
        .child(
            view()
                .absolute()
                .right(px(0.))
                .top(px(12.))
                .bottom(px(12.))
                .w(px(9.))
                .element_ref(&handle)
                .focusable(true)
                .role(AccessibilityRole::Adjustable)
                .label("Resize sidebar with keyboard")
                .hint("Left narrows, Right widens, Home minimizes, End maximizes")
                .on_focus(move || focused.set(true))
                .on_blur(move || focused.set(false))
                .on_press(move || handle.focus())
                .child(
                    nsh_base::resize_handle()
                        .edge(nsh_base::HandleEdge::Trailing)
                        .accessibility_label(move || {
                            Some(
                                format!("Resize sidebar, {:.0} points", bounded(width.get()))
                                    .into(),
                            )
                        })
                        .on_drag_start(move || {
                            handle.focus();
                            drag.replace(bounded(width.get()));
                        })
                        .on_drag_move(move |offset: &Points| {
                            width.set(bounded(drag.get() + offset.0))
                        })
                        .on_drag_end(move |offset: &Points| {
                            width.set(bounded(drag.get() + offset.0));
                            save();
                        })
                        // A thin accent line while hovered, dragged or moved by
                        // keyboard; nothing at rest, so the panel's edge stays clean.
                        .child(view().w(px(2.)).h_full().rounded(px(1.)).app_class(
                            move || -> SharedString {
                                if focused.get() {
                                    "bg-primary opacity-100".into()
                                } else {
                                    "bg-primary opacity-0 group-hover:opacity-100 group-active:opacity-100"
                                        .into()
                                }
                            },
                        )),
                ),
        )
}
