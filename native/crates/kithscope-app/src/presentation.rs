//! Native presentation primitives. Bundled Lucide icons are unmodified (ISC/MIT).
/// Table row height: one comfortable density for every list.
pub(crate) const ROW_HEIGHT: f32 = 38.;
use crate::appearance as theme;
/// Approved sidebar width shared by the shell and workspace-covering routes.
pub use crate::typography::{TextStyle, Typeset};
use nsh_base::{DataTableClasses, button};
use nsh_core::{
    element::{AdaptiveColor, svg},
    prelude::*,
};

/// Spacing scale (4pt base with 2 and 6 fine steps) and its named uses.
pub mod space {
    /// Leading and trailing spine of headers, lists, resource and edit pages.
    pub const GUTTER: f32 = 20.;
    /// Inspector content spine.
    pub const INSPECTOR: f32 = 16.;
    /// After a section.
    pub const SECTION: f32 = 28.;
    /// Heading to its content.
    pub const HEADING: f32 = 12.;
    /// Scope header height.
    pub const HEADER: f32 = 48.;
    /// Control height inside headers and toolbars.
    pub const CONTROL: f32 = 30.;
}

/// Authored motion (UI_DESIGN.md › Motion). Reduce Motion replaces every one
/// with an immediate change. These are settings, not measurements.
pub mod motion {
    pub const SURFACE_MS: f32 = 180.;
    pub const CONFIRM_MS: f32 = 160.;
    pub const MENU_MS: f32 = 120.;
    pub const EXIT_MS: f32 = 100.;
    /// A usage chart's glide to new samples or a new scale.
    pub const CHART_MS: f32 = 240.;
    pub const INSPECTOR_TRAVEL: f32 = 16.;
    pub const DOCK_TRAVEL: f32 = 8.;
    pub const CONFIRM_TRAVEL: f32 = 6.;
    /// Entrance spring for inspectors and the utility pane (damping ratio ≈ 0.74:
    /// settles in about 350 ms with a slight overshoot). Reduce Motion skips it.
    pub fn surface_spring() -> nsh_core::element::Spring {
        nsh_core::element::Spring {
            stiffness: 260.,
            damping: 24.,
            ..Default::default()
        }
    }
}

/// Kubernetes phase and readiness are independent facts.
pub fn resource_status(pod: &kithscope_core::PodRow) -> String {
    if pod.status == "Running" && !pod.ready {
        "Running · Not ready".into()
    } else {
        pod.status.clone()
    }
}

/// How a reported status reads. One classifier for every surface that names a
/// status: list rows, inspector and page headers, banners, container cards and
/// Overview (`ui/components/Controls.tsx` `statusTone` mirrors it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Success,
    Warning,
    Danger,
    Muted,
}
pub fn classify_status(status: &str) -> Tone {
    match status.trim() {
        "Running" | "Available" | "Ready" | "Succeeded" | "Completed" | "Active" | "Bound"
        | "Complete" | "Healthy" => Tone::Success,
        "Pending"
        | "Running · Not ready"
        | "Not ready"
        | "Progressing"
        | "ContainerCreating"
        | "PodInitializing"
        | "Terminating"
        | "Scaling"
        | "Suspended" => Tone::Warning,
        ""
        | "Unknown"
        | "Not reported"
        | "Runtime unavailable"
        | "No health reported"
        | "No health conditions reported"
        | "Scaled to 0" => Tone::Muted,
        // Unrecognized reasons (CrashLoopBackOff, ErrImagePull, Error,
        // CreateContainerConfigError, Init:…) are failures until proven otherwise.
        _ => Tone::Danger,
    }
}
pub fn tone_color(tone: Tone) -> AdaptiveColor {
    match tone {
        Tone::Success => theme::success(),
        Tone::Warning => theme::warning(),
        Tone::Danger => theme::danger(),
        Tone::Muted => theme::muted(),
    }
}
/// The list's status tone, shared by every surface that names a status.
pub fn status_tone(status: &str) -> AdaptiveColor {
    tone_color(classify_status(status))
}

/// The tinted fill behind a status pill: its own tone at 12%, so every theme's
/// status colours keep their pairing (UI_DESIGN.md).
pub fn status_wash(tone: AdaptiveColor) -> AdaptiveColor {
    tone.opacity(0.12)
}

