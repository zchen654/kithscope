use crate::native_log_reader;
use nsh_base::{Editor, EditorApi, EditorPosition, EditorRange, EditorSelection, editor};
use nsh_core::{
    element::{NativeEvent, native},
    prelude::*,
};
use nsh_platform_macos as platform;
use platform::objc2::{class, msg_send, runtime::Bool};
use platform::objc2_foundation::NSString;
use serde_json::json;
use std::{collections::VecDeque, time::Duration};

fn line(n: u32) -> String {
    let mut s = format!("row-{n:03} 支付 😀 café");
    for part in 0..16 {
        s.push_str(&format!(" | {n:03}.{part:02} synthetic"));
    }
    s
}

fn utf16_index(text: &str, needle: &str) -> u32 {
    text[..text.find(needle).expect("known fixture marker")]
        .encode_utf16()
        .count() as u32
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Native,
    Stock,
    Anchored,
}

impl Mode {
    fn selected() -> Self {
        match std::env::args().nth(1).as_deref() {
            Some("native") => Self::Native,
            Some("stock") => Self::Stock,
            Some("anchored") => Self::Anchored,
            _ => panic!("choose native, stock or anchored via the comparison runner"),
        }
    }
}

#[derive(Clone, Copy)]
struct Fixture {
    mode: Mode,
    api: ComponentRef<Editor>,
    page: Signal<String>,
    count: Signal<u32>,
    expanded: Signal<bool>,
    wrap: Signal<bool>,
    selected: Signal<bool>,
    annotated: Signal<bool>,
    ended: Signal<bool>,
    follow: Signal<bool>,
    reset: Signal<u64>,
    records: Stored<VecDeque<String>>,
}

impl Fixture {
    fn editor(self) -> std::rc::Rc<EditorApi> {
        self.api.api::<EditorApi>().expect("mounted editor")
    }

    fn top(self) -> u32 {
        if self.mode == Mode::Native {
            // Test bundle returns the first actual TextKit line fragment.
            unsafe {
                let index: usize = msg_send![class!(KSReaderProbe), topCharacter];
                index as u32
            }
        } else {
            let ed = self.editor();
            ed.position_to_offset(ed.visible_range().start)
        }
    }

    fn place(self, character: u32, inset: f32) {
        if self.mode == Mode::Native {
            unsafe {
                let _: () = msg_send![class!(KSReaderProbe), scrollToCharacter: character as usize, inset: inset as f64];
            }
        } else {
            let ed = self.editor();
            let pos = ed.offset_to_position(character);
            let mut scroll = ed.scroll_offset();
            scroll.y = px(Self::document_y(&ed, pos) + inset);
            ed.set_scroll_offset(scroll);
        }
    }

    fn document_y(ed: &EditorApi, pos: EditorPosition) -> f32 {
        let y = |p| ed.range_bounds(EditorRange::new(p, p))[0].bounds.origin.y.0;
        y(pos) - y(EditorPosition::new(0, 0))
    }

    fn resize(self, expanded: bool, wrap: bool) {
        self.expanded.set(expanded);
        self.wrap.set(wrap);
    }

    fn snapshot(self, stage: &str) {
        let offset = self.top();
        let units = self
            .page
            .with(|s| s.encode_utf16().take(offset as usize).collect::<Vec<_>>());
        let prefix = String::from_utf16_lossy(&units);
        let row = prefix.bytes().filter(|b| *b == b'\n').count();
        let col = prefix
            .rsplit('\n')
            .next()
            .unwrap_or("")
            .encode_utf16()
            .count();
        println!(
            "{}",
            json!({"stage":stage,"top":offset,"row":row,"column":col,"ingested":self.count.get(),"displayed":self.page.with(|p|p.lines().count()),"wrap":self.wrap.get(),"expanded":self.expanded.get()})
        );
    }

