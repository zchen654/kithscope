//! Bounded AppKit reader: preserve a character anchor, not an estimated offset.

use nsh_platform_macos::{
    ComponentContext, Components, NativeComponent,
    objc2::{
        DefinedClass, MainThreadMarker, MainThreadOnly, class, define_class, msg_send,
        rc::{Allocated, Retained},
        runtime::{AnyObject, ProtocolObject},
        sel,
    },
    objc2_app_kit::{
        NSAccessibility, NSAccessibilityElement, NSAccessibilityStaticTextRole, NSBorderType,
        NSColor, NSEvent, NSFont, NSFontWeightRegular, NSFontWeightSemibold, NSScrollView,
        NSTextDelegate, NSTextView, NSTextViewDelegate, NSView, NSViewBoundsDidChangeNotification,
    },
    objc2_foundation::{
        NSArray, NSNotification, NSNotificationCenter, NSObject, NSObjectProtocol, NSPoint,
        NSRange, NSRect, NSSize, NSString,
    },
};
use objc2_app_kit::{NSLayoutManager, NSMutableParagraphStyle, NSTextContainer, NSTextStorage};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

pub const NAME: &str = "kithscope.log-reader";
const PAGE_BYTES: usize = 32 * 1024;
/// One workload marker row ("<pod> started"), drawn in the space the page
/// leaves before the line at its time. Markers are never text.
const MARKER_ROW: f64 = 18.;
const MAX_MARKERS: usize = 16;

/// UTF-16 offsets of a page's byte offsets, counted once per page: spans
/// and indents name bytes, AppKit ranges UTF-16. Pure; tested below.
struct Utf16Index(Option<Vec<u32>>);

impl Utf16Index {
    fn new(text: &str) -> Self {
        if text.is_ascii() {
            return Self(None);
        }
        let mut at = vec![0u32; text.len() + 1];
        let mut units = 0u32;
        for (byte, ch) in text.char_indices() {
            at[byte] = units;
            units += ch.len_utf16() as u32;
        }
        at[text.len()] = units;
        Self(Some(at))
    }
    /// `byte` must be a char boundary of the indexed text.
    fn at(&self, byte: usize) -> usize {
        self.0.as_ref().map_or(byte, |at| at[byte] as usize)
    }
    fn range(&self, start: usize, end: usize) -> NSRange {
        let from = self.at(start);
        NSRange::new(from, self.at(end) - from)
    }
}

#[derive(Clone, Copy, Debug)]
struct Anchor {
    character: usize,
    line_offset: f64,
    x: f64,
}

thread_local! {
    /// Set while the reader answers `accessibilityChildren` (main thread).
    static IN_CHILDREN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Where one marker row goes: before the paragraph at `character` (UTF-16),
/// or after the last line, `row` rows into its group.
struct Marker {
    character: usize,
    end: bool,
    row: usize,
    label: Retained<AnyObject>,
    /// `<pod> <verb>`, as drawn.
    text: String,
    /// The row for VoiceOver: static text, a child of the reader's text
    /// view, framed on the drawn row. Never part of the text.
    element: Retained<NSAccessibilityElement>,
    /// Whether the page has a place for the row (its element is framed).
    placed: Cell<bool>,
}

/// A page's markers, by place: rows before line starts (bytes, with the
/// first line separate) and after the last line. Pure; tested below.
#[derive(Debug, Default, PartialEq)]
struct MarkerPlan {
    /// Rows before the first line.
    top: usize,
    /// Rows before each later line start (byte offset).
    before: std::collections::BTreeMap<usize, usize>,
    /// Rows after the last line.
    end: usize,
    /// Each marker: byte offset, whether it follows the last line, its row
    /// within its place, name, verb and tint key.
    rows: Vec<(usize, bool, usize, String, String, String)>,
}

fn plan_markers(text: &str, markers: &Value) -> MarkerPlan {
    let mut plan = MarkerPlan::default();
    for marker in markers.as_array().into_iter().flatten().take(MAX_MARKERS) {
        let (Some(offset), Some(name), Some(verb), Some(tint)) = (
            marker[0].as_u64(),
            marker[1].as_str(),
            marker[2].as_str(),
            marker[3].as_str(),
        ) else {
            continue;
        };
        let offset = offset as usize;
        // Only a line start or the end of the page.
        if offset > text.len()
            || !text.is_char_boundary(offset)
            || (offset > 0 && offset < text.len() && text.as_bytes()[offset - 1] != b'\n')
        {
            continue;
        }
        let end = offset == text.len();
        let count = if end {
            &mut plan.end
        } else if offset == 0 {
            &mut plan.top
        } else {
            plan.before.entry(offset).or_default()
        };
        let row = *count;
        *count += 1;
        plan.rows.push((
            offset,
            end,
            row,
            name.chars().take(253).collect(),
            verb.chars().take(16).collect(),
            tint.chars().take(8).collect(),
        ));
    }
    // Page order: drawing ignores it, accessibility reads in it.
    plan.rows
        .sort_by_key(|(offset, _, row, ..)| (*offset, *row));
    plan
}

/// One child in the reader's accessibility order: AppKit's own (by index)
/// or a marker row (by index).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Slot {
    Child(usize),
    Marker(usize),
}

/// AppKit's children of the text view (in text order) with the marker rows
/// (in page order) placed before the first child that starts below them.
/// Tops are screen coordinates (larger is higher); a child without a frame
/// keeps its place. Pure; tested below.
fn interleave(child_tops: &[Option<f64>], marker_tops: &[f64]) -> Vec<Slot> {
    let mut out = Vec::with_capacity(child_tops.len() + marker_tops.len());
    let mut next = 0;
    for (index, top) in child_tops.iter().enumerate() {
        if let Some(top) = top {
            while next < marker_tops.len() && *top < marker_tops[next] {
                out.push(Slot::Marker(next));
                next += 1;
            }
        }
        out.push(Slot::Child(index));
    }
    out.extend((next..marker_tops.len()).map(Slot::Marker));
    out
}

