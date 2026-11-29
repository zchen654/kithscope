//! Native input dismissal without intercepting the destination's press.
use nsh_core::{element::overlay, prelude::*};

/// A zero-sized overlay observes outside presses while this field owns focus.
/// The core excludes its anchor, and still delivers the press to its destination.
pub(crate) fn dismiss_outside(field: ElementRef) -> impl IntoElement {
    let focused = signal(false);
    field.on_focus_in(move || focused.set(true));
    field.on_focus_out(move || focused.set(false));
    let dismiss = move || {
        if focused.get_untracked() {
            focused.set(false);
            field.blur();
        }
    };
    view()
        .absolute()
        .w(px(0.))
        .h(px(0.))
        .style_when(move || !focused.get(), |s| s.hidden())
        .child(
            overlay()
                .anchor_content(&field)
                .w(px(0.))
                .h(px(0.))
                .on_press_outside(move |_: &Point<Points>| dismiss())
                .on_cancel(dismiss),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::element::{Root, input};
    use nsh_engine::EngineConfig;
    use nsh_testing::Headless;

    #[component]
    fn SearchHarness() -> impl IntoElement {
        let field = element_ref();
        let query = signal(String::new());
        let presses = signal(0u32);
        view()
            .w(px(600.))
            .h(px(300.))
            .child(
                input()
                    .h(px(26.))
                    .element_ref(&field)
                    .label("Search")
                    .value(query)
                    .on_change(move |v: &str| query.set(v.into())),
            )
            .child(dismiss_outside(field))
            .child(
                view()
                    .h(px(100.))
                    .label("Empty background")
                    .focusable(false)
                    .on_press(move || presses.set(presses.get_untracked() + 1))
                    .child(text(move || {
                        format!("Background presses: {}", presses.get())
                    })),
            )
    }

    #[test]
    fn outside_press_ends_editing_without_clearing_or_intercepting_the_destination() {
        let mut app = Headless::start(EngineConfig::new(Root::of::<SearchHarness>())).unwrap();
        app.wait_for("label:Search").unwrap();
        app.type_text("label:Search", "api").unwrap();
        app.press("label:Empty background").unwrap();
        assert!(app.screen().shows("Background presses: 1"));
        app.press_key("x").unwrap();
        assert_eq!(
            app.screen().input_text("label:Search").unwrap(),
            Some("api")
        );
        app.type_text("label:Search", "-v2").unwrap();
        app.press_key("escape").unwrap();
        app.press_key("x").unwrap();
        assert_eq!(
            app.screen().input_text("label:Search").unwrap(),
            Some("api-v2")
        );
    }
}