    fn append(self) {
        if self.ended.get() {
            return;
        }
        let n = self.count.get();
        self.count.set(n + 1);
        self.records.with(|records| {
            records.push_back(line(n));
            let mut bytes = records
                .iter()
                .map(|s| s.len() + 1)
                .sum::<usize>()
                .saturating_sub(1);
            while records.len() > 100 || bytes > 32 * 1024 {
                bytes -= records.pop_front().unwrap().len() + 1;
            }
            if !self.selected.get() {
                self.page.set(
                    records
                        .iter()
                        .map(String::as_str)
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
            }
        });
    }
}

async fn settle() {
    // Let the platform present the new mount and return its scroll events
    // before the next synthesized drag or keyboard gesture.
    timer(Duration::from_millis(350)).await;
}

async fn compare(f: Fixture) {
    timer(Duration::from_millis(800)).await;
    unsafe {
        let _: () = msg_send![class!(KSReaderProbe), showWindow];
    }
    settle().await;
    let initial = f.page.get();
    for (round, needle) in ["016.10 synthetic", "027.10 synthetic"]
        .into_iter()
        .enumerate()
    {
        f.place(utf16_index(&initial, needle), 2.);
        settle().await;
        f.snapshot(&format!("{round}-initial"));
        for (name, height, wrap) in [
            ("expand", true, true),
            ("collapse", false, true),
            ("unwrap", false, false),
            ("rewrap", false, true),
        ] {
            f.resize(height, wrap);
            settle().await;
            f.snapshot(&format!("{round}-{name}"));
        }
    }
    if f.mode == Mode::Anchored {
        f.annotated.set(true);
        settle().await;
    }
    let begin = utf16_index(&initial, "018.15 synthetic");
    let end = utf16_index(&initial, "020.00 synthetic");
    let first = initial.find("018.15 synthetic").unwrap();
    let last = initial.find("020.00 synthetic").unwrap();
    let expected = &initial[first..last];
    unsafe {
        let _: () = msg_send![class!(KSReaderProbe), clearBoard];
    }
    f.place(begin, -18.);
    settle().await;
    f.snapshot("before-copy");
    if f.mode == Mode::Anchored {
        unsafe {
            let _: () = msg_send![class!(KSReaderProbe), savePanel];
        }
    }
    if f.mode == Mode::Native {
        unsafe {
            let _: () =
                msg_send![class!(KSReaderProbe), dragFromCharacter:begin as usize, to:end as usize];
        }
    } else {
        let ed = f.editor();
        let point = |offset| {
            let pos = ed.offset_to_position(offset);
            let r = ed.range_bounds(EditorRange::new(pos, pos))[0].page_bounds;
            (
                f64::from(r.origin.x.0) + 0.2,
                f64::from(r.origin.y.0 + r.size.height.0 / 2.),
            )
        };
        let (x, y) = point(begin);
        let (xx, yy) = point(end);
        unsafe {
            let _: () = msg_send![class!(KSReaderProbe), dragFromX:x, y:y, toX:xx, y:yy];
        }
    }
    settle().await;
    let count = f.count.get();
    let displayed = f.page.get();
    timer(Duration::from_millis(650)).await;
    unsafe {
        if f.mode == Mode::Native {
            let _: () = msg_send![class!(KSReaderProbe), copyNativeSelection];
        } else {
            let _: () = msg_send![class!(KSReaderProbe), copyShortcut];
        }
    }
    settle().await;
    let exact: Bool =
        unsafe { msg_send![class!(KSReaderProbe), copied:&*NSString::from_str(expected)] };
    println!(
        "{}",
        json!({"stage":"copy","exact":exact.as_bool(),"selected":f.selected.get(),"frozen":displayed==f.page.get(),"new_records":f.count.get()-count,"expected_bytes":expected.len(),"newlines":expected.matches('\n').count()})
    );
    if f.mode == Mode::Anchored {
        let ed = f.editor();
        let positions = ed.visible_note_positions();
        let copy_skipped_note = positions.len() == 2
            && !ed.selected_text().contains("synthetic-pod")
            && ed.selected_text() == expected;
        let rotor: Bool = unsafe { msg_send![class!(KSReaderProbe), hasPodRotor] };
        f.reset.set(2);
        f.follow.set(true);
        settle().await;
        settle().await;
        f.ended.set(true);
        settle().await;
        let tail_visible =
            ed.visible_range().end.line + 1 >= f.page.with(|p| p.lines().count() as u32);
        println!(
            "{}",
            json!({"stage":"annotations","copy_skipped_note":copy_skipped_note,"rotor":rotor.as_bool(),"reset_selection":ed.selected_text().is_empty(),"tail_visible":tail_visible,"can_undo":ed.can_undo()})
        );
    }
    platform::quit_app();
}

#[component]
fn Comparison() -> impl IntoElement {
    let initial: VecDeque<_> = (0..40).map(line).collect();
    let f = Fixture {
        mode: Mode::selected(),
        api: component_ref(),
        page: signal(
            initial
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        count: signal(40),
        expanded: signal(false),
        wrap: signal(true),
        selected: signal(false),
        annotated: signal(false),
        ended: signal(false),
        follow: signal(false),
        reset: signal(1),
        records: stored(initial),
    };
    set_interval(Duration::from_millis(200), move || f.append());
    spawn(compare(f));
    let reader = if f.mode == Mode::Native {
        native(native_log_reader::NAME)
            .prop("state",move ||json!({"text":f.page.get(),"generation":1,"reset":1,"follow":false,"wrap":f.wrap.get(),
                "foreground":"#181818","background":"#ffffff"}))
            .on_native_event(move |e: &NativeEvent| {
                if e.name.as_ref()=="selection" { f.selected.set(e.data["value"]["start"]!=e.data["value"]["end"]); }
            }).flex_1().into_element()
    } else if f.mode == Mode::Anchored {
        crate::log_reader::reader(f.api,
            move || {
                let text=f.page.get();
                let markers=if f.annotated.get(){vec![json!([text.find("row-019").unwrap(),"synthetic-pod","started","pod0"]),json!([text.len(),"other-pod","resumed","pod0"])]}else{vec![]};
                json!({"text":text,"generation":1,"reset":f.reset.get(),"follow":f.follow.get(),"wrap":f.wrap.get(),"markers":markers,"colors":{"pod0":"#50618a"}})
            },
            move || crate::log_reader::Layout {expanded:f.expanded.get(), visible:true, ..Default::default()},
            move |e| { if e.name.as_ref()=="selection" {f.selected.set(e.data["value"]["start"] != e.data["value"]["end"]);} }
        ).into_element()
    } else {
        editor()
            .component_ref(&f.api)
            .read_only(true)
            .line_numbers(false)
            .soft_wrap(move || f.wrap.get())
            .font_size(px(11.))
            .line_height(px(16.))
            .value(move || Some(SharedString::from(f.page.get())))
            .on_selection_change(move |s: &Vec<EditorSelection>| {
                f.selected.set(s.iter().any(|s| s.head != s.anchor))
            })
            .flex_1()
            .min_h(px(0.))
            .into_element()
    };
    view().flex_1().child(
        view()
            .w(px(510.))
            .h(move || px(if f.expanded.get() { 470. } else { 170. }))
            .child(reader),
    )
}

pub fn run() -> std::process::ExitCode {
    assert!(
        std::env::var_os("KITHSCOPE_READER_PROBE").is_some(),
        "use the fixture runner"
    );
    unsafe {
        let _: () = msg_send![class!(KSReaderProbe), initializeBoard];
    }
    let exit = platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<Comparison>()),
        platform::AppOptions {
            title: "Kithscope synthetic reader comparison".into(),
            app_id: "local.kithscope.reader-comparison".into(),
            background: true,
            size: (620, 570),
            components: {
                let registry = native_log_reader::components();
                crate::log_rotor::register(&registry);
                registry
            },
            ..Default::default()
        },
    );
    unsafe {
        let _: () = msg_send![class!(KSReaderProbe), releaseBoard];
    }
    exit
}