/// The "Pod changes" rotor's next item from `current` (an index into
/// `texts`, or none when VoiceOver is elsewhere), keeping only rows whose
/// text contains `filter` (case-insensitive). Pure; tested below.
fn rotor_pick(
    texts: &[&str],
    current: Option<usize>,
    forward: bool,
    filter: &str,
) -> Option<usize> {
    let filter = filter.to_lowercase();
    let matches =
        |index: &usize| filter.is_empty() || texts[*index].to_lowercase().contains(&filter);
    if forward {
        let from = current.map_or(0, |at| at + 1);
        (from..texts.len()).find(matches)
    } else {
        let to = current.unwrap_or(texts.len()).min(texts.len());
        (0..to).rev().find(matches)
    }
}

/// A marker row's accessibility element: static text whose value is the
/// row's text, as other static text keeps its content as its value.
fn marker_element(parent: &ReaderText, text: &str) -> Retained<NSAccessibilityElement> {
    let element = NSAccessibilityElement::new();
    element.setAccessibilityElement(true);
    // SAFETY: an AppKit role constant.
    element.setAccessibilityRole(Some(unsafe { NSAccessibilityStaticTextRole }));
    // SAFETY: static text's value is a string; its parent is the reader's
    // text view, which AppKit keeps weakly and which outlives the element
    // (both belong to the reader's state).
    unsafe {
        element.setAccessibilityValue(Some(&NSString::from_str(text)));
        element.setAccessibilityParent(Some(parent));
    }
    element
}

struct ReaderState {
    cx: ComponentContext,
    text: Retained<ReaderText>,
    scroll: Retained<NSScrollView>,
    layout: Retained<NSLayoutManager>,
    container: Retained<NSTextContainer>,
    _storage: Retained<NSTextStorage>,
    delegate: Retained<ReaderDelegate>,
    busy: Cell<bool>,
    following: Cell<bool>,
    wrap: Cell<bool>,
    anchor: Cell<Option<Anchor>>,
    generation: Cell<u64>,
    reset: Cell<u64>,
    known: RefCell<String>,
    markers: RefCell<Vec<Marker>>,
    /// Marker rows after the last line; the document grows by them.
    end_rows: Cell<usize>,
    marker_rule: RefCell<Option<Retained<NSColor>>>,
    /// VoiceOver's "Pod changes" rotor over the marker rows; its search
    /// delegate (held weakly by AppKit) is `delegate`.
    rotor: Retained<AnyObject>,
}

impl ReaderState {
    fn emit(&self, name: &str, data: Value) {
        self.cx.emit(
            name,
            json!({"generation":self.generation.get(),"reset":self.reset.get(),"value":data}),
        );
    }

    fn capture(&self) -> Option<Anchor> {
        self.layout.ensureLayoutForTextContainer(&self.container);
        let glyphs = self.layout.numberOfGlyphs();
        if glyphs == 0 {
            return None;
        }
        let visible = self.scroll.contentView().bounds();
        let origin = self.text.textContainerOrigin();
        let point = NSPoint::new(0., (visible.origin.y - origin.y).max(0.));
        let glyph = self
            .layout
            .glyphIndexForPoint_inTextContainer(point, &self.container)
            .min(glyphs - 1);
        let mut range = NSRange::new(0, 0);
        // SAFETY: glyph is in this completed layout; range is a writable local.
        let line = unsafe {
            self.layout
                .lineFragmentRectForGlyphAtIndex_effectiveRange(glyph, &mut range)
        };
        Some(Anchor {
            character: self.layout.characterIndexForGlyphAtIndex(range.location),
            line_offset: visible.origin.y - origin.y - line.origin.y,
            x: visible.origin.x,
        })
    }

    fn start_layout(&self) -> bool {
        if self.busy.replace(true) {
            return false;
        }
        if !self.following.get() && self.anchor.get().is_none() {
            self.anchor.set(self.capture());
        }
        true
    }

    fn finish_layout(&self, size: NSSize) {
        self.scroll
            .setFrame(NSRect::new(NSPoint::new(0., 0.), size));
        self.scroll.setHasHorizontalScroller(!self.wrap.get());
        // A document frame can change legacy/autohiding scroller geometry.
        // There are only four horizontal/vertical scroller combinations; re-tile
        // and measure native glyphs after each resulting viewport change.
        let mut viewport = self.scroll.contentSize();
        // Hidden or collapsed (no room): wrapping at no width puts every
        // character on its own line, tens of milliseconds a page for text
        // nobody sees. Lay out when the reader has room again; the anchor
        // and following state wait for it.
        if viewport.width < 1. || viewport.height < 1. {
            if self.container.size().width < 1. {
                self.container
                    .setContainerSize(NSSize::new(f64::MAX, f64::MAX));
            }
            self.busy.set(false);
            return;
        }
        let mut width = viewport.width;
        let mut height = viewport.height;
        for _ in 0..4 {
            let container_width = if self.wrap.get() {
                viewport.width.max(1.)
            } else {
                f64::MAX
            };
            self.container
                .setContainerSize(NSSize::new(container_width, f64::MAX));
            self.layout.ensureLayoutForTextContainer(&self.container);
            let used = self.layout.usedRectForTextContainer(&self.container);
            let extra = self.layout.extraLineFragmentRect();
            width = if self.wrap.get() {
                viewport.width
            } else {
                (used.origin.x + used.size.width).ceil().max(viewport.width)
            };
            // Marker rows after the last line extend the document; rows
            // before the first line are the container's top inset.
            let bottom = (used.origin.y + used.size.height).max(extra.origin.y + extra.size.height);
            let end_top = if extra.size.height > 0. {
                extra.origin.y
            } else {
                used.origin.y + used.size.height
            };
            height = (self.text.textContainerOrigin().y
                + bottom.max(end_top + self.end_rows.get() as f64 * MARKER_ROW))
            .ceil()
            .max(viewport.height);
            self.text.setFrame(NSRect::new(
                NSPoint::new(0., 0.),
                NSSize::new(width, height),
            ));
            self.scroll.tile();
            let measured = self.scroll.contentSize();
            if measured == viewport {
                break;
            }
            viewport = measured;
        }
        let max_y = (height - viewport.height).max(0.);
        let (x, y) = if self.following.get() {
            (0., max_y)
        } else if let Some(anchor) = self.anchor.get() {
            let len = self.text.string().length();
            if len == 0 || self.layout.numberOfGlyphs() == 0 {
                (0., 0.)
            } else {
                let glyph = self
                    .layout
                    .glyphIndexForCharacterAtIndex(anchor.character.min(len - 1));
                // SAFETY: character is clamped to this text; no effective range requested.
                let line = unsafe {
                    self.layout
                        .lineFragmentRectForGlyphAtIndex_effectiveRange(glyph, std::ptr::null_mut())
                };
                (
                    anchor.x,
                    (self.text.textContainerOrigin().y
                        + line.origin.y
                        + anchor
                            .line_offset
                            .clamp(0., line.size.height.next_down().max(0.)))
                    .clamp(0., max_y),
                )
            }
        } else {
            (0., 0.)
        };
        let clip = self.scroll.contentView();
        clip.setBoundsOrigin(NSPoint::new(
            x.clamp(0., (width - viewport.width).max(0.)),
            y,
        ));
        self.scroll.reflectScrolledClipView(&clip);
        self.place_marker_elements();
        self.busy.set(false);
    }

