//! The window for the two permissions Dictate needs. It opens when one is missing, and ticks each off once it is given.
use block2::RcBlock;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, class, define_class, msg_send, rc::Retained, runtime::Bool, sel};
use objc2_app_kit::{NSApplication, NSBackingStoreType, NSBezelStyle, NSButton, NSColor, NSFont, NSImageView, NSTextAlignment, NSTextField, NSView, NSWindow, NSWindowStyleMask};
use objc2_foundation::{NSObject, NSSize, NSString, ns_string};

use crate::bubble::{rect, shape, symbol};

const SIZE: NSSize = NSSize::new(460.0, 372.0);
const EDGE: f64 = 20.0;
const ROW: NSSize = NSSize::new(SIZE.width - 2.0 * EDGE, 70.0);
/// What the buttons ask for, by their tags.
const ASKS: [&str; 3] = ["accessibility", "microphone", "done"];

#[derive(Clone, Copy, PartialEq)]
pub enum Microphone {
    NotAsked,
    Refused, // only System Settings can change that
    Allowed,
}

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVMediaTypeAudio: &'static NSString;
}

pub fn microphone() -> Microphone {
    let status: isize = unsafe { msg_send![class!(AVCaptureDevice), authorizationStatusForMediaType: AVMediaTypeAudio] };
    match status {
        0 => Microphone::NotAsked,
        3 => Microphone::Allowed,
        _ => Microphone::Refused,
    }
}

/// Shows the system's question. It comes once; after that it is up to System Settings.
pub fn ask_for_microphone() {
    let answered = RcBlock::new(|_: Bool| {}); // the window looks by itself
    unsafe { msg_send![class!(AVCaptureDevice), requestAccessForMediaType: AVMediaTypeAudio, completionHandler: &*answered] }
}

define_class!(
    // SAFETY: NSObject asks nothing of its subclasses, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Box<dyn Fn(&'static str)>]
    struct Target;

    impl Target {
        #[unsafe(method(pressed:))]
        fn pressed(&self, button: &NSButton) {
            self.ivars()(ASKS[button.tag() as usize]);
        }
    }
);

pub struct Setup {
    window: Retained<NSWindow>,
    title: Retained<NSTextField>,
    says: Retained<NSTextField>,
    typing: Row,
    hearing: Row,
    done: Retained<NSButton>,
    given: [bool; 2],
    _target: Retained<Target>, // the buttons don't keep it
}

struct Row {
    hint: Retained<NSTextField>,
    button: Retained<NSButton>,
    tick: Retained<NSImageView>,
}

impl Setup {
    /// `pressed` is told what a button asks for: "accessibility", "microphone" or "done".
    pub fn new(mtm: MainThreadMarker, pressed: impl Fn(&'static str) + 'static) -> Setup {
        let target = Target::alloc(mtm).set_ivars(Box::new(pressed));
        let target: Retained<Target> = unsafe { msg_send![super(target), init] };
        let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable;
        let window = unsafe { NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm), rect(0.0, 0.0, SIZE.width, SIZE.height), style, NSBackingStoreType::Buffered, false) };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(ns_string!("Dictate Setup"));
        window.center();
        let view = window.contentView().expect("a window has a view");

        let icon = NSImageView::new(mtm);
        icon.setImage(NSApplication::sharedApplication(mtm).applicationIconImage().as_deref());
        icon.setFrame(rect((SIZE.width - 72.0) / 2.0, 284.0, 72.0, 72.0));
        view.addSubview(&icon);
        let centered = |font: &NSFont, y, height| {
            let label = label(mtm, &view, font, rect(EDGE, y, ROW.width, height));
            label.setAlignment(NSTextAlignment::Center);
            label
        };
        let title = centered(&NSFont::boldSystemFontOfSize(22.0), 248.0, 28.0);
        let says = centered(&NSFont::systemFontOfSize(13.0), 224.0, 18.0);
        says.setTextColor(Some(&NSColor::secondaryLabelColor()));

