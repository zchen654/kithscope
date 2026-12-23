//! Development-only capture for a packaged Kithscope app. Never shipped.
//!
//! Loaded into a *diagnostic copy* of a package through `DYLD_INSERT_LIBRARIES`
//! (see `README.md` and the `capture` script). The package executable is not
//! changed. A background thread reads one-line commands appended to
//! `$KITHSCOPE_CAPTURE_DIR/commands` and acts on the app's main window in
//! process: pictures through `cacheDisplayInRect:` (no Screen Recording
//! permission) and events posted to this process only (no Accessibility
//! permission; no other app receives input; the app is never activated unless
//! `activate` is sent). Results are appended to `$KITHSCOPE_CAPTURE_DIR/results`
//! as `<line> ok|error <detail>`.
//!
//! Commands: `display` (secondary/active/visible), `shot NAME`, `click X Y`, `dclick X Y`, `hover X Y`, `key SPEC`,
//! `appkey SPEC` (through NSApplication, so the app's key monitors see it
//! without a key window), `type TEXT`, `resize W H`,
//! `appearance light|dark|system` (window appearance; the app's own setting
//! wins), `activate`, `makekey`, `close` (red button), `reopen` (Dock reopen),
//! `fullscreen` (toggle the window's full screen), `info`, `windows` (every window: class, title, shown, can be main, size), `views` (views in every window's tree, NSH's among them), `roots FILE` (the detached roots of the view addresses listed in FILE), `ax NAME` (the window's accessibility tree, as AppKit hands it to
//! VoiceOver, written to `NAME.ax.txt`), `focus` (the focused accessibility
//! element), `clickax LABEL[#N]` (click the centre of the Nth element with
//! that accessibility label, title or value), `ime TEXT` and `imecommit TEXT`
//! (marked text, then committed text, through the focused text input client), `axburst LABEL[#N]|X Y W H N` (clickax, then sample a rectangle every 8 ms), and `clickburst CX CY SX SY N` (click, then sample a patch about
//! every 8 ms from this thread while the main thread animates), `scroll X Y DY
//! N MS` (N pixel wheel events of DY points, MS apart: a steady scroll), and `keyburst
//! CHAR X Y W H N` (type a key, then report the milliseconds until that
//! rectangle's rendering changes; a typing-latency probe).
use dispatch2::DispatchQueue;
use objc2::{msg_send, rc::Retained, runtime::AnyObject, MainThreadMarker};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSApplication, NSBitmapImageFileType, NSBitmapImageRepPropertyKey, NSEvent,
    NSEventModifierFlags, NSEventType, NSView, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{NSDictionary, NSPoint, NSSize, NSString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

#[used]
#[link_section = "__DATA,__mod_init_func"]
static INIT: extern "C" fn() = init;

extern "C" fn init() {
    if let Ok(dir) = std::env::var("KITHSCOPE_CAPTURE_DIR") {
        let dir = PathBuf::from(dir);
        let _ = fs::create_dir_all(&dir);
        std::thread::spawn(move || commands(&dir));
    }
}

fn commands(dir: &Path) {
    let source = dir.join("commands");
    let mut done = 0usize;
    loop {
        std::thread::sleep(Duration::from_millis(50));
        let Ok(text) = fs::read_to_string(&source) else {
            continue;
        };
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        while done < lines.len() {
            let line = lines[done].clone();
            done += 1;
            if line.starts_with("clickburst ") || line.starts_with("keyburst ") || line.starts_with("axburst ") || line.starts_with("scroll ") {
                let result = if line.starts_with("scroll ") {
                    scroll(&line)
                } else if line.starts_with("keyburst ") {
                    keyburst(&line)
                } else if line.starts_with("axburst ") {
                    ax_burst(&line)
                } else {
                    burst(&line)
                };
                let entry = match result {
                    Ok(detail) => format!("{done} ok {detail}\n"),
                    Err(detail) => format!("{done} error {detail}\n"),
                };
                if let Ok(mut file) = fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(dir.join("results"))
                {
                    let _ = file.write_all(entry.as_bytes());
                }
                continue;
            }
            let target = dir.to_owned();
            let mut out = Err::<String, String>("not run".into());
            let slot = &mut out;
            DispatchQueue::main().exec_sync(move || *slot = run(&target, &line));
            let entry = match out {
                Ok(detail) => format!("{done} ok {detail}\n"),
                Err(detail) => format!("{done} error {detail}\n"),
            };
            if let Ok(mut file) = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("results"))
            {
                let _ = file.write_all(entry.as_bytes());
            }
        }
    }
}