    fn scrolled(&self) {
        if self.busy.replace(true) {
            return;
        }
        if !self.following.get() {
            self.anchor.set(self.capture());
        }
        self.busy.set(false);
    }

    fn selection(&self) {
        if self.busy.replace(true) {
            return;
        }
        let range = self.text.selectedRange();
        if range.length > 0 {
            self.following.set(false);
            self.anchor.set(self.capture());
        }
        self.busy.set(false);
        self.emit(
            "selection",
            json!({"start":range.location,"end":range.location.saturating_add(range.length)}),
        );
    }

    fn apply(&self, value: &Value, size: NSSize) {
        let generation = value["generation"].as_u64().unwrap_or(0);
        let reset = value["reset"].as_u64().unwrap_or(0);
        let changed = generation != self.generation.get() || reset != self.reset.get();
        if !self.start_layout() {
            return;
        }
        // Pausing follow keeps the currently visible character. The previous
        // following state deliberately did not retain a paused anchor.
        let pausing =
            self.following.get() && !value["follow"].as_bool().unwrap_or(false) && !changed;
        let pause_anchor = pausing.then(|| self.capture()).flatten();
        self.generation.set(generation);
        self.reset.set(reset);
        if changed {
            self.anchor.set(None);
            self.text.setSelectedRange(NSRange::new(0, 0));
        }
        if pausing {
            self.anchor.set(pause_anchor);
        }
        self.following.set(
            value["follow"].as_bool().unwrap_or(false) && self.text.selectedRange().length == 0,
        );
        self.wrap.set(value["wrap"].as_bool().unwrap_or(true));
        let text = value["text"].as_str().unwrap_or("");
        let mut end = text.len().min(PAGE_BYTES);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let text = &text[..end];
        if self.text.selectedRange().length == 0 && self.known.borrow().as_str() != text {
            self.text.setString(&NSString::from_str(text));
            self.known.replace(text.to_owned());
        }
        // One color object per name and page: spans share it (and AppKit
        // coalesces runs with equal attributes).
        let colors: RefCell<std::collections::HashMap<String, Retained<NSColor>>> =
            RefCell::default();
        let palette = |name: &str| -> Retained<NSColor> {
            if let Some(color) = colors.borrow().get(name) {
                return color.clone();
            }
            let color = value["colors"][name]
                .as_str()
                .and_then(|hex| {
                    let hex = hex.strip_prefix('#').unwrap_or(hex);
                    let rgb = u32::from_str_radix(hex.get(..6)?, 16).ok()?;
                    Some(NSColor::colorWithSRGBRed_green_blue_alpha(
                        ((rgb >> 16) & 255) as f64 / 255.,
                        ((rgb >> 8) & 255) as f64 / 255.,
                        (rgb & 255) as f64 / 255.,
                        1.,
                    ))
                })
                .unwrap_or_else(NSColor::textColor);
            colors.borrow_mut().insert(name.to_owned(), color.clone());
            color
        };
        // Highlight only the exact displayed page. Selection can freeze an older page.
        if self.known.borrow().as_str() == text {
            let utf16 = Utf16Index::new(text);
            let full = utf16.range(0, text.len());
            // One edit: AppKit fixes attributes and invalidates layout once.
            self._storage.beginEditing();
            let foreground = NSString::from_str("NSColor");
            let background = NSString::from_str("NSBackgroundColor");
            let link = NSString::from_str("NSLink");
            // SAFETY: NSTextStorage owns this bounded text; ranges below are UTF-16 checked.
            unsafe {
                let _: () = msg_send![&*self._storage, removeAttribute:&*background, range:full];
                let _: () = msg_send![&*self._storage, removeAttribute:&*link, range:full];
                let _: () = msg_send![&*self._storage, addAttribute:&*foreground, value:&*palette("text"), range:full];
            }
            // Paragraph attributes change layout, never the selectable text.
            // The first line starts at zero; wrapped lines hang at the message lane.
            let paragraph_key = NSString::from_str("NSParagraphStyle");
            unsafe {
                let _: () = msg_send![&*self._storage, removeAttribute:&*paragraph_key, range:full];
            }
            // Workload markers: room before the line at their time (after the
            // last line, or above the first as the container's top inset).
            let plan = plan_markers(text, &value["markers"]);
            let mut before = plan.before.clone();
            if let Some(indents) = value["indents"].as_array() {
                for indent in indents.iter().take(100) {
                    let (Some(start), Some(end), Some(lane)) =
                        (indent[0].as_u64(), indent[1].as_u64(), indent[2].as_u64())
                    else {
                        continue;
                    };
                    let (start, end, lane) = (start as usize, end as usize, lane as usize);
                    if start > end
                        || end > text.len()
                        || lane > end - start
                        || !text.is_char_boundary(start)
                        || !text.is_char_boundary(end)
                        || !text.is_char_boundary(start + lane)
                    {
                        continue;
                    }
                    let style = NSMutableParagraphStyle::new();
                    style.setFirstLineHeadIndent(0.);
                    let prefix = self
                        ._storage
                        .attributedSubstringFromRange(utf16.range(start, start + lane));
                    // AppKit measures the actual font and Unicode source prefix.
                    let measured: NSSize = unsafe { msg_send![&*prefix, size] };
                    // Leave room for messages even in a narrow dock.
                    style.setHeadIndent(measured.width.min(size.width * 0.5));
                    if let Some(rows) = before.remove(&start) {
                        style.setParagraphSpacingBefore(rows as f64 * MARKER_ROW);
                    }
                    let range = utf16.range(start, end);
                    unsafe {
                        let _: () = msg_send![&*self._storage, addAttribute:&*paragraph_key, value:&*style, range:range];
                    }
                }
            }
            for (start, rows) in before {
                let end = text[start..]
                    .find('\n')
                    .map_or(text.len(), |at| start + at + 1);
                let style = NSMutableParagraphStyle::new();
                style.setParagraphSpacingBefore(rows as f64 * MARKER_ROW);
                let range = utf16.range(start, end);
                // SAFETY: a checked line range of this exact displayed text.
                unsafe {
                    let _: () = msg_send![&*self._storage, addAttribute:&*paragraph_key, value:&*style, range:range];
                }
            }
            let inset = plan.top as f64 * MARKER_ROW;
            if self.text.textContainerInset().height != inset {
                self.text.setTextContainerInset(NSSize::new(0., inset));
            }
            self.end_rows.set(plan.end);
            self.marker_rule
                .replace(Some(palette("muted").colorWithAlphaComponent(0.35)));
            // Rows that stay keep their accessibility element, so VoiceOver
            // keeps its place on one while the page follows.
            let mut old = self.markers.take();
            let markers = plan
                .rows
                .iter()
                .map(|(offset, end, row, name, verb, tint)| {
                    let row_text = format!("{name} {verb}");
                    let element = old
                        .iter()
                        .position(|marker| marker.text == row_text)
                        .map(|at| old.swap_remove(at).element)
                        .unwrap_or_else(|| marker_element(&self.text, &row_text));
                    Marker {
                        character: utf16.at(*offset),
                        end: *end,
                        row: *row,
                        label: marker_label(name, &palette(tint), verb, &palette("muted")),
                        text: row_text,
                        element,
                        placed: Cell::new(false),
                    }
                })
                .collect();
            self.markers.replace(markers);
            self.text.setNeedsDisplay(true);
            if let Some(spans) = value["highlights"].as_array() {
                for span in spans.iter().take(1024) {
                    let (Some(start), Some(end)) = (span[0].as_u64(), span[1].as_u64()) else {
                        continue;
                    };
                    let (start, end) = (start as usize, end as usize);
                    if start >= end
                        || end > text.len()
                        || !text.is_char_boundary(start)
                        || !text.is_char_boundary(end)
                    {
                        continue;
                    }
                    let range = utf16.range(start, end);
                    let kind = span[2].as_str().unwrap_or("");
                    let color = palette(kind);
                    let key = if kind == "search" {
                        &background
                    } else {
                        &foreground
                    };
                    unsafe {
                        let _: () = msg_send![&*self._storage, addAttribute:&**key, value:&*color, range:range];
                    }
                    if kind == "search" {
                        unsafe {
                            let _: () = msg_send![&*self._storage, addAttribute:&*foreground, value:&*palette("searchText"), range:range];
                        }
                    }
                    // A workload Pod lane links to its Pod (UID); a click
                    // filters to that Pod. The text itself is unchanged.
                    if kind.starts_with("pod")
                        && let Some(uid) = span[3].as_str().filter(|uid| uid.len() <= 256)
                    {
                        let value = NSString::from_str(&format!("kithscope-pod:{uid}"));
                        unsafe {
                            let _: () = msg_send![&*self._storage, addAttribute:&*link, value:&*value, range:range];
                        }
                    }
                }
            }
            self._storage.endEditing();
        }
        self.finish_layout(size);
    }