/// Status as every surface draws it: a tinted pill holding a 6pt dot and the
/// words in one tone, so the state never depends on colour alone.
pub fn status_text(label: impl Into<SharedString>, tone: AdaptiveColor) -> impl IntoElement {
    let label: SharedString = label.into();
    view()
        .h(px(20.))
        .flex_row()
        .items_center()
        .gap(px(6.))
        .pl(px(7.))
        .pr(px(8.))
        .rounded(px(10.))
        .bg(status_wash(tone))
        .flex_shrink_0()
        .child(view().w(px(6.)).h(px(6.)).rounded(px(3.)).bg(tone))
        .child(
            text(label)
                .typeset(TextStyle::Caption)
                .font_weight(FontWeight::MEDIUM)
                .text_color(tone),
        )
}

pub fn icon(name: &'static str) -> nsh_core::element::Svg {
    let source = match name {
        // Cluster library and sign-in glyphs from the approved prototype.
        "cluster-art" => include_str!("../assets/icons/cluster-art.svg"),
        "cloud" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M7 18h11a4.5 4.5 0 0 0 .6-9A7 7 0 0 0 5 10a4.1 4.1 0 0 0 2 8Z"/></svg>"#
        }
        "star" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2.5l3 6.1 6.8 1-4.9 4.8 1.1 6.9-6-3.3-6 3.3 1.1-6.9-4.9-4.8L9 8.6Z"/></svg>"#
        }
        "pencil" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M14 5l5 5M4 15 16 3a2 2 0 0 1 3 0l2 2a2 2 0 0 1 0 3L9 20l-6 1z"/></svg>"#
        }
        "user" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M16 8a4 4 0 1 1-8 0 4 4 0 1 1 8 0ZM5 21v-2c0-6 14-6 14 0v2"/></svg>"#
        }
        "pin" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M19 10c0 5-7 11-7 11S5 15 5 10a7 7 0 1 1 14 0m-4 0a3 3 0 1 1-6 0 3 3 0 1 1 6 0"/></svg>"#
        }
        "key" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M14 13a6 6 0 1 0-3-3l-8 8v3h4v-3h3v-2zM17 7h.1"/></svg>"#
        }
        "logout" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M9 4H4v16h5M10 12h11m-5-5 5 5-5 5"/></svg>"#
        }
        "briefcase" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7h18v13H3zM9 7V4h6v3M3 12h18M10 12v2h4v-2"/></svg>"#
        }
        "globe" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0ZM2 12h20M12 2c-6 5-6 15 0 20 6-5 6-15 0-20Z"/></svg>"#
        }
        "sort" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M4 6h16M4 12h11M4 18h6"/></svg>"#
        }
        "calendar" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M4 5h16v16H4zM8 3v4M16 3v4M4 11h16"/></svg>"#
        }
        "star-fill" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2.5l3 6.1 6.8 1-4.9 4.8 1.1 6.9-6-3.3-6 3.3 1.1-6.9-4.9-4.8L9 8.6Z"/></svg>"#
        }
        "download" => include_str!("../assets/icons/download.svg"),
        "rotate-ccw" => include_str!("../assets/icons/rotate-ccw.svg"),
        "pause" => include_str!("../assets/icons/pause.svg"),
        "play" => include_str!("../assets/icons/play.svg"),
        "square" => include_str!("../assets/icons/square.svg"),
        "wrap-text" => include_str!("../assets/icons/wrap-text.svg"),

        "copy" => include_str!("../assets/icons/copy.svg"),
        "maximize-2" => include_str!("../assets/icons/maximize-2.svg"),
        "minimize-2" => include_str!("../assets/icons/minimize-2.svg"),
        "arrow-left" => include_str!("../assets/icons/arrow-left.svg"),
        "activity" => include_str!("../assets/icons/activity.svg"),
        "arrow-left-right" => include_str!("../assets/icons/arrow-left-right.svg"),
        "arrow-right" => include_str!("../assets/icons/arrow-right.svg"),
        "box" => include_str!("../assets/icons/box.svg"),
        "check" => include_str!("../assets/icons/check.svg"),
        "minus" => include_str!("../assets/icons/minus.svg"),
        "plus" => include_str!("../assets/icons/plus.svg"),
        "chevron-down" => include_str!("../assets/icons/chevron-down.svg"),
        "chevron-right" => include_str!("../assets/icons/chevron-right.svg"),
        "chevrons-up-down" => include_str!("../assets/icons/chevrons-up-down.svg"),
        "clock" => include_str!("../assets/icons/clock.svg"),
        "columns-3" => include_str!("../assets/icons/columns-3.svg"),
        "database" => include_str!("../assets/icons/database.svg"),
        "ellipsis" => include_str!("../assets/icons/ellipsis.svg"),
        "file-text" => include_str!("../assets/icons/file-text.svg"),
        "hexagon" => include_str!("../assets/icons/hexagon.svg"),
        "layers" => include_str!("../assets/icons/layers.svg"),
        "list-filter" => include_str!("../assets/icons/list-filter.svg"),
        "network" => include_str!("../assets/icons/network.svg"),
        // Kithscope's cluster picker glyph, drawn from three connected nodes.
        "cluster" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><path d="M10.55 6.9 5.95 15.1m7.5-8.2 4.6 8.2M7.5 18h9"/><circle cx="12" cy="4.3" r="3"/><circle cx="4.5" cy="18" r="3"/><circle cx="19.5" cy="18" r="3"/></svg>"#
        }
        "palette" => include_str!("../assets/icons/palette.svg"),
        "search" => include_str!("../assets/icons/search.svg"),
        "server" => include_str!("../assets/icons/server.svg"),
        "settings" => include_str!("../assets/icons/settings.svg"),
        "shield" => include_str!("../assets/icons/shield.svg"),
        "square-terminal" => include_str!("../assets/icons/square-terminal.svg"),
        "terminal" => include_str!("../assets/icons/terminal.svg"),
        "workflow" => include_str!("../assets/icons/workflow.svg"),
        "x" => include_str!("../assets/icons/x.svg"),
        "triangle-alert" => include_str!("../assets/icons/triangle-alert.svg"),
        "history" => include_str!("../assets/icons/history.svg"),
        "refresh-cw" => include_str!("../assets/icons/refresh-cw.svg"),
        "layout-dashboard" => include_str!("../assets/icons/layout-dashboard.svg"),
        "compass" => include_str!("../assets/icons/compass.svg"),
        "logs" => include_str!("../assets/icons/logs.svg"),
        "folder" => include_str!("../assets/icons/folder.svg"),
        "sliders-horizontal" => include_str!("../assets/icons/sliders-horizontal.svg"),
        "info" => include_str!("../assets/icons/info.svg"),
        "circle-help" => include_str!("../assets/icons/circle-help.svg"),
        _ => include_str!("../assets/icons/box.svg"),
    };
    svg(nsh_core::element::ImageSrc::svg_markup(source))
        .w(px(16.))
        .h(px(16.))
        .flex_shrink_0()
}
pub fn quiet_button(
    label: impl Into<SharedString>,
    glyph: &'static str,
    f: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .app_class(crate::presentation::control_class)
        .accessibility_label(label.into())
        .h(px(26.))
        .w(px(28.))
        .rounded(px(4.))
        .text_color(theme::muted)
        .hover(|s| s.bg(theme::hover))
        .on_press(f)
        .child(control_content(0.).justify_center().child(icon(glyph)))
}
/// Button content must fill its hit target: NSH's unstyled Button does not
/// center intrinsic-height children. Share this row across text and icon actions.
pub fn control_content(gap: f32) -> nsh_core::element::View {
    view().h_full().flex_row().items_center().gap(px(gap))
}
/// Sidebar labels and trailing affordances share one full-width row. Generic
/// toolbar buttons remain intrinsically sized and centered.
pub fn navigation_content(gap: f32) -> nsh_core::element::View {
    control_content(gap)
        .w_full()
        .min_w(px(0.))
        .overflow_hidden()
}
/// Menu actions share buttons' vertical content lane and a common leading edge.
pub fn menu_action(
    label: impl Into<SharedString>,
    choose: impl Fn() + 'static,
) -> nsh_base::MenuItemElement {
    let label: SharedString = label.into();
    nsh_base::menu_item()
        .accessibility_label(label.clone())
        .app_class(move || {
            SharedString::from(format!(
                "disabled:opacity-45 active:opacity-80 {}",
                control_motion()
            ))
        })
        .h(px(30.))
        .px(px(8.))
        .rounded(px(6.))
        .text_color(theme::text)
        .focus(|s| s.bg(theme::hover))
        .hover(|s| s.bg(theme::hover))
        .on_select(choose)
        .child(
            navigation_content(0.).child(
                text(label)
                    .typeset(TextStyle::Caption)
                    .text_color(theme::text),
            ),
        )
}
pub fn fact_row(
    label: impl Into<SharedString>,
    value: impl IntoReactive<SharedString>,
) -> impl IntoElement {
    let label: SharedString = label.into();
    view()
        .flex_row()
        .items_start()
        .py(px(7.))
        .gap(px(12.))
        .border_b_1()
        .border_color(theme::line)
        .child(caption(label).w(px(88.)).flex_shrink_0())
        .child(
            text(value)
                .typeset(TextStyle::Caption)
                .min_w(px(0.))
                .text_right()
                .flex_1()
                .selectable(true),
        )
}
pub fn caption(value: impl IntoReactive<SharedString>) -> impl Element {
    text(value)
        .typeset(TextStyle::Caption)
        .text_color(theme::muted)
}
/// Menus and popovers (Kithscope Glass): a frosted surface over the window
/// (Liquid Glass on macOS 26; elsewhere the blur in `GLASS_POPUP` with an
/// 95% fill), hairline edge and 12pt corners.
pub fn popup_style(s: nsh_core::element::StyleRefinement) -> nsh_core::element::StyleRefinement {
    // Read the theme inside the binding, never while building the style: an
    // eager read subscribes the caller and remounts it on a theme change.
    let settings = use_context::<Signal<theme::Settings>>();
    s.bg(move || {
        // Reduce transparency: opaque, so the glass beneath never shows.
        if settings.is_some_and(|s| s.get().reduce_transparency) {
            theme::raised()
        } else {
            theme::raised().opacity(0.95)
        }
    })
    .glass_effect(nsh_core::GlassEffect::Regular)
    .border_1()
    .border_color(theme::line)
    .rounded(px(12.))
    .overflow_hidden()
    .p(px(6.))
}
pub fn hex(color: AdaptiveColor) -> String {
    nsh_core::element::color(color).to_hex()
}
/// The table's look while its inspector is closed: the remembered row keeps a
/// quiet inset outline for the keyboard, without the selection fill.
pub fn table_classes_for(inspector_open: bool) -> DataTableClasses {
    let mut classes = table_classes();
    if !inspector_open {
        classes.row_selected =
            Some(format!("ring-1 ring-inset ring-[{}]", hex(theme::border())).into());
    }
    classes
}
pub fn table_classes() -> DataTableClasses {
    let mut c = DataTableClasses::default();
    c.root = Some(
        format!(
            "bg-[{}] text-[{}]",
            hex(theme::background()),
            hex(theme::text())
        )
        .into(),
    );
    // Headers sit on the table's own surface with one hairline under them,
    // like the rows: no separate band against the scope header above.
    c.header = Some(
        format!(
            "bg-[{}] border-b border-[{}] border-l-[3px] border-l-transparent",
            hex(theme::background()),
            hex(theme::border())
        )
        .into(),
    );
    c.header_cell = Some(
        format!(
            "pl-[10px] pr-[6px] text-[12px] text-[{}]",
            hex(theme::muted())
        )
        .into(),
    );
    c.cell = Some("px-[10px]".into());
    // A transparent 3pt lane on every row and the header; attention rows
    // colour it (workspace `row_classes`) without shifting their cells.
    c.row = Some(
        format!(
            "border-b border-[{}] border-l-[3px] border-l-transparent",
            hex(theme::line())
        )
        .into(),
    );
    c.row_hover = Some(format!("bg-[{}]", hex(theme::hover())).into());
    c.row_selected = Some(format!("bg-[{}]", hex(theme::selection())).into());
    // NSH insets each 12pt chevron 4pt inside its 20pt button.
    let direction = format!(
        "text-[{}] opacity-50 selected:opacity-100 selected:text-[{}]",
        hex(theme::muted()),
        hex(theme::accent())
    );
    c.sort_ascending = Some(direction.clone().into());
    c.sort_descending = Some(direction.into());
    c.fixed_edge = Some("bg-transparent".into());
    c.resize_handle = Some(
        "w-full h-full cursor-ew-resize border-r border-line group-hover:border-r-2 group-hover:border-primary group-active:border-r-2 group-active:border-primary"
            .into(),
    );
    c
}
/// How long ago `created` was, now (`45s`, `5m`, `3h`, `12d`).
pub fn age(created: u64) -> String {
    age_at(created, crate::worker::now())
}
/// How long before `now` `created` was, as every list reads it.
pub fn age_at(created: u64, now: u64) -> String {
    kithscope_kube::columns::age(now.saturating_sub(created).min(i64::MAX as u64) as i64)
}

