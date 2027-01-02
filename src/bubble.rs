//! The pill at the bottom of the screen that shows what is being heard. It never takes the keyboard from the app being
//! typed in, and clicks go through it, except on its stop button.
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::{MainThreadMarker, MainThreadOnly, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSBox, NSBoxType, NSColor, NSEvent, NSEventMask, NSFont, NSFontAttributeName, NSFontWeightRegular, NSForegroundColorAttributeName, NSImage,
    NSImageSymbolConfiguration, NSImageView, NSLineBreakMode, NSMutableParagraphStyle, NSPanel, NSParagraphStyleAttributeName, NSScreen, NSStatusWindowLevel, NSTextField, NSTitlePosition, NSView, NSWindowAnimationBehavior,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSMutableAttributedString, NSPoint, NSRange, NSRect, NSSize, NSString, ns_string};

const HEIGHT: f64 = 40.0;
/// Above the Dock, or the edge of the screen.
const BOTTOM: f64 = 24.0;
const GAP: f64 = 10.0;
/// The wave: bars of 3 points, 2 apart.
const WAVE: NSSize = NSSize::new(18.0, 18.0);
const STOP: f64 = 24.0;
/// The widest the words get, and a problem. Older words make room.
const WORDS: f64 = 260.0;
const PROBLEM: f64 = 460.0;

pub struct Bubble {
    panel: Retained<NSPanel>,
    pill: Retained<NSBox>,
    bars: [Retained<NSBox>; 4],
    levels: [f64; 4], // 0 to 1, the newest last
    warning: Retained<NSImageView>,
    text: Retained<NSTextField>,
    language: Retained<NSTextField>,
    language_frame: Retained<NSBox>,
    stop: Retained<NSPanel>, // its own window: the only part that takes clicks
    hands_free: bool,
}