    /// Each marker row's top in the text view's (flipped) coordinates, or
    /// none where the page has no line for it. Drawing and accessibility
    /// share it.
    fn marker_ys(&self, markers: &[Marker]) -> Vec<Option<f64>> {
        let origin = self.text.textContainerOrigin();
        let glyphs = self.layout.numberOfGlyphs();
        let used = self.layout.usedRectForTextContainer(&self.container);
        let extra = self.layout.extraLineFragmentRect();
        let end_top = if extra.size.height > 0. {
            extra.origin.y
        } else {
            used.origin.y + used.size.height
        };
        markers
            .iter()
            .map(|marker| {
                let top = if marker.end {
                    origin.y + end_top
                } else if marker.character == 0 {
                    0.
                } else {
                    if glyphs == 0 {
                        return None;
                    }
                    // The room sits under the previous line's last fragment.
                    let glyph = self
                        .layout
                        .glyphIndexForCharacterAtIndex(marker.character - 1)
                        .min(glyphs - 1);
                    // SAFETY: glyph is in this layout; no effective range requested.
                    let line = unsafe {
                        self.layout.lineFragmentRectForGlyphAtIndex_effectiveRange(
                            glyph,
                            std::ptr::null_mut(),
                        )
                    };
                    origin.y + line.origin.y + line.size.height
                };
                Some(top + marker.row as f64 * MARKER_ROW)
            })
            .collect()
    }

    /// Frames each marker row's accessibility element on its drawn row, in
    /// the text view's coordinates: AppKit converts that to the screen when
    /// asked, so scrolling needs no update. After every layout.
    fn place_marker_elements(&self) {
        let Ok(markers) = self.markers.try_borrow() else {
            return;
        };
        if markers.is_empty() {
            return;
        }
        let x = self.text.textContainerOrigin().x;
        let width = (self.text.frame().size.width - x).max(0.);
        for (marker, y) in markers.iter().zip(self.marker_ys(&markers)) {
            marker.placed.set(y.is_some());
            if let Some(y) = y {
                marker
                    .element
                    .setAccessibilityFrameInParentSpace(NSRect::new(
                        NSPoint::new(x, y),
                        NSSize::new(width, MARKER_ROW),
                    ));
            }
        }
    }