/// One compact control vocabulary; system Reduce Motion also disables native transitions.
pub fn control_class() -> SharedString {
    let reduced = reduce_motion()
        || use_context::<Signal<theme::Settings>>().is_some_and(|s| s.get().reduce_motion);
    format!("flex-row items-center justify-center rounded-[4px] hover:bg-[{}] selected:bg-[{}] selected:text-[{}] active:bg-[{}] active:opacity-80 focus:outline-2 focus:outline-[{}] disabled:opacity-45 {}",hex(theme::hover()),hex(theme::selection()),hex(theme::selection_text()),hex(theme::selection()),hex(theme::accent()),if reduced{"transition-none"}else{"transition-colors duration-120"}).into()
}

fn control_motion() -> &'static str {
    let reduced = reduce_motion()
        || use_context::<Signal<theme::Settings>>().is_some_and(|s| s.get().reduce_motion);
    if reduced {
        "transition-none"
    } else {
        "transition-colors duration-120"
    }
}

/// The one action a surface is for (Validate, then Apply). A filled control in
/// the accent role; hover dims rather than swapping to the neutral hover fill.
pub fn primary_control_class() -> SharedString {
    format!("flex-row items-center justify-center rounded-[4px] bg-[{}] text-[{}] font-medium hover:opacity-90 active:opacity-80 focus:outline-2 focus:outline-offset-2 focus:outline-[{}] disabled:opacity-45 {}",hex(theme::primary()),hex(theme::primary_foreground()),hex(theme::accent()),control_motion()).into()
}