impl Bubble {
    pub fn new(mtm: MainThreadMarker, stopped: impl Fn() + 'static) -> Bubble {
        let (panel, view) = panel(mtm, NSSize::new(HEIGHT, HEIGHT));
        panel.setIgnoresMouseEvents(true);
        panel.setHasShadow(true);
        let pill = shape(mtm, HEIGHT / 2.0);
        pill.setBorderWidth(0.5);
        pill.setBorderColor(&NSColor::tertiaryLabelColor());
        view.addSubview(&pill);
        let bars = [(); 4].map(|_| {
            let bar = shape(mtm, 1.5);
            bar.setFillColor(&NSColor::systemRedColor());
            view.addSubview(&bar);
            bar
        });
        let warning = symbol(mtm, ns_string!("exclamationmark.triangle"), 15.0, &NSColor::systemOrangeColor());
        warning.setFrame(rect(14.0, 0.0, 18.0, HEIGHT));
        view.addSubview(&warning);
        let text = NSTextField::labelWithString(ns_string!(""), mtm);
        text.setMaximumNumberOfLines(1);
        view.addSubview(&text);
        let language_frame = shape(mtm, 7.0);
        language_frame.setBorderWidth(0.5);
        language_frame.setBorderColor(&NSColor::tertiaryLabelColor());
        language_frame.setFillColor(&NSColor::clearColor());
        view.addSubview(&language_frame);
        let language = NSTextField::labelWithString(ns_string!(""), mtm);
        language.setFont(Some(&NSFont::systemFontOfSize(12.0)));
        language.setTextColor(Some(&NSColor::secondaryLabelColor()));
        view.addSubview(&language);

        let (stop, view) = self::panel(mtm, NSSize::new(STOP, STOP));
        stop.setIgnoresMouseEvents(false); // said explicitly, it takes clicks on its see-through parts too
        let circle = shape(mtm, STOP / 2.0);
        circle.setFrame(rect(0.0, 0.0, STOP, STOP));
        circle.setFillColor(&NSColor::systemRedColor().colorWithAlphaComponent(0.14));
        view.addSubview(&circle);
        let square = symbol(mtm, ns_string!("stop"), 12.0, &NSColor::systemRedColor());
        square.setFrame(rect(0.0, 0.0, STOP, STOP));
        view.addSubview(&square);
        // caught on its way to the window, which saves a button with a class of its own
        let window = stop.clone();
        let click = RcBlock::new(move |event: NonNull<NSEvent>| {
            if unsafe { event.as_ref() }.windowNumber() == window.windowNumber() {
                stopped();
            }
            event.as_ptr()
        });
        // for as long as the app runs, like the bubble
        std::mem::forget(unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::LeftMouseDown, &click) });

        Bubble { panel, pill, bars, levels: [0.0; 4], warning, text, language, language_frame, stop, hands_free: false }
    }

    /// Comes up, with nothing heard yet. `language` is named if there is one.
    pub fn listen(&mut self, language: Option<&str>, hands_free: bool) {
        self.hands_free = hands_free;
        self.levels = [0.0; 4];
        self.language.setStringValue(&NSString::from_str(language.unwrap_or_default()));
        self.show(false, "", "Listening…", WORDS);
    }

    /// `typed`: the newest words typed; `guess`: the ones that may still change.
    pub fn hear(&mut self, typed: &str, guess: &str) {
        if self.is_up() && !(typed.is_empty() && guess.is_empty()) {
            self.show(false, typed, guess, WORDS);
        }
    }

    /// How loud it is now (root mean square).
    pub fn level(&mut self, loud: f32) {
        // -50 dB is a quiet room, -10 dB a loud voice
        let level = ((20.0 * f64::from(loud.max(1e-6)).log10() + 50.0) / 40.0).clamp(0.0, 1.0);
        self.levels = [self.levels[1], self.levels[2], self.levels[3], level];
        self.draw_wave();
    }

    /// Nobody is listening any more; the last words are still on their way.
    pub fn quiet(&mut self) {
        self.levels = [0.0; 4];
        self.draw_wave();
        if self.hands_free {
            self.hands_free = false;
            self.stop.orderOut(None);
            self.lay_out(WORDS);
        }
    }

    pub fn warn(&mut self, problem: &str) {
        self.hands_free = false;
        self.language.setStringValue(ns_string!(""));
        self.show(true, problem, "", PROBLEM);
    }

    pub fn is_up(&self) -> bool {
        self.panel.isVisible()
    }

    pub fn hide(&mut self) {
        self.stop.orderOut(None);
        self.panel.orderOut(None);
    }

    fn show(&mut self, problem: bool, typed: &str, guess: &str, widest: f64) {
        self.warning.setHidden(!problem);
        self.bars.iter().for_each(|b| b.setHidden(problem));
        self.draw_wave();
        // the oldest words make room; without spaces to go by, it is the beginning that is cut off. A problem loses its end
        let cut = if problem { NSLineBreakMode::ByTruncatingTail } else { NSLineBreakMode::ByTruncatingHead };
        let (mut sure, mut unsure, mut dots) = (typed, guess, "");
        loop {
            self.text.setAttributedStringValue(&two_tone(&format!("{dots}{sure}"), unsure, cut));
            self.text.sizeToFit();
            if problem || self.text.frame().size.width <= widest {
                break;
            }
            if let Some((_, rest)) = sure.split_once(' ') {
                sure = rest;
            } else if let Some((_, rest)) = unsure.trim_start().split_once(' ') {
                (sure, unsure) = ("", if sure.is_empty() { rest } else { unsure.trim_start() });
            } else {
                break;
            }
            dots = "… ";
        }
        self.lay_out(widest);
        self.panel.orderFrontRegardless(); // without making this the active app
        if self.hands_free { self.stop.orderFrontRegardless() } else { self.stop.orderOut(None) }
    }

    fn lay_out(&self, widest: f64) {
        let mtm = self.panel.mtm();
        let mut x = 14.0 + WAVE.width + GAP;
        // labels have a margin of 2 points on both sides
        let size = self.text.frame().size;
        let width = size.width.min(widest).ceil();
        self.text.setFrame(rect(x - 2.0, ((HEIGHT - size.height) / 2.0).round(), width, size.height));
        x += width - 4.0;
        let named = !self.language.stringValue().is_empty();
        self.language.setHidden(!named);
        self.language_frame.setHidden(!named);
        if named {
            self.language.sizeToFit();
            let size = self.language.frame().size;
            let width = (size.width - 4.0).ceil() + 12.0;
            x += GAP;
            self.language_frame.setFrame(rect(x, 9.0, width, 22.0));
            self.language.setFrameOrigin(NSPoint::new(x + 4.0, ((HEIGHT - size.height) / 2.0).round()));
            x += width;
        }
        let stop = x + GAP;
        let size = NSSize::new(if self.hands_free { stop + STOP + 8.0 } else { x + 16.0 }, HEIGHT);

        // the one being typed on, also when that is in another app
        let Some(screen) = NSScreen::mainScreen(mtm) else { return };
        let area = screen.visibleFrame();
        let at = NSPoint::new((area.origin.x + (area.size.width - size.width) / 2.0).round(), area.origin.y + BOTTOM);
        let dark = NSApplication::sharedApplication(mtm).effectiveAppearance().name().to_string().contains("Dark");
        let fill = if dark { NSColor::colorWithWhite_alpha(0.19, 1.0) } else { NSColor::whiteColor() };
        self.pill.setFillColor(&fill);
        self.pill.setFrame(NSRect::new(NSPoint::ZERO, size));
        self.panel.setFrame_display(NSRect::new(at, size), true);
        self.panel.invalidateShadow();
        self.stop.setFrameOrigin(NSPoint::new(at.x + stop, at.y + (HEIGHT - STOP) / 2.0));
    }

    fn draw_wave(&self) {
        for (i, (bar, level)) in self.bars.iter().zip(self.levels).enumerate() {
            let height = WAVE.height * (0.2 + 0.8 * level);
            bar.setFrame(rect(14.0 + 5.0 * i as f64, (HEIGHT - height) / 2.0, 3.0, height));
        }
    }
}