    /// The text view's own accessibility children with each placed marker
    /// row before the first child below it.
    fn accessibility_children(&self, own: Option<Retained<NSArray>>) -> Option<Retained<NSArray>> {
        let Ok(markers) = self.markers.try_borrow() else {
            return own;
        };
        let placed: Vec<&Marker> = markers.iter().filter(|m| m.placed.get()).collect();
        if placed.is_empty() {
            return own;
        }
        let own: Vec<Retained<AnyObject>> = own.map(|own| own.to_vec()).unwrap_or_default();
        let top = |frame: NSRect| frame.origin.y + frame.size.height;
        let child_tops: Vec<Option<f64>> = own
            .iter()
            .map(|child| {
                // SAFETY: an NSObject query, then the NSAccessibility frame
                // getter the child answers.
                unsafe {
                    let answers: bool =
                        msg_send![&**child, respondsToSelector: sel!(accessibilityFrame)];
                    answers.then(|| top(msg_send![&**child, accessibilityFrame]))
                }
            })
            .collect();
        let marker_tops: Vec<f64> = placed
            .iter()
            .map(|marker| top(marker.element.accessibilityFrame()))
            .collect();
        let all: Vec<Retained<AnyObject>> = interleave(&child_tops, &marker_tops)
            .into_iter()
            .map(|slot| match slot {
                Slot::Child(at) => own[at].clone(),
                Slot::Marker(at) => element_object(&placed[at].element),
            })
            .collect();
        Some(NSArray::from_retained_slice(&all))
    }

    /// The placed marker row at `point` (screen coordinates), if any.
    fn marker_at(&self, point: NSPoint) -> Option<Retained<AnyObject>> {
        let markers = self.markers.try_borrow().ok()?;
        markers
            .iter()
            .filter(|m| m.placed.get())
            .find(|m| {
                let f = m.element.accessibilityFrame();
                point.x >= f.origin.x
                    && point.x < f.origin.x + f.size.width
                    && point.y >= f.origin.y
                    && point.y < f.origin.y + f.size.height
            })
            .map(|m| element_object(&m.element))
    }

    /// The "Pod changes" rotor's answer to VoiceOver's search.
    fn rotor_result(&self, search: &AnyObject) -> Option<Retained<AnyObject>> {
        let markers = self.markers.try_borrow().ok()?;
        let placed: Vec<&Marker> = markers.iter().filter(|m| m.placed.get()).collect();
        // SAFETY: NSAccessibilityCustomRotorSearchParameters getters
        // (currentItem is nullable, searchDirection an NSInteger enum where
        // Next is 1); targetElement is a weak, nullable getter.
        let (direction, filter, target) = unsafe {
            let current: Option<Retained<AnyObject>> = msg_send![search, currentItem];
            let direction: isize = msg_send![search, searchDirection];
            let filter: Option<Retained<NSString>> = msg_send![search, filterString];
            let target: Option<Retained<AnyObject>> =
                current.and_then(|current| msg_send![&*current, targetElement]);
            (direction, filter, target)
        };
        let current = target.and_then(|target| {
            placed.iter().position(|m| {
                Retained::as_ptr(&m.element).cast::<AnyObject>() == Retained::as_ptr(&target)
            })
        });
        let texts: Vec<&str> = placed.iter().map(|m| m.text.as_str()).collect();
        let filter = filter.map(|f| f.to_string()).unwrap_or_default();
        let marker = placed[rotor_pick(&texts, current, direction == 1, &filter)?];
        let label = NSString::from_str(&marker.text);
        // SAFETY: a new rotor result for this retained element (AppKit holds
        // it weakly; the reader owns it), with a copied label.
        unsafe {
            let alloc: Allocated<AnyObject> =
                msg_send![class!(NSAccessibilityCustomRotorItemResult), alloc];
            let result: Retained<AnyObject> =
                msg_send![alloc, initWithTargetElement: &*marker.element];
            let _: () = msg_send![&*result, setCustomLabel: &*label];
            Some(result)
        }
    }

    /// Marker rows in the room the page leaves for them. Drawn, never text:
    /// selection, copy and the reader's text skip them.
    fn draw_markers(&self, dirty: NSRect) {
        let Ok(markers) = self.markers.try_borrow() else {
            return;
        };
        if markers.is_empty() {
            return;
        }
        let origin = self.text.textContainerOrigin();
        let width = self.text.frame().size.width;
        let rule = self.marker_rule.borrow();
        for (marker, y) in markers.iter().zip(self.marker_ys(&markers)) {
            let Some(y) = y else {
                continue;
            };
            if y > dirty.origin.y + dirty.size.height || y + MARKER_ROW < dirty.origin.y {
                continue;
            }
            // SAFETY: an immutable attributed string drawn in this view's
            // flipped drawing context.
            let size: NSSize = unsafe { msg_send![&*marker.label, size] };
            unsafe {
                let _: () = msg_send![&*marker.label, drawAtPoint: NSPoint::new(origin.x, y + ((MARKER_ROW - size.height) / 2.).max(0.))];
            }
            let x = origin.x + size.width + 8.;
            if let Some(rule) = rule.as_ref()
                && x < width
            {
                // SAFETY: AppKit fill in the current drawing context.
                unsafe {
                    let _: () = msg_send![&**rule, set];
                    let _: () = msg_send![class!(NSBezierPath), fillRect: NSRect::new(
                        NSPoint::new(x, (y + MARKER_ROW / 2.).floor()),
                        NSSize::new(width - x, 1.),
                    )];
                }
            }
        }
    }
}

fn element_object(element: &Retained<NSAccessibilityElement>) -> Retained<AnyObject> {
    Retained::into_super(Retained::into_super(element.clone()))
}