/// An action that loses local work. Danger text, danger-surface hover.
pub fn destructive_control_class() -> SharedString {
    format!("flex-row items-center justify-center rounded-[4px] text-[{}] hover:bg-[{}] active:opacity-80 focus:outline-2 focus:outline-[{}] disabled:opacity-45 {}",hex(theme::danger()),hex(theme::danger_surface()),hex(theme::accent()),control_motion()).into()
}

/// A secondary action: the TSX `Control outlined` look. Its edge is the
/// `border` role (UI_DESIGN.md › Colour); `input` is for field boundaries and
/// drew these buttons heavier than every other edge in the window.
pub fn outlined_control_class() -> SharedString {
    format!(
        "{} border border-border rounded-(--radius)",
        control_class()
    )
    .into()
}

/// NSH ranks `hover:` above selection and the inline colour, so only an
/// unselected section tab may change colour under the pointer.
pub(crate) fn section_tab_class(selected: bool) -> &'static str {
    if selected {
        "h-[39px] justify-center focus:outline-2 focus:outline-offset-2 focus:outline-ring"
    } else {
        "h-[39px] justify-center hover:text-foreground focus:outline-2 focus:outline-offset-2 focus:outline-ring"
    }
}

/// Page sections are tabs, not selected action buttons: one accent underline
/// and separate focus. Kithscope Glass: the underline slides to the selected tab on
/// the surface spring (its width follows the tab); Reduce Motion snaps it.
/// Section tabs whose sections may show how many items they hold ("Events 3"),
/// so what is behind a tab is visible before it is chosen.
pub fn section_tabs_counted(
    items: &'static [(&'static str, u8)],
    selected: Signal<u8>,
    prefix: &'static str,
    inset: f32,
    count: impl Fn(u8) -> Option<usize> + Copy + 'static,
) -> impl IntoElement {
    // Tabs have no horizontal padding, so each tab is as wide as its content;
    // the underline's x is the inset plus the earlier tabs and the 22pt gaps.
    let widths = signal(vec![0_f32; items.len()]);
    let offset = animated_value(0.);
    let placed = stored(false);
    let current = move || {
        let sel = selected.get();
        let position = items.iter().position(|&(_, i)| i == sel)?;
        widths.with(|w| {
            let width = *w.get(position)?;
            (width > 0.).then(|| {
                let before: f32 = w[..position].iter().sum();
                (inset + before + 22. * position as f32, width)
            })
        })
    };
    effect(move || {
        let Some((x, _)) = current() else { return };
        if motion_reduced() || !placed.get() {
            placed.replace(true);
            offset.set(x);
        } else {
            offset.spring(x, motion::surface_spring());
        }
    });
    nsh_base::tabs()
        .flex_row()
        .h(px(40.))
        .flex_shrink_0()
        .px(px(inset))
        .gap(px(22.))
        .border_b_1()
        .border_color(theme::line)
        .child(
            view()
                .absolute()
                .left(px(0.))
                .bottom(px(0.))
                .h(px(2.))
                .rounded(px(1.))
                .w(move || px(current().map_or(0., |(_, w)| w)))
                .bg(theme::accent)
                .bind_translate_x(&offset)
                .pointer_events(PointerEvents::None)
                .accessibility_elements_hidden(true),
        )
        .child(
            items
                .iter()
                .enumerate()
                .map(move |(position, &(title, index))| {
                    // NSH ranks `hover:` above selection and the inline colour, so only
                    // an unselected tab may change colour under the pointer.
                    nsh_base::tab()
                        .app_class(move || {
                            Some(SharedString::from(section_tab_class(
                                selected.get() == index,
                            )))
                        })
                        .accessibility_label(format!("{prefix}{title}"))
                        .selected(move || selected.get() == index)
                        // The moving underline draws over this transparent 2pt edge.
                        .border_b(px(2.))
                        .border_color(nsh_core::color::rgba(0))
                        .text_color(move || {
                            if selected.get() == index {
                                theme::accent()
                            } else {
                                theme::muted()
                            }
                        })
                        .on_press(move || selected.set(index))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.))
                                .on_layout(move |b: &Bounds<Points>| {
                                    let width = b.size.width.0;
                                    if widths.with(|w| w.get(position) != Some(&width)) {
                                        widths.update(|w| w[position] = width);
                                    }
                                })
                                .child(text(title).typeset(TextStyle::Caption).style_when(
                                    move || selected.get() == index,
                                    |s| s.font_weight(FontWeight::MEDIUM),
                                ))
                                .child(dynamic(move || {
                                    count(index).filter(|n| *n > 0).map(|n| {
                                        // The same count pill as the TSX section tabs.
                                        text(n.to_string())
                                            .typeset(TextStyle::Meta)
                                            .tabular_nums()
                                            .px(px(5.))
                                            .rounded(px(4.))
                                            .bg(theme::surface)
                                            .text_color(theme::muted)
                                    })
                                })),
                        )
                }),
        )
}