pub fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}

/// A see-through window above all others, on every desktop and over full-screen apps.
fn panel(mtm: MainThreadMarker, size: NSSize) -> (Retained<NSPanel>, Retained<NSView>) {
    let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(NSPanel::alloc(mtm), NSRect::new(NSPoint::ZERO, size), style, NSBackingStoreType::Buffered, false);
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setLevel(NSStatusWindowLevel);
    panel.setCollectionBehavior(NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary | NSWindowCollectionBehavior::Stationary | NSWindowCollectionBehavior::IgnoresCycle);
    panel.setHidesOnDeactivate(false); // this app is never the active one
    panel.setAnimationBehavior(NSWindowAnimationBehavior::UtilityWindow); // fades in and out
    panel.setOpaque(false);
    panel.setHasShadow(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    let view = panel.contentView().expect("a window has a view");
    (panel, view)
}

pub fn shape(mtm: MainThreadMarker, radius: f64) -> Retained<NSBox> {
    let shape = NSBox::initWithFrame(NSBox::alloc(mtm), NSRect::ZERO);
    shape.setBoxType(NSBoxType::Custom);
    shape.setTitlePosition(NSTitlePosition::NoTitle);
    shape.setBorderWidth(0.0);
    shape.setCornerRadius(radius);
    shape
}

pub fn symbol(mtm: MainThreadMarker, name: &NSString, size: f64, color: &NSColor) -> Retained<NSImageView> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(name, None).unwrap_or_default();
    let view = NSImageView::imageViewWithImage(&image, mtm);
    view.setContentTintColor(Some(color));
    view.setSymbolConfiguration(Some(&NSImageSymbolConfiguration::configurationWithPointSize_weight(size, unsafe { NSFontWeightRegular })));
    view
}

fn two_tone(sure: &str, guess: &str, cut: NSLineBreakMode) -> Retained<NSMutableAttributedString> {
    let text = NSMutableAttributedString::from_nsstring(&NSString::from_str(&format!("{sure}{guess}")));
    let (a, b) = (sure.encode_utf16().count(), guess.encode_utf16().count());
    let set = |name, value: &AnyObject, from, length| unsafe { text.addAttribute_value_range(name, value, NSRange::new(from, length)) };
    let lines = NSMutableParagraphStyle::new();
    lines.setLineBreakMode(cut);
    unsafe {
        set(NSParagraphStyleAttributeName, &lines, 0, a + b);
        set(NSFontAttributeName, &NSFont::systemFontOfSize(14.0), 0, a + b);
        set(NSForegroundColorAttributeName, &NSColor::labelColor(), 0, a);
        set(NSForegroundColorAttributeName, &NSColor::secondaryLabelColor(), a, b);
    }
    text
}