/// `<pod> started` with the Pod name in its tint and the verb muted.
fn marker_label(name: &str, tint: &NSColor, verb: &str, muted: &NSColor) -> Retained<AnyObject> {
    let whole = NSString::from_str(&format!("{name} {verb}"));
    let name_range = NSRange::new(0, name.encode_utf16().count());
    let verb_range = NSRange::new(name_range.length + 1, verb.encode_utf16().count());
    let font_key = NSString::from_str("NSFont");
    let color_key = NSString::from_str("NSColor");
    // SAFETY: AppKit font-weight constants and a mutable attributed string
    // whose ranges are measured from its own UTF-16 text.
    unsafe {
        let strong = NSFont::systemFontOfSize_weight(10.5, NSFontWeightSemibold);
        let regular = NSFont::systemFontOfSize_weight(10.5, NSFontWeightRegular);
        let alloc: Allocated<AnyObject> = msg_send![class!(NSMutableAttributedString), alloc];
        let label: Retained<AnyObject> = msg_send![alloc, initWithString: &*whole];
        let _: () = msg_send![&*label, addAttribute:&*font_key, value:&*strong, range:name_range];
        let _: () = msg_send![&*label, addAttribute:&*color_key, value:tint, range:name_range];
        let _: () = msg_send![&*label, addAttribute:&*font_key, value:&*regular, range:verb_range];
        let _: () = msg_send![&*label, addAttribute:&*color_key, value:muted, range:verb_range];
        label
    }
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind=MainThreadOnly]
    #[ivars=Rc<ReaderState>]
    #[name="KithscopeLogReaderRoot"]
    struct ReaderRoot;
    unsafe impl NSObjectProtocol for ReaderRoot {}
    impl ReaderRoot {
        #[unsafe(method(isFlipped))]
        fn flipped(&self)->bool {true}
        #[unsafe(method(setFrame:))]
        fn frame(&self, frame:NSRect) {
            let outer=self.ivars().start_layout();
            // SAFETY: forwarding this NSView override to its superclass.
            let _:()=unsafe{msg_send![super(self),setFrame:frame]};
            if outer {self.ivars().finish_layout(frame.size);}
        }
        #[unsafe(method(setFrameSize:))]
        fn frame_size(&self, size:NSSize) {
            let outer=self.ivars().start_layout();
            // SAFETY: forwarding this NSView override to its superclass.
            let _:()=unsafe{msg_send![super(self),setFrameSize:size]};
            if outer {self.ivars().finish_layout(size);}
        }
    }
);

define_class!(
    #[unsafe(super(NSTextView, objc2_app_kit::NSText, NSView))]
    #[thread_kind=MainThreadOnly]
    #[ivars=Weak<ReaderState>]
    #[name="KithscopeLogReaderText"]
    struct ReaderText;
    unsafe impl NSObjectProtocol for ReaderText {}
    impl ReaderText {
        #[unsafe(method(becomeFirstResponder))]
        fn focus(&self)->bool {
            // SAFETY: inherited NSResponder method.
            let ok:bool=unsafe{msg_send![super(self),becomeFirstResponder]};
            if ok && let Some(state)=self.ivars().upgrade(){state.emit("focus",json!(true));}ok
        }
        #[unsafe(method(resignFirstResponder))]
        fn blur(&self)->bool {
            // SAFETY: inherited NSResponder method.
            let ok:bool=unsafe{msg_send![super(self),resignFirstResponder]};
            if ok && let Some(state)=self.ivars().upgrade(){state.emit("focus",json!(false));}ok
        }
        #[unsafe(method(drawRect:))]
        fn draw(&self,dirty:NSRect) {
            // SAFETY: inherited NSTextView drawing, in a saved graphics state:
            // it leaves its clip at the text container, and markers above the
            // first line draw in the container's top inset, outside it.
            unsafe{
                let _:()=msg_send![class!(NSGraphicsContext),saveGraphicsState];
                let _:()=msg_send![super(self),drawRect:dirty];
                let _:()=msg_send![class!(NSGraphicsContext),restoreGraphicsState];
            }
            if let Some(state)=self.ivars().upgrade(){state.draw_markers(dirty);}
        }
        // Marker rows are drawn, not text: VoiceOver reaches them as static
        // text children beside the text view's own, and by a rotor.
        #[unsafe(method_id(accessibilityChildren))]
        fn accessibility_children(&self)->Option<Retained<NSArray>> {
            // SAFETY: NSTextView's own children (its links and attachments).
            let own:Option<Retained<NSArray>>=unsafe{msg_send![super(self),accessibilityChildren]};
            // AppKit's own child and frame queries call back into this
            // method; a nested call answers with AppKit's children alone,
            // or it would recurse until the stack overflows.
            if IN_CHILDREN.with(|busy|busy.replace(true)) {
                own
            } else {
                let children=match self.ivars().upgrade() {
                    Some(state)=>state.accessibility_children(own),
                    None=>own,
                };
                IN_CHILDREN.with(|busy|busy.set(false));
                children
            }
        }
        #[unsafe(method_id(accessibilityHitTest:))]
        fn accessibility_hit_test(&self,point:NSPoint)->Option<Retained<AnyObject>> {
            match self.ivars().upgrade().and_then(|state|state.marker_at(point)) {
                Some(marker)=>Some(marker),
                // SAFETY: NSTextView's own hit test at this screen point.
                None=>unsafe{msg_send![super(self),accessibilityHitTest:point]},
            }
        }
        #[unsafe(method_id(accessibilityCustomRotors))]
        fn accessibility_custom_rotors(&self)->Retained<NSArray> {
            // SAFETY: NSView's own rotors (nonnull in AppKit; nil is tolerated).
            let own:Option<Retained<NSArray>>=unsafe{msg_send![super(self),accessibilityCustomRotors]};
            let mut all:Vec<Retained<AnyObject>>=own.map(|own|own.to_vec()).unwrap_or_default();
            if let Some(state)=self.ivars().upgrade()
                && state.markers.try_borrow().is_ok_and(|m|m.iter().any(|m|m.placed.get()))
            {
                all.push(state.rotor.clone());
            }
            NSArray::from_retained_slice(&all)
        }
        #[unsafe(method(keyDown:))]
        fn key(&self,event:&NSEvent) {
            if event.keyCode()==53 && let Some(state)=self.ivars().upgrade(){state.emit("escape",Value::Null);return;}
            // SAFETY: inherited NSTextView editing/selection handling.
            let _:()=unsafe{msg_send![super(self),keyDown:event]};
        }
    }
);

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind=MainThreadOnly]
    #[ivars=Weak<ReaderState>]
    #[name="KithscopeLogReaderDelegate"]
    struct ReaderDelegate;
    unsafe impl NSObjectProtocol for ReaderDelegate {}
    unsafe impl NSTextDelegate for ReaderDelegate {}
    unsafe impl NSTextViewDelegate for ReaderDelegate {
        #[unsafe(method(textViewDidChangeSelection:))]
        fn selected(&self,_note:&NSNotification){if let Some(s)=self.ivars().upgrade(){s.selection();}}
    }
    impl ReaderDelegate {
        #[unsafe(method(clipChanged:))]
        fn clip_changed(&self,_note:&NSNotification){if let Some(s)=self.ivars().upgrade(){s.scrolled();}}
        // NSAccessibilityCustomRotorItemSearchDelegate, for "Pod changes".
        #[unsafe(method_id(rotor:resultForSearchParameters:))]
        fn rotor_result(&self,_rotor:&AnyObject,search:&AnyObject)->Option<Retained<AnyObject>> {
            self.ivars().upgrade().and_then(|s|s.rotor_result(search))
        }
        #[unsafe(method(textView:clickedOnLink:atIndex:))]
        fn clicked_link(&self,_view:&NSTextView,link:&AnyObject,_index:usize)->bool {
            // Only this reader's own Pod lanes carry links.
            let uid=link.downcast_ref::<NSString>()
                .and_then(|text|text.to_string().strip_prefix("kithscope-pod:").map(str::to_owned));
            let handled=uid.is_some();
            if let (Some(uid),Some(s))=(uid,self.ivars().upgrade()){s.emit("pod",json!(uid));}
            handled
        }
    }
);

