//! Test roots on a desktop environment: since NSH 0.7 a Rust root renders
//! into the hidden app host unless it declares a window, as Kithscope's TSX
//! root gets one implicitly.

use nsh_core::element::{Component, IntoElement, NoEvent, Root, Scope, desktop::window};
use std::marker::PhantomData;

pub(crate) struct Windowed<C>(PhantomData<C>);

impl<C: Component> Component for Windowed<C>
where
    C::Props: Default,
{
    type Props = C::Props;
    type Event = NoEvent;

    fn view(_: Self::Props, _: Scope<NoEvent>) -> impl IntoElement {
        window()
            .id("main")
            .content(|| C::element(C::Props::default()))
    }
}

/// `Root::of::<C>()` shown in the main window.
pub(crate) fn root<C: Component>() -> Root
where
    C::Props: Default,
{
    Root::of::<Windowed<C>>()
}