        let typing = Row::new(mtm, &view, &target, 0, 140.0, ns_string!("accessibility"), "Accessibility");
        let hearing = Row::new(mtm, &view, &target, 1, 62.0, ns_string!("mic"), "Microphone");
        let done = button(mtm, &view, &target, 2, "Done", SIZE.width - EDGE, 16.0);
        done.setKeyEquivalent(ns_string!("\r"));
        Setup { window, title, says, typing, hearing, done, given: [false; 2], _target: target }
    }

    /// In front, without taking the keyboard from another app.
    pub fn open(&self) {
        self.window.makeKeyAndOrderFront(None);
        self.window.orderFrontRegardless();
    }

    pub fn is_open(&self) -> bool {
        self.window.isVisible()
    }

    pub fn close(&self) {
        self.window.close();
    }

    /// `typing`: allowed now; `typed`: it was allowed once. An update can undo that while the switch still looks on.
    /// Returns whether something was given or taken away.
    pub fn show(&mut self, typing: bool, typed: bool, hearing: Microphone) -> bool {
        self.typing.show(typing, "Turn On…", if typed && !typing {
            "Already on there? Remove it with the minus button, then click Turn On again."
        } else {
            "To notice Right Option and type for you. It doesn't store or log your keys."
        });
        let refused = hearing == Microphone::Refused;
        self.hearing.show(hearing == Microphone::Allowed, if refused { "Open Settings…" } else { "Allow…" }, if refused {
            "It's turned off. Turn Dictate on in the list, and let macOS reopen it if it asks."
        } else {
            "To hear you while you dictate. Your voice never leaves this Mac."
        });
        let given = [typing, hearing == Microphone::Allowed];
        let ready = given == [true; 2];
        set(&self.title, if ready { "Dictate is ready" } else { "Welcome to Dictate" });
        set(&self.says, if ready { "Hold Right Option (⌥) and talk. Press it twice for hands-free." } else { "It needs two permissions before you can start." });
        self.done.setEnabled(ready);
        // the switch is in System Settings, which may be covering this
        if self.is_open() && given.iter().zip(self.given).any(|(now, before)| *now && !before) {
            self.window.orderFrontRegardless();
        }
        std::mem::replace(&mut self.given, given) != given
    }
}

impl Row {
    fn new(mtm: MainThreadMarker, view: &NSView, target: &Target, tag: isize, y: f64, image: &NSString, name: &str) -> Row {
        let card = shape(mtm, 10.0);
        card.setFrame(rect(EDGE, y, ROW.width, ROW.height));
        card.setFillColor(&NSColor::quaternaryLabelColor());
        view.addSubview(&card);
        let image = symbol(mtm, image, 22.0, &NSColor::labelColor());
        image.setFrame(rect(EDGE + 12.0, y, 32.0, ROW.height));
        view.addSubview(&image);
        set(&label(mtm, view, &NSFont::boldSystemFontOfSize(13.0), rect(EDGE + 54.0, y + 45.0, 200.0, 17.0)), name);
        let hint = label(mtm, view, &NSFont::systemFontOfSize(11.0), rect(EDGE + 54.0, y + 11.0, 228.0, 32.0));
        hint.setTextColor(Some(&NSColor::secondaryLabelColor()));
        let right = EDGE + ROW.width - 12.0;
        let button = button(mtm, view, target, tag, "", right, y + 20.0);
        let tick = symbol(mtm, ns_string!("checkmark.circle.fill"), 22.0, &NSColor::systemGreenColor());
        tick.setFrame(rect(right - 32.0, y, 32.0, ROW.height));
        view.addSubview(&tick);
        Row { hint, button, tick }
    }

    fn show(&self, given: bool, ask: &str, hint: &str) {
        self.tick.setHidden(!given);
        self.button.setHidden(given);
        self.button.setTitle(&NSString::from_str(ask));
        set(&self.hint, hint);
    }
}

fn label(mtm: MainThreadMarker, view: &NSView, font: &NSFont, frame: objc2_foundation::NSRect) -> Retained<NSTextField> {
    let label = NSTextField::wrappingLabelWithString(ns_string!(""), mtm);
    label.setSelectable(false);
    label.setFont(Some(font));
    label.setFrame(frame);
    view.addSubview(&label);
    label
}

fn set(label: &NSTextField, text: &str) {
    label.setStringValue(&NSString::from_str(text));
}

/// `right` is where it ends.
fn button(mtm: MainThreadMarker, view: &NSView, target: &Target, tag: isize, title: &str, right: f64, y: f64) -> Retained<NSButton> {
    const WIDTH: f64 = 122.0;
    let button = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), Some(target), Some(sel!(pressed:)), mtm) };
    button.setBezelStyle(NSBezelStyle::Push);
    button.setTag(tag);
    button.setFrame(rect(right - WIDTH, y, WIDTH, 30.0));
    view.addSubview(&button);
    button
}