fn window(mtm: MainThreadMarker) -> Option<Retained<NSWindow>> {
    let app = NSApplication::sharedApplication(mtm);
    app.windows()
        .iter()
        .filter(|w| w.contentView().is_some())
        // The workspace window, not a popup or menu panel. A shown window wins
        // over NSH's hidden app host (0.7), however large; with none shown (the
        // window closed to the Dock) the largest still answers `reopen`.
        .filter(|w| w.canBecomeMainWindow())
        .max_by(|a, b| {
            let (fa, fb) = (a.frame().size, b.frame().size);
            (a.isVisible(), fa.width * fa.height)
                .partial_cmp(&(b.isVisible(), fb.width * fb.height))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
}

fn to_window(window: &NSWindow, x: f64, y: f64) -> NSPoint {
    let height = window.contentView().map_or(0.0, |v| v.frame().size.height);
    NSPoint::new(x, height - y)
}

fn now() -> f64 {
    objc2_foundation::NSProcessInfo::processInfo().systemUptime()
}

fn mouse(
    window: &NSWindow,
    kind: NSEventType,
    x: f64,
    y: f64,
    clicks: isize,
) -> Option<Retained<NSEvent>> {
    NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        kind,
        to_window(window, x, y),
        NSEventModifierFlags::empty(),
        now(),
        window.windowNumber(),
        None,
        0,
        clicks,
        if clicks > 0 { 1.0 } else { 0.0 },
    )
}

fn hover(window: &NSWindow, x: f64, y: f64) -> Result<String, String> {
    let event = mouse(window, NSEventType::MouseMoved, x, y, 0).ok_or("no event")?;
    let content = window.contentView().ok_or("no content")?;
    // A posted move reaches only the first responder; NSH's views read the
    // pointer themselves, so hand the move to the view under it.
    // SAFETY: the content view's superview is the window's frame view.
    let outer = unsafe { content.superview() };
    let p = outer.map_or(event.locationInWindow(), |o| {
        o.convertPoint_fromView(event.locationInWindow(), None)
    });
    let view = content.hitTest(p).ok_or("nothing under the pointer")?;
    view.mouseMoved(&event);
    Ok(String::new())
}

fn key(window: &NSWindow, spec: &str) -> Result<String, String> {
    let mut flags = NSEventModifierFlags::empty();
    let mut name = spec;
    while let Some((m, rest)) = name.split_once('+').filter(|(_, r)| !r.is_empty()) {
        flags |= match m {
            "cmd" => NSEventModifierFlags::Command,
            "shift" => NSEventModifierFlags::Shift,
            "alt" => NSEventModifierFlags::Option,
            "ctrl" => NSEventModifierFlags::Control,
            _ => return Err(format!("unknown modifier {m}")),
        };
        name = rest;
    }
    let (chars, code): (String, u16) = match name {
        "Return" => ("\r".into(), 36),
        "Escape" => ("\u{1b}".into(), 53),
        "Tab" if flags.contains(NSEventModifierFlags::Shift) => ("\u{19}".into(), 48),
        "Tab" => ("\t".into(), 48),
        "space" => (" ".into(), 49),
        "Up" => ("\u{f700}".into(), 126),
        "Down" => ("\u{f701}".into(), 125),
        "Left" => ("\u{f702}".into(), 123),
        "Right" => ("\u{f703}".into(), 124),
        "Home" => ("\u{f729}".into(), 115),
        "End" => ("\u{f72b}".into(), 119),
        "w" => ("w".into(), 13),
        "f" => ("f".into(), 3),
        "p" => ("p".into(), 35),
        "n" => ("n".into(), 45),
        "`" => ("`".into(), 50),
        "q" => return Err("refusing to quit through a key".into()),
        other if other.chars().count() == 1 => (other.into(), 0xffff),
        other => return Err(format!("unknown key {other}")),
    };
    send_key(window, &chars, code, flags);
    Ok(String::new())
}

static VIA_APP: AtomicBool = AtomicBool::new(false);

fn send_key(window: &NSWindow, chars: &str, code: u16, flags: NSEventModifierFlags) {
    let s = NSString::from_str(chars);
    let mtm = MainThreadMarker::from(window);
    for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
        let Some(event) = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            kind, NSPoint::new(0.0, 0.0), flags, now(), window.windowNumber(), None, &s, &s, false, code,
        ) else {
            continue;
        };
        // Key equivalents go through the application's menus; other keys go
        // straight to this window, so the app need not take activation from
        // whatever the person at the Mac is using.
        if VIA_APP.load(Ordering::Relaxed)
            || flags.contains(NSEventModifierFlags::Command)
            || window.isKeyWindow()
        {
            NSApplication::sharedApplication(mtm).sendEvent(&event);
        } else {
            window.sendEvent(&event);
        }
    }
}

fn shot(window: &NSWindow, path: &Path) -> Result<String, String> {
    let view = window.contentView().ok_or("no content")?;
    let bounds = view.bounds();
    let rep = view
        .bitmapImageRepForCachingDisplayInRect(bounds)
        .ok_or("cannot make a bitmap")?;
    view.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
    let properties = NSDictionary::<NSBitmapImageRepPropertyKey, AnyObject>::new();
    // SAFETY: an empty property dictionary is valid for PNG.
    let data =
        unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &properties) }
            .ok_or("cannot encode")?;
    fs::write(path, data.to_vec()).map_err(|e| e.to_string())?;
    Ok(format!(
        "{}x{} points",
        bounds.size.width, bounds.size.height
    ))
}