/// The joined namespace and search pill every list header shares; TSX
/// `SCOPE_BAR` is the same string.
pub const SCOPE_BAR: &str = "h-[30px] flex-row items-center rounded-[9px] border border-line bg-raised shadow-sm overflow-hidden";

/// One row look for every popup list and menu; TSX `MENU_ITEM` is the same string.
pub const MENU_ITEM: &str =
    "h-[30px] px-2 justify-center text-foreground rounded-md focus:bg-hover disabled:opacity-50";

/// One selector or label chip in detail facts; TSX `Labels` (GroupedFacts.tsx)
/// draws each chip with the same string.
pub const LABEL_CHIP: &str =
    "h-5 px-2 flex items-center rounded bg-surface border border-line min-w-0";

pub fn field_class() -> SharedString {
    "h-8 px-3 rounded-md border border-line bg-background text-foreground focus:outline-2 focus:outline-ring".into()
}

/// Kithscope Glass popup surface: a frosted, translucent popover (blur behind,
/// 95% fill so menu text keeps its contrast), 12pt corners and a deep shadow.
pub const GLASS_POPUP: &str = "bg-popover/95 backdrop-blur-xl backdrop-saturate-150 border border-line rounded-xl overflow-hidden p-1 shadow-xl";

pub fn popup_motion_class() -> Option<SharedString> {
    let reduced = motion_reduced();
    let surface = if transparency_reduced() {
        SOLID_POPUP
    } else {
        GLASS_POPUP
    };
    Some(
        if reduced {
            format!("{surface} transition-none")
        } else {
            format!("{surface} transition duration-120 ease-out")
        }
        .into(),
    )
}

