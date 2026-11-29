//! macOS VoiceOver's custom rotor for the NSH Editor's display-only annotations.
//! The Editor owns layout, interaction, scrolling and all selectable text.
use nsh_platform_macos::{
    ComponentContext, Components, NativeComponent,
    objc2::{
        DefinedClass, MainThreadMarker, MainThreadOnly, class, define_class, msg_send,
        rc::{Allocated, Retained},
        runtime::AnyObject,
    },
    objc2_app_kit::{
        NSAccessibility, NSAccessibilityElement, NSAccessibilityStaticTextRole, NSView,
    },
    objc2_foundation::{NSArray, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString},
};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
pub(crate) const NAME: &str = "kithscope.pod-changes-rotor";

struct Row {
    label: String,
    element: Retained<NSAccessibilityElement>,
    y: f64,
    slot: usize,
}
struct State {
    cx: ComponentContext,
    identity: Cell<(u64, u64)>,
    rows: RefCell<Vec<Row>>,
    rotor: RefCell<Option<Retained<AnyObject>>>,
}
define_class!(
    #[unsafe(super=NSView)]
    #[thread_kind=MainThreadOnly]
    #[ivars=State]
    #[name="KithscopeLogAnnotationRotor"]
    struct Bridge;
    unsafe impl NSObjectProtocol for Bridge {}
    impl Bridge {
        #[unsafe(method(isFlipped))]
        fn flipped(&self)->bool {true}
        #[unsafe(method_id(hitTest:))]
        fn hit(&self,_point:NSPoint)->Option<Retained<NSView>> {None}
        #[unsafe(method_id(rotor:resultForSearchParameters:))]
        fn result(&self,_rotor:&AnyObject,search:&AnyObject)->Option<Retained<AnyObject>> {
            self.search_result(search)
        }
        #[unsafe(method(viewWillMoveToSuperview:))]
        fn moving(&self,next:Option<&NSView>) {
            self.attach(false);
            unsafe {let _:()=msg_send![super(self),viewWillMoveToSuperview:next];}
        }
        #[unsafe(method(viewDidMoveToWindow))]
        fn moved(&self) {
            unsafe {let _:()=msg_send![super(self),viewDidMoveToWindow];}
            if self.window().is_some(){self.attach(true);}
        }
    }
);
impl Bridge {
    fn search_result(&self, search: &AnyObject) -> Option<Retained<AnyObject>> {
        // AppKit supplies NSAccessibilityCustomRotorSearchParameters on the main thread.
        let (direction, filter, current) = unsafe {
            let item: Option<Retained<AnyObject>> = msg_send![search, currentItem];
            let target: Option<Retained<AnyObject>> =
                item.and_then(|i| msg_send![&*i, targetElement]);
            let filter: Option<Retained<NSString>> = msg_send![search, filterString];
            let direction: isize = msg_send![search, searchDirection];
            (
                direction,
                filter
                    .map(|s| s.to_string().to_lowercase())
                    .unwrap_or_default(),
                target,
            )
        };
        let rows = self.ivars().rows.borrow();
        let at = current.and_then(|t| {
            rows.iter().position(|r| {
                Retained::as_ptr(&r.element).cast::<AnyObject>() == Retained::as_ptr(&t)
            })
        });
        let matches = |i: &usize| rows[*i].label.to_lowercase().contains(&filter);
        let index = if direction == 1 {
            (at.map_or(0, |i| i + 1)..rows.len()).find(matches)
        } else {
            (0..at.unwrap_or(rows.len())).rev().find(matches)
        }?;
        let row = &rows[index];
        let (generation, reset) = self.ivars().identity.get();
        self.ivars().cx.emit(
            "reveal",
            json!({"generation":generation,"reset":reset,"slot":row.slot}),
        );
        unsafe {
            let alloc: Allocated<AnyObject> =
                msg_send![class!(NSAccessibilityCustomRotorItemResult), alloc];
            let result: Retained<AnyObject> = msg_send![alloc,initWithTargetElement:&*row.element];
            let _: () = msg_send![&*result,setCustomLabel:&*NSString::from_str(&row.label)];
            Some(result)
        }
    }
    fn attach(&self, install: bool) {
        let Some(rotor) = self.ivars().rotor.borrow().clone() else {
            return;
        };
        // NSH mounts native views on the main thread; retain each ancestor during traversal.
        let mut parent = unsafe { self.superview() };
        while let Some(view) = parent {
            if view
                .accessibilityLabel()
                .as_ref()
                .is_some_and(|s| s.to_string() == "Retained log reader")
            {
                // Preserve other custom rotors. The rotor holds its delegate weakly.
                unsafe {
                    let existing: Option<Retained<NSArray<AnyObject>>> =
                        msg_send![&*view, accessibilityCustomRotors];
                    let mut all = existing.map(|v| v.to_vec()).unwrap_or_default();
                    let present = all
                        .iter()
                        .any(|v| Retained::as_ptr(v) == Retained::as_ptr(&rotor));
                    if install == present {
                        return;
                    }
                    all.retain(|v| Retained::as_ptr(v) != Retained::as_ptr(&rotor));
                    if install {
                        all.push(rotor);
                    }
                    let array = NSArray::from_retained_slice(&all);
                    let _: () = msg_send![&*view,setAccessibilityCustomRotors:&*array];
                }
                return;
            }
            parent = unsafe { view.superview() };
        }
    }
}
struct Rotor(Retained<Bridge>);
impl NativeComponent for Rotor {
    fn view(&self) -> Retained<NSView> {
        Retained::into_super(self.0.clone())
    }
    fn set_prop(&mut self, name: &str, value: Option<&Value>) {
        if name != "annotations" {
            return;
        }
        let Some(p) = value else { return };
        let state = self.0.ivars();
        let id = (
            p["generation"].as_u64().unwrap_or(0),
            p["reset"].as_u64().unwrap_or(0),
        );
        let mut old = state.rows.take();
        if state.identity.replace(id) != id {
            old.clear();
        }
        let mut rows = vec![];
        for v in p["rows"].as_array().into_iter().flatten().take(16) {
            let (Some(slot), Some(label), Some(y)) = (v[0].as_u64(), v[1].as_str(), v[2].as_f64())
            else {
                continue;
            };
            let mut row = if let Some(i) = old.iter().position(|r| r.label == label) {
                old.remove(i)
            } else {
                let element = NSAccessibilityElement::new();
                element.setAccessibilityElement(true);
                element.setAccessibilityRole(Some(unsafe { NSAccessibilityStaticTextRole }));
                unsafe {
                    element.setAccessibilityParent(Some(&self.0));
                    element.setAccessibilityValue(Some(&NSString::from_str(label)));
                }
                Row {
                    element,
                    label: label.into(),
                    y,
                    slot: slot as usize,
                }
            };
            row.y = y;
            row.slot = slot as usize;
            row.element.setAccessibilityFrameInParentSpace(NSRect::new(
                NSPoint::new(0., y),
                NSSize::new(
                    self.0.bounds().size.width,
                    p["height"].as_f64().unwrap_or(16.),
                ),
            ));
            rows.push(row);
        }
        state.rows.replace(rows);
        self.0.attach(true);
    }
}
impl Drop for Rotor {
    fn drop(&mut self) {
        self.0.attach(false);
    }
}
pub(crate) fn register(registry: &Components) {
    registry.register(NAME, Rc::new(|cx| {
        let mtm = MainThreadMarker::new().expect("NSH native component on main thread");
        let allocated = Bridge::alloc(mtm).set_ivars(State {
            cx,
            identity: Cell::default(),
            rows: RefCell::default(),
            rotor: RefCell::default(),
        });
        let view: Retained<Bridge> = unsafe {
            msg_send![super(allocated), initWithFrame: NSRect::ZERO]
        };
        view.setAccessibilityElement(false);
        let rotor: Retained<AnyObject> = unsafe {
            let allocated: Allocated<AnyObject> = msg_send![class!(NSAccessibilityCustomRotor), alloc];
            msg_send![allocated, initWithLabel: &*NSString::from_str("Pod changes"), itemSearchDelegate: &*view]
        };
        view.ivars().rotor.replace(Some(rotor));
        Box::new(Rotor(view))
    }));
}