struct Reader {
    root: Retained<ReaderRoot>,
}

impl Reader {
    fn new(cx: ComponentContext) -> Self {
        let mtm =
            MainThreadMarker::new().expect("NSH native component factory runs on main thread");
        let state = Rc::new_cyclic(|weak| {
            let storage = NSTextStorage::new();
            let layout = NSLayoutManager::new();
            let container = NSTextContainer::new();
            container.setLineFragmentPadding(0.);
            container.setWidthTracksTextView(false);
            container.setHeightTracksTextView(false);
            storage.addLayoutManager(&layout);
            layout.addTextContainer(&container);
            layout.setAllowsNonContiguousLayout(false);
            let this = ReaderText::alloc(mtm).set_ivars(weak.clone());
            // SAFETY: NSTextView initializer with this retained TextKit1 container.
            let text: Retained<ReaderText> = unsafe {
                msg_send![super(this),initWithFrame:NSRect::new(NSPoint::new(0.,0.),NSSize::new(100.,100.)),textContainer:&*container]
            };
            text.setEditable(false);
            text.setSelectable(true);
            text.setRichText(false);
            text.setDrawsBackground(false);
            text.setVerticallyResizable(false);
            text.setHorizontallyResizable(false);
            text.setTextContainerInset(NSSize::new(0., 0.));
            // SAFETY: immutable AppKit font-weight constant.
            text.setFont(Some(&NSFont::monospacedSystemFontOfSize_weight(
                11.,
                unsafe { NSFontWeightRegular },
            )));
            text.setTextColor(Some(&NSColor::textColor()));
            // Pod lanes keep their tint; a link shows only the pointing hand.
            // SAFETY: class messages building an immutable one-entry dictionary.
            unsafe {
                let cursor: Retained<AnyObject> = msg_send![class!(NSCursor), pointingHandCursor];
                let key = NSString::from_str("NSCursor");
                let attributes: Retained<AnyObject> =
                    msg_send![class!(NSDictionary), dictionaryWithObject:&*cursor, forKey:&*key];
                let _: () = msg_send![&*text, setLinkTextAttributes:&*attributes];
            }
            text.setAccessibilityLabel(Some(&NSString::from_str("Retained log text")));
            let this = ReaderDelegate::alloc(mtm).set_ivars(weak.clone());
            // SAFETY: NSObject initializer for our delegate subclass.
            let delegate: Retained<ReaderDelegate> = unsafe { msg_send![super(this), init] };
            text.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            // SAFETY: a new rotor whose search delegate (held weakly) is
            // this reader's retained delegate; the label is copied.
            let rotor: Retained<AnyObject> = unsafe {
                let label = NSString::from_str("Pod changes");
                let alloc: Allocated<AnyObject> =
                    msg_send![class!(NSAccessibilityCustomRotor), alloc];
                msg_send![alloc, initWithLabel: &*label, itemSearchDelegate: &*delegate]
            };
            let scroll = NSScrollView::initWithFrame(
                NSScrollView::alloc(mtm),
                NSRect::new(NSPoint::new(0., 0.), NSSize::new(100., 100.)),
            );
            scroll.setBorderType(NSBorderType::NoBorder);
            scroll.setDrawsBackground(false);
            scroll.setHasVerticalScroller(true);
            scroll.setAutohidesScrollers(true);
            scroll.setDocumentView(Some(&text));
            ReaderState {
                cx,
                text,
                scroll,
                layout,
                container,
                _storage: storage,
                delegate,
                busy: Cell::new(false),
                following: Cell::new(false),
                wrap: Cell::new(true),
                anchor: Cell::new(None),
                generation: Cell::new(0),
                reset: Cell::new(0),
                known: RefCell::new(String::new()),
                markers: RefCell::new(Vec::new()),
                end_rows: Cell::new(0),
                marker_rule: RefCell::new(None),
                rotor,
            }
        });
        let this = ReaderRoot::alloc(mtm).set_ivars(state.clone());
        // SAFETY: NSView initializer for the root subclass with installed state.
        let root: Retained<ReaderRoot> = unsafe {
            msg_send![super(this),initWithFrame:NSRect::new(NSPoint::new(0.,0.),NSSize::new(100.,100.))]
        };
        root.addSubview(&state.scroll);
        let clip = state.scroll.contentView();
        clip.setPostsBoundsChangedNotifications(true);
        // SAFETY: selector belongs to our retained delegate; observed object is this reader's clip.
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                &state.delegate,
                sel!(clipChanged:),
                Some(NSViewBoundsDidChangeNotification),
                Some(&clip),
            );
        }
        Self { root }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        let state = self.root.ivars();
        state.text.setDelegate(None);
        // SAFETY: unregister this exact retained delegate before its state drops.
        unsafe {
            NSNotificationCenter::defaultCenter().removeObserver(&state.delegate);
        }
    }
}