/// Mean of a 2x2-point patch at (x, y), 0..=1, rendered in process.
fn sample(window: &NSWindow, x: f64, y: f64) -> Result<f64, String> {
    sample_rect(window, x, y, 2.0, 2.0)
}

/// Mean of a W x H-point rectangle at (x, y), 0..=1, rendered in process.
fn sample_rect(window: &NSWindow, x: f64, y: f64, w: f64, h: f64) -> Result<f64, String> {
    let view = window.contentView().ok_or("no content")?;
    let rect = objc2_foundation::NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
    let rep = view
        .bitmapImageRepForCachingDisplayInRect(rect)
        .ok_or("no bitmap")?;
    view.cacheDisplayInRect_toBitmapImageRep(rect, &rep);
    let data = rep.bitmapData();
    if data.is_null() {
        return Err("no data".into());
    }
    let bytes = (rep.bytesPerRow() * rep.pixelsHigh()) as usize;
    // SAFETY: the representation owns `bytes` bytes of pixel data.
    let slice = unsafe { std::slice::from_raw_parts(data, bytes) };
    let spp = rep.samplesPerPixel().max(1) as usize;
    let mut total = 0.0;
    let mut count = 0.0;
    for px in slice.chunks(spp) {
        for &c in px.iter().take(3) {
            total += f64::from(c);
            count += 1.0;
        }
    }
    Ok(if count > 0.0 {
        total / count / 255.0
    } else {
        0.0
    })
}