/// The in-app Reduce transparency preference: glass and blur become solid.
/// (The system setting already makes AppKit materials opaque.)
pub(crate) fn transparency_reduced() -> bool {
    use_context::<Signal<theme::Settings>>().is_some_and(|s| s.get().reduce_transparency)
}
/// The same surface without glass or blur.
pub const SOLID_POPUP: &str =
    "bg-popover border border-line rounded-xl overflow-hidden p-1 shadow-xl";

pub(crate) fn motion_reduced() -> bool {
    reduce_motion()
        || use_context::<Signal<theme::Settings>>().is_some_and(|s| s.get().reduce_motion)
}
pub fn popup_entrance_class() -> Option<SharedString> {
    Some(
        if motion_reduced() {
            "opacity-0 transition-none"
        } else {
            "opacity-0 -translate-y-[3px]"
        }
        .into(),
    )
}
pub fn popup_exit_class() -> Option<SharedString> {
    Some(
        if motion_reduced() {
            "opacity-0 transition-none"
        } else {
            "opacity-0 duration-100 ease-in"
        }
        .into(),
    )
}

/// Let an open Select's own list keys act instead of re-pressing its focused trigger.
pub(crate) fn release_select_focus(trigger: ElementRef) {
    trigger.focus();
    trigger.blur();
}