impl NativeComponent for Reader {
    fn view(&self) -> Retained<NSView> {
        Retained::into_super(self.root.clone())
    }
    fn set_prop(&mut self, name: &str, value: Option<&Value>) {
        if name == "state" {
            self.root
                .ivars()
                .apply(value.unwrap_or(&Value::Null), self.root.bounds().size);
        }
    }
    fn command(&mut self, name: &str, _args: &Value) {
        let s = self.root.ivars();
        match name {
            "focus" => {
                if let Some(window) = self.root.window() {
                    window.makeFirstResponder(Some(&s.text));
                }
            }
            "snapshot" => {
                let visible = s.capture();
                s.emit("snapshot",json!({"requested_character":s.anchor.get().map(|a|a.character),"visible_character":visible.map(|a|a.character),"y":s.scroll.contentView().bounds().origin.y}));
            }
            _ => {}
        }
    }
}

pub fn components() -> Components {
    let registry = Components::default();
    registry.register(NAME, Rc::new(|cx| Box::new(Reader::new(cx))));
    registry
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_ranges_match_counting_from_the_start() {
        for text in ["plain ascii\nline", "é1 ✓ 😀 x\n日本語 tail", ""] {
            let index = Utf16Index::new(text);
            let bounds: Vec<usize> = (0..=text.len())
                .filter(|&b| text.is_char_boundary(b))
                .collect();
            for &start in &bounds {
                for &end in bounds.iter().filter(|&&end| end >= start) {
                    let range = index.range(start, end);
                    assert_eq!(range.location, text[..start].encode_utf16().count());
                    assert_eq!(range.length, text[start..end].encode_utf16().count());
                }
            }
        }
    }

    #[test]
    fn markers_go_to_line_starts_or_the_end_and_never_into_text() {
        let text = "a 😀\nbb\ncc\n";
        let markers = json!([
            [0, "web-0", "started", "pod0"],
            [7, "web-1", "deleted", "pod1"],
            [7, "web-2", "restarted", "pod2"],
            [text.len(), "web-3", "started", "pod3"],
            // Mid-line, inside a character, past the end, or malformed.
            [8, "x", "started", "pod0"],
            [4, "x", "started", "pod0"],
            [99, "x", "started", "pod0"],
            ["7", "x", "started", "pod0"],
        ]);
        let plan = plan_markers(text, &markers);
        assert_eq!(plan.top, 1);
        assert_eq!(plan.before, [(7, 2)].into());
        assert_eq!(plan.end, 1);
        assert_eq!(
            plan.rows
                .iter()
                .map(|(offset, end, row, name, _, _)| (*offset, *end, *row, name.as_str()))
                .collect::<Vec<_>>(),
            vec![
                (0, false, 0, "web-0"),
                (7, false, 0, "web-1"),
                (7, false, 1, "web-2"),
                (text.len(), true, 0, "web-3"),
            ]
        );
        // An empty page puts every marker after its (absent) last line.
        let plan = plan_markers("", &json!([[0, "web-0", "deleted", "pod0"]]));
        assert_eq!((plan.top, plan.end), (0, 1));
        // Bounded.
        let many: Vec<_> = (0..40)
            .map(|_| json!([0, "p", "started", "pod0"]))
            .collect();
        assert_eq!(plan_markers(text, &json!(many)).top, MAX_MARKERS);
    }

    #[test]
    fn markers_are_in_page_order_for_accessibility() {
        let text = "aa\nbb\ncc\n";
        let plan = plan_markers(
            text,
            &json!([
                [text.len(), "web-3", "started", "pod3"],
                [6, "web-2", "deleted", "pod2"],
                [3, "web-1", "restarted", "pod1"],
                [6, "web-4", "started", "pod4"],
                [0, "web-0", "started", "pod0"],
            ]),
        );
        assert_eq!(
            plan.rows
                .iter()
                .map(|(offset, _, row, name, _, _)| (*offset, *row, name.as_str()))
                .collect::<Vec<_>>(),
            vec![
                (0, 0, "web-0"),
                (3, 0, "web-1"),
                (6, 0, "web-2"),
                (6, 1, "web-4"),
                (text.len(), 0, "web-3"),
            ]
        );
    }

    #[test]
    fn marker_rows_go_between_the_children_around_them() {
        use Slot::{Child, Marker};
        // Screen tops (larger is higher): links on lines at 100, 80 and 40;
        // a row at 60 sits between the second and third.
        assert_eq!(
            interleave(&[Some(100.), Some(80.), Some(40.)], &[60.]),
            vec![Child(0), Child(1), Marker(0), Child(2)]
        );
        // Above every child, below every child, with no children, and past
        // a child without a frame.
        assert_eq!(
            interleave(&[Some(50.), None, Some(30.)], &[70., 40., 10.]),
            vec![
                Marker(0),
                Child(0),
                Child(1),
                Marker(1),
                Child(2),
                Marker(2)
            ]
        );
        assert_eq!(interleave(&[], &[5., 1.]), vec![Marker(0), Marker(1)]);
        assert_eq!(interleave(&[None, None], &[]), vec![Child(0), Child(1)]);
    }

    #[test]
    fn pod_changes_rotor_steps_through_rows_with_a_filter() {
        let texts = ["web-0 started", "web-1 deleted", "web-0 restarted"];
        // From outside the rows: the first going forward, the last back.
        assert_eq!(rotor_pick(&texts, None, true, ""), Some(0));
        assert_eq!(rotor_pick(&texts, None, false, ""), Some(2));
        assert_eq!(rotor_pick(&texts, Some(0), true, ""), Some(1));
        assert_eq!(rotor_pick(&texts, Some(2), true, ""), None);
        assert_eq!(rotor_pick(&texts, Some(0), false, ""), None);
        assert_eq!(rotor_pick(&texts, Some(2), false, ""), Some(1));
        // VoiceOver's typed filter, case-insensitive.
        assert_eq!(rotor_pick(&texts, Some(0), true, "WEB-0"), Some(2));
        assert_eq!(rotor_pick(&texts, None, false, "deleted"), Some(1));
        assert_eq!(rotor_pick(&texts, None, true, "missing"), None);
        assert_eq!(rotor_pick(&[], None, false, ""), None);
    }
}