/// `axburst LABEL[#N]|[@]X Y W H COUNT`: click the centre of the Nth element
/// with that accessibility label (as `clickax`), then sample the mean of the
/// W x H rectangle at (X, Y) about every 8 ms, COUNT times. A blink or a
/// placeholder reads as a value that leaves and comes back. Reports the
/// click point, then `ms:value` pairs from the click.
fn ax_burst(line: &str) -> Result<String, String> {
    let rest = line.split_once(' ').map_or("", |(_, t)| t);
    let (spec, numbers) = rest.rsplit_once('|').ok_or("axburst LABEL|X Y W H COUNT")?;
    // `@` before X makes X and Y offsets from the click point (a clicked
    // row's own badge, wherever the row is).
    let relative = numbers.trim_start().starts_with('@');
    let w: Vec<f64> = numbers
        .trim_start()
        .trim_start_matches('@')
        .split_whitespace()
        .map(|v| v.parse::<f64>().map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    if w.len() != 5 {
        return Err("axburst LABEL|X Y W H COUNT".into());
    }
    let (name, nth) = match spec.rsplit_once('#') {
        Some((n, k)) if k.parse::<usize>().is_ok() => (n.to_owned(), k.parse::<usize>().unwrap()),
        _ => (spec.to_owned(), 1),
    };
    let start = std::time::Instant::now();
    let mut posted = Err::<(f64, f64), String>("not run".into());
    let slot = &mut posted;
    DispatchQueue::main().exec_sync(move || {
        *slot = (|| {
            let mtm = MainThreadMarker::new().ok_or("not main")?;
            let window = window(mtm).ok_or("no window")?;
            let app = NSApplication::sharedApplication(mtm);
            let mut nth = nth;
            let frame = ax_find(&window, &name, &mut nth, 0).ok_or(format!("no element {name:?}"))?;
            let centre = NSPoint::new(frame.origin.x + frame.size.width / 2., frame.origin.y + frame.size.height / 2.);
            let in_window = window.convertPointFromScreen(centre);
            let height = window.contentView().map_or(0.0, |v| v.frame().size.height);
            let (x, y) = (in_window.x, height - in_window.y);
            for (kind, clicks) in [
                (NSEventType::MouseMoved, 0),
                (NSEventType::LeftMouseDown, 1),
                (NSEventType::LeftMouseUp, 1),
            ] {
                if let Some(event) = mouse(&window, kind, x, y, clicks) {
                    app.postEvent_atStart(&event, false);
                }
            }
            Ok((x, y))
        })();
    });
    let (cx, cy) = posted?;
    let (ox, oy) = if relative { (cx, cy) } else { (0., 0.) };
    let mut out = vec![format!("{cx:.0},{cy:.0}")];
    for _ in 0..(w[4] as usize) {
        let (sx, sy, sw, sh) = (w[0] + ox, w[1] + oy, w[2], w[3]);
        let mut value = Err::<f64, String>("not run".into());
        let slot = &mut value;
        DispatchQueue::main().exec_sync(move || {
            *slot = (|| {
                let mtm = MainThreadMarker::new().ok_or("not main")?;
                let window = window(mtm).ok_or("no window")?;
                let height = window.contentView().map_or(0.0, |v| v.frame().size.height);
                let flipped = window.contentView().is_some_and(|v| v.isFlipped());
                sample_rect(&window, sx, if flipped { sy } else { height - sy - sh }, sw, sh)
            })();
        });
        out.push(format!("{}:{:.4}", start.elapsed().as_millis(), value?));
        std::thread::sleep(Duration::from_millis(8));
    }
    Ok(out.join(" "))
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CgPoint {
    x: f64,
    y: f64,
}
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreateScrollWheelEvent2(
        source: *const std::ffi::c_void,
        units: u32,
        wheel_count: u32,
        wheel1: i32,
        wheel2: i32,
        wheel3: i32,
    ) -> *mut std::ffi::c_void;
    fn CGEventSetLocation(event: *mut std::ffi::c_void, location: CgPoint);
    fn CFRelease(object: *const std::ffi::c_void);
}

/// `scroll X Y DY N MS`: N pixel scroll-wheel events of DY points (negative
/// scrolls down), MS milliseconds apart, at window point (X, Y), as a steady
/// trackpad scroll. Each is posted on the main thread; this thread sleeps
/// between them, so the app draws in between.
fn scroll(line: &str) -> Result<String, String> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let number = |i: usize| -> Result<f64, String> {
        words
            .get(i)
            .and_then(|w| w.parse().ok())
            .ok_or_else(|| "scroll X Y DY N MS".to_string())
    };
    let (x, y, dy, n, ms) = (number(1)?, number(2)?, number(3)?, number(4)?, number(5)?);
    for _ in 0..(n as usize) {
        DispatchQueue::main().exec_sync(move || {
            let mtm = MainThreadMarker::new().expect("main thread");
            let Some(window) = window(mtm) else { return };
            let local = to_window(&window, x, y);
            let screen = window.convertPointToScreen(local);
            let height = objc2_app_kit::NSScreen::screens(mtm)
                .firstObject()
                .map_or(0.0, |s| s.frame().size.height);
            // SAFETY: CoreGraphics creates the event; it is released below
            // after AppKit copied it into an NSEvent.
            unsafe {
                let event = CGEventCreateScrollWheelEvent2(std::ptr::null(), 0, 1, dy as i32, 0, 0);
                if event.is_null() {
                    return;
                }
                CGEventSetLocation(event, CgPoint { x: screen.x, y: height - screen.y });
                let ns: Option<Retained<NSEvent>> =
                    msg_send![objc2::class!(NSEvent), eventWithCGEvent: event];
                CFRelease(event);
                if let Some(ns) = ns {
                    window.sendEvent(&ns);
                }
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(ms as u64));
    }
    Ok(format!("{n} events"))
}

/// `clickburst CX CY SX SY N`: click at (CX, CY), then sample (SX, SY) N
/// times about every 8 ms from this thread, so the main thread keeps
/// animating between samples. Reports `ms:value` pairs from the click.
fn burst(line: &str) -> Result<String, String> {
    let w: Vec<f64> = line
        .split_whitespace()
        .skip(1)
        .map(|v| v.parse::<f64>().map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    if w.len() != 5 {
        return Err("clickburst CX CY SX SY N".into());
    }
    let start = std::time::Instant::now();
    let (cx, cy) = (w[0], w[1]);
    let mut posted = Err::<(), String>("not run".into());
    let slot = &mut posted;
    DispatchQueue::main().exec_sync(move || {
        *slot = (|| {
            let mtm = MainThreadMarker::new().ok_or("not main")?;
            let window = window(mtm).ok_or("no window")?;
            let app = NSApplication::sharedApplication(mtm);
            for (kind, clicks) in [
                (NSEventType::MouseMoved, 0),
                (NSEventType::LeftMouseDown, 1),
                (NSEventType::LeftMouseUp, 1),
            ] {
                if let Some(event) = mouse(&window, kind, cx, cy, clicks) {
                    app.postEvent_atStart(&event, false);
                }
            }
            Ok(())
        })();
    });
    posted?;
    let mut samples = Vec::new();
    for _ in 0..(w[4] as usize) {
        let (sx, sy) = (w[2], w[3]);
        let mut value = Err::<f64, String>("not run".into());
        let slot = &mut value;
        DispatchQueue::main().exec_sync(move || {
            *slot = (|| {
                let mtm = MainThreadMarker::new().ok_or("not main")?;
                let window = window(mtm).ok_or("no window")?;
                let height = window.contentView().map_or(0.0, |v| v.frame().size.height);
                // Content views here are flipped (points from the top left).
                let flipped = window.contentView().is_some_and(|v| v.isFlipped());
                sample(&window, sx, if flipped { sy } else { height - sy })
            })();
        });
        samples.push(format!("{}:{:.3}", start.elapsed().as_millis(), value?));
        std::thread::sleep(Duration::from_millis(8));
    }
    Ok(samples.join(" "))
}


/// `keyburst CHAR X Y W H N`: types CHAR into the focused view, then samples
/// the W x H rectangle at (X, Y) about every 2 ms from this thread, up to N
/// times, until it differs from before the key. Reports the milliseconds from
/// the key event to the first changed sample (in-process rendering, not
/// compositor presentation), or `unchanged`.
fn keyburst(line: &str) -> Result<String, String> {
    let words: Vec<&str> = line.split_whitespace().skip(1).collect();
    if words.len() != 6 {
        return Err("keyburst CHAR X Y W H N".into());
    }
    let ch = words[0].to_owned();
    let n: Vec<f64> = words[1..]
        .iter()
        .map(|v| v.parse::<f64>().map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    let (x, y, w, h, tries) = (n[0], n[1], n[2], n[3], n[4] as usize);
    let measure = move || -> Result<f64, String> {
        let mtm = MainThreadMarker::new().ok_or("not main")?;
        let window = window(mtm).ok_or("no window")?;
        let height = window.contentView().map_or(0.0, |v| v.frame().size.height);
        let flipped = window.contentView().is_some_and(|v| v.isFlipped());
        sample_rect(&window, x, if flipped { y } else { height - y - h }, w, h)
    };
    let mut before = Err::<f64, String>("not run".into());
    let slot = &mut before;
    let mut start = std::time::Instant::now();
    let start_slot = &mut start;
    DispatchQueue::main().exec_sync(move || {
        *slot = (|| {
            let baseline = measure()?;
            let mtm = MainThreadMarker::new().ok_or("not main")?;
            let window = window(mtm).ok_or("no window")?;
            *start_slot = std::time::Instant::now();
            send_key(&window, &ch, 0xffff, NSEventModifierFlags::empty());
            Ok(baseline)
        })();
    });
    let baseline = before?;
    for _ in 0..tries {
        std::thread::sleep(Duration::from_millis(2));
        let mut value = Err::<f64, String>("not run".into());
        let slot = &mut value;
        DispatchQueue::main().exec_sync(move || *slot = measure());
        if (value? - baseline).abs() > 0.0005 {
            return Ok(format!("{:.1}", start.elapsed().as_secs_f64() * 1000.0));
        }
    }
    Ok("unchanged".into())
}

/// Remote and proxy accessibility elements implement only part of the
/// informal protocol; ask before sending.
fn answers(e: &AnyObject, selector: objc2::runtime::Sel) -> bool {
    // SAFETY: every NSObject answers respondsToSelector:.
    unsafe { msg_send![e, respondsToSelector: selector] }
}

fn describe(object: Option<Retained<AnyObject>>) -> String {
    match object {
        // SAFETY: every object answers `description` with an NSString.
        Some(o) => {
            let d: Retained<NSString> = unsafe { msg_send![&*o, description] };
            d.to_string().replace('\n', " ")
        }
        None => String::new(),
    }
}

/// One accessibility element as VoiceOver reads it: role, label or title,
/// value, selection and frame.
fn ax_line(e: &AnyObject) -> String {
    if !answers(e, objc2::sel!(accessibilityRole)) || !answers(e, objc2::sel!(isAccessibilitySelected)) {
        return "(remote element)".into();
    }
    // SAFETY: NSAccessibility informal protocol getters on AppKit objects.
    let (role, label, title, value, selected, frame): (
        Option<Retained<AnyObject>>,
        Option<Retained<AnyObject>>,
        Option<Retained<AnyObject>>,
        Option<Retained<AnyObject>>,
        bool,
        objc2_foundation::NSRect,
    ) = unsafe {
        (
            msg_send![e, accessibilityRole],
            msg_send![e, accessibilityLabel],
            msg_send![e, accessibilityTitle],
            msg_send![e, accessibilityValue],
            msg_send![e, isAccessibilitySelected],
            msg_send![e, accessibilityFrame],
        )
    };
    let mut line = describe(role);
    line.push_str(&format!(" <{}>", e.class().name().to_string_lossy()));
    for (name, v) in [("label", describe(label)), ("title", describe(title)), ("value", describe(value))] {
        if !v.is_empty() {
            line.push_str(&format!(" {name}={v:?}"));
        }
    }
    if selected {
        line.push_str(" selected");
    }
    line.push_str(&format!(
        " @{:.0},{:.0} {:.0}x{:.0}",
        frame.origin.x, frame.origin.y, frame.size.width, frame.size.height
    ));
    line
}

fn ax_walk(e: &AnyObject, depth: usize, out: &mut String, budget: &mut usize) {
    if !answers(e, objc2::sel!(isAccessibilityHidden))
        || !answers(e, objc2::sel!(isAccessibilityElement))
        || !answers(e, objc2::sel!(accessibilityChildren))
    {
        return;
    }
    if *budget == 0 || depth > 40 {
        return;
    }
    *budget -= 1;
    // SAFETY: as above.
    let element: bool = unsafe { msg_send![e, isAccessibilityElement] };
    let hidden: bool = unsafe { msg_send![e, isAccessibilityHidden] };
    if hidden {
        return;
    }
    let next = if element {
        out.push_str(&"  ".repeat(depth));
        out.push_str(&ax_line(e));
        out.push('\n');
        depth + 1
    } else {
        depth
    };
    let children: Option<Retained<objc2_foundation::NSArray<AnyObject>>> =
        unsafe { msg_send![e, accessibilityChildren] };
    if let Some(children) = children {
        for child in children.iter() {
            ax_walk(&child, next, out, budget);
        }
    }
}

/// The first accessibility element whose label, title or value is `name`
/// (`name#N` picks the Nth match, from 1), depth first in tree order.
fn ax_find(e: &AnyObject, name: &str, nth: &mut usize, depth: usize) -> Option<objc2_foundation::NSRect> {
    if !answers(e, objc2::sel!(isAccessibilityHidden))
        || !answers(e, objc2::sel!(isAccessibilityElement))
        || !answers(e, objc2::sel!(accessibilityChildren))
    {
        return None;
    }
    if depth > 40 {
        return None;
    }
    // SAFETY: NSAccessibility informal protocol getters on AppKit objects.
    let hidden: bool = unsafe { msg_send![e, isAccessibilityHidden] };
    if hidden {
        return None;
    }
    let element: bool = unsafe { msg_send![e, isAccessibilityElement] };
    if element && answers(e, objc2::sel!(accessibilityLabel)) && answers(e, objc2::sel!(accessibilityValue)) {
        let (label, title, value): (Option<Retained<AnyObject>>, Option<Retained<AnyObject>>, Option<Retained<AnyObject>>) = unsafe {
            (msg_send![e, accessibilityLabel], msg_send![e, accessibilityTitle], msg_send![e, accessibilityValue])
        };
        if [describe(label), describe(title), describe(value)].iter().any(|v| v == name) {
            if *nth <= 1 {
                return Some(unsafe { msg_send![e, accessibilityFrame] });
            }
            *nth -= 1;
        }
    }
    let children: Option<Retained<objc2_foundation::NSArray<AnyObject>>> =
        unsafe { msg_send![e, accessibilityChildren] };
    for child in children?.iter() {
        if let Some(found) = ax_find(&child, name, nth, depth + 1) {
            return Some(found);
        }
    }
    None
}

/// `NSRange`, encoded for messages to the text input client.
#[repr(C)]
#[derive(Clone, Copy)]
struct TextRange {
    location: usize,
    length: usize,
}
// SAFETY: the layout and encoding of Foundation's `_NSRange`.
unsafe impl objc2::encode::Encode for TextRange {
    const ENCODING: objc2::encode::Encoding = objc2::encode::Encoding::Struct(
        "_NSRange",
        &[usize::ENCODING, usize::ENCODING],
    );
}
const NOT_FOUND: usize = isize::MAX as usize;

fn run(dir: &Path, line: &str) -> Result<String, String> {
    let mtm = MainThreadMarker::new().ok_or("not main")?;
    // A searchable NSH Select is drawn in a separate, application-owned panel.
    let app = NSApplication::sharedApplication(mtm);
    let (line, window) = if let Some(command) = line.strip_prefix("popup ") {
        if !matches!(command.split_whitespace().next(), Some("shot" | "ax" | "clickax" | "click" | "display")) {
            return Err("unsupported popup command".into());
        }
        // A 24pt empty tooltip host can coexist with the actual menu.
        let panel = app.windows().iter()
            .filter(|w| w.isVisible() && w.class().name().to_string_lossy().ends_with("NshPopupPanel"))
            .max_by_key(|w| { let size = w.frame().size; (size.width * size.height) as u64 })
            .ok_or("no visible NSH popup")?;
        (command, panel)
    } else {
        (line, window(mtm).ok_or("no window")?)
    };
    let words: Vec<&str> = line.split_whitespace().collect();
    let number = |i: usize| -> Result<f64, String> {
        words
            .get(i)
            .ok_or("missing number")?
            .parse::<f64>()
            .map_err(|e| e.to_string())
    };
    match words.first().copied() {
        Some("display") => {
            let screens = objc2_app_kit::NSScreen::screens(mtm);
            let external = window.screen().is_some_and(|screen| {
                screens.iter().skip(1).any(|s| std::ptr::eq(&*s, &*screen))
            });
            Ok(format!("external={external} active={} visible={}", app.isActive(), window.isVisible()))
        }
        Some("shot") => {
            let name = words.get(1).ok_or("missing name")?;
            if name.contains('/') {
                return Err("plain names only".into());
            }
            shot(&window, &dir.join(format!("{name}.png")))
        }
        Some("clickax") => {
            let spec = line.split_once(' ').map_or("", |(_, t)| t);
            let (name, mut nth) = match spec.rsplit_once('#') {
                Some((n, k)) if k.parse::<usize>().is_ok() => (n, k.parse::<usize>().unwrap()),
                _ => (spec, 1),
            };
            let frame = ax_find(&window, name, &mut nth, 0).ok_or(format!("no element {name:?}"))?;
            // Accessibility frames are screen points from the bottom left.
            let centre = NSPoint::new(frame.origin.x + frame.size.width / 2., frame.origin.y + frame.size.height / 2.);
            let in_window = window.convertPointFromScreen(centre);
            let height = window.contentView().map_or(0.0, |v| v.frame().size.height);
            let (x, y) = (in_window.x, height - in_window.y);
            for (kind, clicks) in [
                (NSEventType::MouseMoved, 0),
                (NSEventType::LeftMouseDown, 1),
                (NSEventType::LeftMouseUp, 1),
            ] {
                if let Some(event) = mouse(&window, kind, x, y, clicks) {
                    app.postEvent_atStart(&event, false);
                }
            }
            Ok(format!("{x:.0},{y:.0}"))
        }
        Some("editor-state") => {
            let responder = window.firstResponder().ok_or("no first responder")?;
            if !answers(&responder, objc2::sel!(string)) || !answers(&responder, objc2::sel!(hasMarkedText)) {
                return Err("focused responder is not a text editor".into());
            }
            // AppKit text input state only; never copy editor contents into a result.
            unsafe {
                let text: Retained<NSString> = msg_send![&*responder, string];
                let marked: bool = msg_send![&*responder, hasMarkedText];
                Ok(format!("length={} marked={marked}", text.length()))
            }
        }
        Some("ime") | Some("imecommit") => {
            // Composition through the focused text input client, as an input
            // method drives it: marked text first, then the committed text.
            let text = line.split_once(' ').map_or("", |(_, t)| t);
            let responder = window.firstResponder().ok_or("no first responder")?;
            let string = NSString::from_str(text);
            let length = text.encode_utf16().count();
            // SAFETY: NSTextInputClient messages on the field editor or text view.
            unsafe {
                if words[0] == "ime" {
                    let _: () = msg_send![&*responder, setMarkedText: &*string,
                        selectedRange: TextRange { location: length, length: 0 },
                        replacementRange: TextRange { location: NOT_FOUND, length: 0 }];
                } else {
                    let _: () = msg_send![&*responder, insertText: &*string,
                        replacementRange: TextRange { location: NOT_FOUND, length: 0 }];
                }
                let marked: bool = msg_send![&*responder, hasMarkedText];
                Ok(format!("responder={} marked={marked}", responder.class().name().to_string_lossy()))
            }
        }
        Some("click") => {
            let (x, y) = (number(1)?, number(2)?);
            for (kind, clicks) in [
                (NSEventType::MouseMoved, 0),
                (NSEventType::LeftMouseDown, 1),
                (NSEventType::LeftMouseUp, 1),
            ] {
                if let Some(event) = mouse(&window, kind, x, y, clicks) {
                    app.postEvent_atStart(&event, false);
                }
            }
            Ok(String::new())
        }
        Some("dclick") => {
            let (x, y) = (number(1)?, number(2)?);
            for (kind, clicks) in [
                (NSEventType::MouseMoved, 0),
                (NSEventType::LeftMouseDown, 1),
                (NSEventType::LeftMouseUp, 1),
                (NSEventType::LeftMouseDown, 2),
                (NSEventType::LeftMouseUp, 2),
            ] {
                if let Some(event) = mouse(&window, kind, x, y, clicks) {
                    app.postEvent_atStart(&event, false);
                }
            }
            Ok(String::new())
        }
        Some("hover") => hover(&window, number(1)?, number(2)?),
        Some("key") => key(&window, words.get(1).ok_or("missing key")?),
        Some("appkey") => {
            // Through NSApplication, as the system delivers keys, so the
            // app's own key monitors see it even without a key window.
            VIA_APP.store(true, Ordering::Relaxed);
            let result = key(&window, words.get(1).ok_or("missing key")?);
            VIA_APP.store(false, Ordering::Relaxed);
            result
        }
        Some("type") => {
            let text = line.split_once(' ').map_or("", |(_, t)| t);
            for c in text.chars() {
                send_key(
                    &window,
                    &c.to_string(),
                    0xffff,
                    NSEventModifierFlags::empty(),
                );
            }
            Ok(String::new())
        }
        Some("resize") => {
            window.setContentSize(NSSize::new(number(1)?, number(2)?));
            Ok(String::new())
        }
        Some("appearance") => {
            // SAFETY: immutable AppKit constants.
            let appearance = match words.get(1).copied() {
                Some("dark") => NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }),
                Some("light") => NSAppearance::appearanceNamed(unsafe { NSAppearanceNameAqua }),
                _ => None,
            };
            app.setAppearance(appearance.as_deref());
            window.setAppearance(appearance.as_deref());
            Ok(String::new())
        }
        Some("activate") => {
            #[allow(deprecated)]
            app.activateIgnoringOtherApps(true);
            window.makeKeyAndOrderFront(None);
            Ok(format!(
                "active={} key={}",
                app.isActive(),
                window.isKeyWindow()
            ))
        }
        Some("makekey") => {
            // Key status for this window only; no app activation.
            window.makeKeyWindow();
            Ok(format!(
                "key={} active={}",
                window.isKeyWindow(),
                app.isActive()
            ))
        }
        Some("fullscreen") => {
            // The green button's full-screen toggle; the system animates it.
            window.toggleFullScreen(None);
            Ok(String::new())
        }
        Some("close") => {
            window.performClose(None);
            Ok(format!("visible={}", window.isVisible()))
        }
        Some("reopen") => {
            let delegate = app.delegate().ok_or("no delegate")?;
            // SAFETY: the Dock's reopen message with this application.
            let _: bool = unsafe {
                msg_send![&*delegate, applicationShouldHandleReopen: &*app, hasVisibleWindows: false]
            };
            Ok(format!("visible={}", window.isVisible()))
        }
        Some("ax") => {
            let name = words.get(1).ok_or("missing name")?;
            if name.contains('/') {
                return Err("plain names only".into());
            }
            let mut out = String::new();
            let mut budget = 20_000usize;
            ax_walk(&window, 0, &mut out, &mut budget);
            fs::write(dir.join(format!("{name}.ax.txt")), &out).map_err(|e| e.to_string())?;
            Ok(format!("{} lines", out.lines().count()))
        }
        Some("focus") => {
            // SAFETY: NSApplication answers the focused accessibility element.
            let focused: Option<Retained<AnyObject>> =
                unsafe { msg_send![&*app, accessibilityFocusedUIElement] };
            Ok(focused.map(|f| ax_line(&f)).unwrap_or_else(|| "none".into()))
        }
        Some("views") => {
            // Every view in every window's tree, and how many are NSH's: a
            // count that grows while the screen stays the same is retained UI.
            fn count(view: &NSView, all: &mut usize, nsh: &mut usize) {
                *all += 1;
                if view.class().name().to_string_lossy().contains("NshView") {
                    *nsh += 1;
                }
                for child in view.subviews().iter() {
                    count(&child, all, nsh);
                }
            }
            let (mut all, mut nsh) = (0, 0);
            for w in app.windows().iter() {
                if let Some(content) = w.contentView() {
                    count(&content, &mut all, &mut nsh);
                }
            }
            Ok(format!("views={all} nsh={nsh}"))
        }
        Some("roots") => {
            // `roots FILE`: FILE lists view addresses (from `heap -addresses`).
            // Each one out of every window is followed up its superviews to
            // the top: the detached roots that keep retained UI alive.
            let name = words.get(1).ok_or("missing file")?;
            let text = fs::read_to_string(dir.join(name)).map_err(|e| e.to_string())?;
            let mut roots: Vec<(usize, usize)> = Vec::new();
            let (mut attached, mut total) = (0, 0);
            for word in text.split_whitespace() {
                let Ok(address) = usize::from_str_radix(word.trim_start_matches("0x"), 16) else {
                    continue;
                };
                total += 1;
                // SAFETY: a diagnostic on a live `heap` listing, read on the
                // main thread before any frame can free what it lists.
                let view: &NSView = unsafe { &*(address as *const NSView) };
                if view.window().is_some() {
                    attached += 1;
                    continue;
                }
                let mut top: Retained<NSView> = unsafe { Retained::retain(address as *mut NSView) }
                    .ok_or("null")?;
                while let Some(up) = unsafe { top.superview() } {
                    top = up;
                }
                let key = Retained::as_ptr(&top) as usize;
                match roots.iter_mut().find(|(r, _)| *r == key) {
                    Some((_, n)) => *n += 1,
                    None => roots.push((key, 1)),
                }
            }
            fn label(view: &NSView, depth: usize) -> Option<String> {
                let l: Option<Retained<AnyObject>> = unsafe { msg_send![view, accessibilityLabel] };
                if let Some(l) = l {
                    let s = unsafe { &*(Retained::as_ptr(&l) as *const NSString) }.to_string();
                    if !s.is_empty() {
                        return Some(s);
                    }
                }
                if depth > 6 {
                    return None;
                }
                view.subviews().iter().find_map(|c| label(&c, depth + 1))
            }
            let mut out = format!("total={total} attached={attached}");
            for (root, n) in roots {
                let view: &NSView = unsafe { &*(root as *const NSView) };
                let rc: usize = unsafe { msg_send![view, retainCount] };
                out += &format!(
                    " | {root:#x} {} views={n} subviews={} retain={rc} label={:?}",
                    view.class().name().to_string_lossy(),
                    view.subviews().len(),
                    label(view, 0)
                );
            }
            Ok(out)
        }
        Some("windows") => Ok(app
            .windows()
            .iter()
            .map(|w| {
                let size = w.frame().size;
                format!(
                    "[{} title={:?} visible={} main={} content={} {}x{}]",
                    w.class().name().to_string_lossy(),
                    w.title().to_string(),
                    w.isVisible(),
                    w.canBecomeMainWindow(),
                    w.contentView().is_some(),
                    size.width,
                    size.height
                )
            })
            .collect::<Vec<_>>()
            .join(" ")),
        Some("info") => {
            let responder = window
                .firstResponder()
                .map(|r| r.class().name().to_string_lossy().into_owned())
                .unwrap_or_default();
            let frame = window
                .contentView()
                .map(|v| v.frame().size)
                .unwrap_or(NSSize::new(0., 0.));
            Ok(format!(
                "full={} visible={} key={} active={} size={}x{} responder={responder} windows={}",
                window.styleMask().contains(NSWindowStyleMask::FullScreen),
                window.isVisible(),
                window.isKeyWindow(),
                app.isActive(),
                frame.width,
                frame.height,
                app.windows().len()
            ))
        }
        _ => Err(format!("unknown command {line}")),
    }
}
