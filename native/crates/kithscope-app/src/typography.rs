//! Semantic text styles, shared by every native surface.
use nsh_core::prelude::*;

/// Semantic text styles (UI_DESIGN.md › Typography). Every product text uses
/// one; sizes, line heights and weights are not chosen per site.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextStyle {
    /// Page title: Overview, Settings, Logs, a resource page, Edit and Review.
    Display,
    /// List header title, inspector resource name.
    Title,
    /// Section headings in pages, inspectors and Settings.
    Section,
    /// Table cells, fact values, control labels.
    Body,
    /// Stress inside body: notice titles, container names.
    BodyStrong,
    /// Secondary lines, fact labels, descriptions, status text, section tabs.
    Caption,
    /// Selected section tab, compact outlined actions.
    Label,
    /// Count badges, keyboard hints, session context.
    Meta,
    /// YAML, diffs and log lines.
    Code,
}
impl TextStyle {
    pub const fn size(self) -> f32 {
        match self {
            Self::Display => 20.,
            Self::Title => 15.,
            Self::Section | Self::Body | Self::BodyStrong => 13.,
            Self::Caption | Self::Label | Self::Code => 12.,
            Self::Meta => 11.,
        }
    }
    pub const fn line(self) -> f32 {
        match self {
            Self::Display => 26.,
            Self::Title => 20.,
            Self::Section | Self::Body | Self::BodyStrong | Self::Code => 18.,
            Self::Caption | Self::Label => 16.,
            Self::Meta => 14.,
        }
    }
    pub const fn weight(self) -> FontWeight {
        match self {
            Self::Display | Self::Title | Self::Section => FontWeight::SEMIBOLD,
            Self::BodyStrong | Self::Label => FontWeight::MEDIUM,
            _ => FontWeight::NORMAL,
        }
    }
}
/// Applies a [`TextStyle`]: size, line height, weight (and the monospaced
/// family for code). Counts and ages add `tabular_nums()`.
pub trait Typeset: Styled {
    fn typeset(self, style: TextStyle) -> Self {
        let styled = self
            .text_size(px(style.size()))
            .line_height(px(style.line()))
            .font_weight(style.weight());
        if style == TextStyle::Code {
            styled.font_family("monospace")
        } else {
            styled
        }
    }
}
impl<T: Styled> Typeset for T {}