/// A choice row that marks the current value with a leading check, so the
/// current item and the focused one never look alike.
pub fn marked_choice_item(
    entry: &nsh_base::SelectEntry,
    current: bool,
) -> impl IntoElement + use<> {
    view()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .min_w(px(0.))
        .child(
            view()
                .w(px(12.))
                .h(px(12.))
                .flex_shrink_0()
                .child(current.then(|| icon("check").w(px(12.)).h(px(12.)))),
        )
        .child(choice_item(entry))
}

/// Select owns its keyboard/lifecycle; its app-styled titles enter together.
pub fn choice_item(entry: &nsh_base::SelectEntry) -> impl IntoElement + use<> {
    let entrance = motion();
    if !motion_reduced() {
        entrance.entering(
            MotionSpec::new(KeyframeTiming::new(motion::MENU_MS))
                .values(MotionChannel::Opacity, [0., 1.]),
        );
    }
    text(entry.title.clone())
        .typeset(TextStyle::Caption)
        .min_w(px(0.))
        .truncate()
        .bind_motion(&entrance)
}

#[cfg(test)]
mod section_tab_tests {
    use super::*;

    #[test]
    fn selected_section_tab_keeps_its_colour_under_the_pointer() {
        assert!(!section_tab_class(true).contains("hover:"));
        assert!(section_tab_class(false).contains("hover:text-foreground"));
        // Focus stays separate from selection in both states.
        for selected in [true, false] {
            assert!(section_tab_class(selected).contains("focus:outline-2"));
            assert!(!section_tab_class(selected).contains("bg-"));
        }
    }

    #[test]
    fn inspector_status_uses_the_list_tones() {
        assert_eq!(status_tone("Running"), theme::success());
        assert_eq!(status_tone("Pending"), theme::warning());
        assert_eq!(status_tone("Running · Not ready"), theme::warning());
        for failed in ["CrashLoopBackOff", "Failed", "ImagePullBackOff"] {
            assert_eq!(status_tone(failed), theme::danger(), "{failed}");
        }
        // Words that report no state are muted, never a failure.
        for quiet in [
            "",
            "Unknown",
            "No health reported",
            "No health conditions reported",
        ] {
            assert_eq!(classify_status(quiet), Tone::Muted, "{quiet}");
        }
    }
}
