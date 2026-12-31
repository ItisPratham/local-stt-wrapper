//! Menu bar dictation: hold Right Option and talk. Clicking the icon starts and stops too.
//! The text is typed wherever the cursor is, as you speak. Everything runs on this Mac.
use std::{cell::Cell, io::Write, path::PathBuf, process::{Command, Stdio}, sync::mpsc, thread, time::{Duration, Instant}};

use core_foundation::{base::TCFType, boolean::CFBoolean, dictionary::{CFDictionary, CFDictionaryRef}, runloop::CFRunLoop, string::CFString};
use core_graphics::{event::{CGEvent, CGEventFlags, CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventType, CallbackResult, EventField, KeyCode}, event_source::{CGEventSource, CGEventSourceStateID}};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use tao::{event::{Event, StartCause}, event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy}, platform::macos::{ActivationPolicy, EventLoopExtMacOS}};
use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent, menu::{Menu, MenuItem, PredefinedMenuItem}};

/// Held to talk. A modifier key, so it types nothing itself (Control is out: twice opens Apple's own Dictation).
const KEY: i64 = KeyCode::RIGHT_OPTION as i64;
const LANG: &str = "en"; // the model also has "ru" and "uk"
const MODEL: &str = "en-ru-uk.tzf";
/// A shorter press is a slip, not dictation.
const HOLD: Duration = Duration::from_millis(300);
/// The newest words are still guesses ("to next" becomes "to next Tuesday"): this many wait for more speech. Text
/// then runs about 0.7 s behind; waiting for more words took longer and was no more accurate.
const GUESSES: usize = 2;

const IDLE: &str = "🎙";
const LOCKED: &str = "🔒"; // Accessibility is off: no key, no typing
const RECORDING: &str = "🔴";
const BUSY: &str = "⏳";
const ON_CLIPBOARD: &str = "📋"; // not allowed to type yet, so the text was copied instead
const NO_MIC: &str = "⚠️";

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
}

/// Has the user allowed typing (Privacy & Security > Accessibility)? Asked each time: they may do it while we run.
fn may_type(ask: bool) -> bool {
    let options = CFDictionary::from_CFType_pairs(&[(CFString::new("AXTrustedCheckOptionPrompt"), CFBoolean::from(ask))]);
    unsafe { AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef()) }
}

/// What the other threads tell the main one.
enum Msg {
    Key(bool), // down?
    OtherKey,  // pressed while KEY was down: a shortcut or a special character, not dictation
    Click,
    Show(&'static str),
}

/// Watches KEY from its own thread, from when the user allows it on.
fn watch_key(to: EventLoopProxy<Msg>) {
    let me = std::process::id() as i64;
    loop {
        let down = Cell::new(false);
        let seen = |_, kind, e: &CGEvent| {
            match kind {
                CGEventType::FlagsChanged if e.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE) == KEY => {
                    // the flag alone doesn't tell the two Option keys apart
                    down.set(!down.get() && e.get_flags().contains(CGEventFlags::CGEventFlagAlternate));
                    to.send_event(Msg::Key(down.get())).ok();
                }
                CGEventType::KeyDown if down.get() && e.get_integer_value_field(EventField::EVENT_SOURCE_UNIX_PROCESS_ID) != me => {
                    to.send_event(Msg::OtherKey).ok();
                }
                CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput => CFRunLoop::get_current().stop(), // set it up again
                _ => {}
            }
            CallbackResult::Keep
        };
        if may_type(false) {
            // not ListenOnly: that needs a second permission, Input Monitoring
            CGEventTap::with_enabled(CGEventTapLocation::Session, CGEventTapPlacement::HeadInsertEventTap, CGEventTapOptions::Default,
                vec![CGEventType::FlagsChanged, CGEventType::KeyDown], seen, || {
                    to.send_event(Msg::Show(IDLE)).ok();
                    CFRunLoop::run_current();
                }).ok();
        }
        thread::sleep(Duration::from_secs(1));
    }
}

/// What the thread that recognizes and types is told.
enum Job {
    Start(u32), // sample rate
    Audio(Vec<f32>),
    Finish,
    Cancel,
}

/// The microphone, open; what it hears goes out as jobs.
struct Recording {
    _stream: cpal::Stream, // dropping it releases the microphone
    since: Instant,
    by_key: bool,
}

impl Recording {
    fn start(by_key: bool, jobs: mpsc::Sender<Job>) -> Result<Recording, Box<dyn std::error::Error>> {
        let mic = cpal::default_host().default_input_device().ok_or("no microphone")?;
        let config = mic.default_input_config()?.config();
        let channels = config.channels as usize;
        jobs.send(Job::Start(config.sample_rate))?;
        let stream = mic.build_input_stream(
            config,
            move |data: &[f32], _: &_| drop(jobs.send(Job::Audio(data.chunks(channels).map(|f| f.iter().sum::<f32>() / channels as f32).collect()))),
            |e| eprintln!("microphone: {e}"),
            None,
        )?;
        stream.play()?;
        Ok(Recording { _stream: stream, since: Instant::now(), by_key })
    }
}

/// One dictation: audio in, text to type out.
struct Dictation<'m> {
    session: tinyasr::Session<'m>,
    rate: u32,
    raw: Vec<f32>, // not resampled yet, after one block that was (the filter looks both ways)
    typist: Typist,
}

impl Dictation<'_> {
    fn new(models: &tinyasr::Models, rate: u32) -> Dictation<'_> {
        let session = tinyasr::Session::new(models, LANG, Default::default()).expect("language");
        Dictation { session, rate, raw: vec![0.0; rate as usize / 25], typist: Typist::default() }
    }

    fn hear(&mut self, pcm: &[f32]) -> String {
        self.raw.extend_from_slice(pcm);
        // blocks of 40 ms: whole samples at every common rate, before and after resampling
        let (block, out) = (self.rate as usize / 25, tinyasr::SAMPLE_RATE as usize / 25);
        let n = (self.raw.len() / block).saturating_sub(2);
        if n == 0 {
            return String::new();
        }
        let x = tinyasr::lid::resample(&self.raw[..(n + 2) * block], self.rate, tinyasr::SAMPLE_RATE);
        self.raw.drain(..n * block);
        let events = self.session.push(&x[out..(n + 1) * out]);
        self.typist.take(events)
    }

    /// The rest of the text, with a space for what comes next.
    fn finish(mut self) -> String {
        let mut text = self.hear(&vec![0.0; self.rate as usize / 25 * 2]);
        text += &self.typist.take(self.session.finish());
        if self.typist.at > 0 {
            text.push(' ');
        }
        text
    }
}

/// Decides what can be typed. It only ever adds: deleting to correct a word would eat the user's own text if the
/// cursor had moved.
#[derive(Default)]
struct Typist {
    words: Vec<tinyasr::Word>, // the dictation as recognized now
    done: usize,               // of them, final
    typed: Vec<String>,
    at: usize, // the place in `words` after the last one typed
}

impl Typist {
    fn take(&mut self, events: Vec<tinyasr::Event>) -> String {
        let mut text = String::new();
        for e in events {
            let ready = match e {
                tinyasr::Event::Commit(new) => {
                    self.words.truncate(self.done);
                    self.words.extend(new);
                    self.done = self.words.len();
                    self.done
                }
                tinyasr::Event::Partial { open, .. } => {
                    // heard the same twice in a row, and not among the newest
                    let same = open.iter().zip(&self.words[self.done..]).take_while(|(a, b)| a.text == b.text).count();
                    let sure = same.min(open.len().saturating_sub(GUESSES));
                    self.words.truncate(self.done);
                    self.words.extend(open);
                    self.done + sure
                }
                _ => continue,
            };
            self.at = self.place();
            while self.at < ready {
                let w = &self.words[self.at];
                if !w.join && !self.typed.is_empty() {
                    text.push(' ');
                }
                text += &w.text;
                self.typed.push(plain(&w.text));
                self.at += 1;
            }
        }
        text
    }

    /// Where the last words typed are in `words` now. A second look can drop or add a word before them ("Okay, so" to
    /// "So"); going by the count would then skip a word or type one twice.
    fn place(&self) -> usize {
        for n in [3, 2] {
            let Some(last) = self.typed.len().checked_sub(n).map(|i| &self.typed[i..]) else { continue };
            for off in [0, -1, 1, -2, 2, -3, 3] {
                let Some(end) = self.at.checked_add_signed(off) else { continue };
                if end >= n && self.words.get(end - n..end).is_some_and(|w| w.iter().zip(last).all(|(w, t)| plain(&w.text) == *t)) {
                    return end;
                }
            }
        }
        self.at
    }
}

/// Letters and digits only, to compare words.
fn plain(word: &str) -> String {
    word.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Inside Dictate.app, or the tinyasr folder when run with cargo.
fn models_dir() -> PathBuf {
    let bundled = std::env::current_exe().unwrap().parent().unwrap().join("../Resources");
    if bundled.join(MODEL).exists() { bundled } else { PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../tinyasr/models")) }
}

fn load_models() -> tinyasr::Models {
    let dir = models_dir();
    let mut m = tinyasr::Models::load_file(dir.join(MODEL), dir.join("silero_vad.onnx")).expect("models");
    m.set_threads(4);
    // no paragraph model on purpose: a typed line break would send the message in most chat apps
    m
}

/// Types as keyboard events, so the clipboard is left alone.
fn type_text(text: &str) {
    let source = CGEventSource::new(CGEventSourceStateID::Private).expect("event source");
    // an event carries only a short string
    for part in text.chars().collect::<Vec<_>>().chunks(16) {
        for down in [true, false] {
            let e = CGEvent::new_keyboard_event(source.clone(), 0, down).expect("key event");
            e.set_string(&part.iter().collect::<String>());
            e.set_flags(CGEventFlags::empty()); // KEY is usually held
            e.post(CGEventTapLocation::HID);
        }
        thread::sleep(Duration::from_millis(5)); // some apps drop events that come faster
    }
}

/// Puts the text on the clipboard, for when typing isn't allowed.
fn copy(text: &str) -> std::io::Result<()> {
    let mut p = Command::new("pbcopy").env("LC_CTYPE", "UTF-8").stdin(Stdio::piped()).spawn()?;
    p.stdin.take().unwrap().write_all(text.as_bytes())?;
    p.wait().map(drop)
}

fn main() {
    let mut event_loop = EventLoopBuilder::<Msg>::with_user_event().build();
    event_loop.set_activation_policy(ActivationPolicy::Accessory); // no Dock icon, never takes focus

    let to = event_loop.create_proxy();
    thread::spawn(move || watch_key(to));
    let to = event_loop.create_proxy();
    TrayIconEvent::set_event_handler(Some(move |e| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
            to.send_event(Msg::Click).ok();
        }
    }));

    let (jobs, queue) = mpsc::channel();
    let to = event_loop.create_proxy();
    thread::spawn(move || {
        let models = load_models();
        let mut dictation = None;
        let mut text = String::new(); // to type
        for job in queue {
            let finished = matches!(job, Job::Finish);
            match job {
                Job::Start(rate) => dictation = Some(Dictation::new(&models, rate)),
                Job::Audio(pcm) => if let Some(d) = &mut dictation { text += &d.hear(&pcm) },
                Job::Finish => if let Some(d) = dictation.take() { text += &d.finish() },
                Job::Cancel => { dictation = None; text.clear() }
            }
            let mut status = IDLE;
            if !text.is_empty() && may_type(false) {
                type_text(&text);
                text.clear();
            } else if !text.is_empty() && finished {
                copy(&text).ok();
                text.clear();
                // the switch that fixes this
                Command::new("open").arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility").status().ok();
                status = ON_CLIPBOARD;
            }
            if finished {
                to.send_event(Msg::Show(status)).ok();
            }
        }
    });

    let mut tray = None;
    let mut recording: Option<Recording> = None;
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        let msg = match event {
            Event::NewEvents(StartCause::Init) => {
                let menu = Menu::new();
                menu.append_items(&[
                    &MenuItem::new("Hold Right Option (⌥) and talk", false, None),
                    &PredefinedMenuItem::separator(),
                    &PredefinedMenuItem::quit(Some("Quit Dictate")),
                ]).expect("menu");
                let status = if may_type(true) { IDLE } else { LOCKED };
                tray = Some(TrayIconBuilder::new().with_title(status).with_tooltip("Dictate").with_menu(Box::new(menu))
                    .with_menu_on_left_click(false).build().expect("menu bar icon"));
                return;
            }
            Event::UserEvent(m) => m,
            _ => return,
        };
        let Some(tray) = &tray else { return };
        let show = |s| tray.set_title(Some(s));
        let by_key = recording.as_ref().is_some_and(|r| r.by_key);
        match msg {
            Msg::Show(status) => if recording.is_none() { show(status) },
            Msg::Key(true) | Msg::Click if recording.is_none() => match Recording::start(matches!(msg, Msg::Key(_)), jobs.clone()) {
                Ok(r) => { recording = Some(r); show(RECORDING) }
                Err(e) => { eprintln!("microphone: {e}"); show(NO_MIC) }
            },
            Msg::OtherKey if by_key => { recording = None; jobs.send(Job::Cancel).ok(); show(IDLE) }
            Msg::Key(false) if by_key && recording.as_ref().unwrap().since.elapsed() < HOLD => { recording = None; jobs.send(Job::Cancel).ok(); show(IDLE) }
            Msg::Key(false) if !by_key => {}
            Msg::Key(false) | Msg::Click => {
                recording = None; // first, so that all of its audio is in the queue
                show(BUSY);
                jobs.send(Job::Finish).ok();
            }
            Msg::Key(true) | Msg::OtherKey => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinyasr::{Event, Word};

    fn words(s: &str) -> Vec<Word> {
        s.split_whitespace().map(|w| Word { text: w.into(), start: 0.0, end: 0.0, join: false }).collect()
    }

    /// What is typed after each event; "=" marks final text.
    fn typed(events: &[&str]) -> Vec<String> {
        let mut t = Typist::default();
        events.iter().map(|e| t.take(vec![match e.strip_prefix('=') {
            Some(e) => Event::Commit(words(e)),
            None => Event::Partial { open: words(e), tail: vec![] },
        }])).collect()
    }

    #[test]
    fn types_only_what_is_sure() {
        assert_eq!(typed(&["Move it to next.", "Move it to next to", "Move it to next Tuesday.", "=Move it to next Tuesday.", "=Thanks."]),
            ["", "Move it to", "", " next Tuesday.", " Thanks."]);
        // a sentence becomes final while the next one has begun
        assert_eq!(typed(&["One two. Three four five", "One two. Three four five six", "=One two.", "Three four five six", "=Three four five six."]),
            ["", "One two. Three four", "", "", " five six."]);
    }

    #[test]
    fn neither_skips_nor_repeats_when_words_come_and_go() {
        let a = "Okay, so I was thinking about the";
        assert_eq!(typed(&[a, a, "=So I was thinking about the trip."]).concat(), "Okay, so I was thinking about the trip.");
        let a = "I was thinking about the trip next";
        assert_eq!(typed(&[a, a, "=So I was thinking about the trip next month."]).concat(), "I was thinking about the trip next month.");
        let a = "the design teams still need a";
        assert_eq!(typed(&[a, a, "=The design team still needs a break."]).concat(), "the design teams still needs a break.");
    }

    #[test]
    fn hears_speech_at_microphone_rates() {
        let models = load_models();
        for rate in [48_000, 44_100, 16_000] {
            let wav = std::env::temp_dir().join(format!("dictate-test-{rate}.wav"));
            assert!(Command::new("say").arg(format!("--data-format=LEF32@{rate}")).arg("-o").arg(&wav)
                .arg("The quick brown fox jumps over the lazy dog, and then it sleeps in the sun.").status().unwrap().success());
            let bytes = std::fs::read(&wav).unwrap();
            let data = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
            let pcm: Vec<f32> = bytes[data..].chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
            let mut d = Dictation::new(&models, rate);
            let live: String = pcm.chunks(512).map(|c| d.hear(c)).collect();
            assert!(live.split(' ').count() >= 10, "typed while speaking: {live:?}");
            let all = live + &d.finish();
            let (heard, said) = (all.split_whitespace().map(plain), "the quick brown fox jumps over the lazy dog and then it sleeps in the sun".split(' '));
            assert_eq!(heard.clone().count(), said.clone().count(), "{all:?}");
            assert!(heard.zip(said).filter(|(h, s)| h != s).count() <= 1, "more than one word misheard: {all:?}");
        }
        // silence, or nothing at all, types nothing
        let mut d = Dictation::new(&models, 48_000);
        assert_eq!(d.hear(&[0.0; 96_000]) + &d.finish(), "");
        assert_eq!(Dictation::new(&models, 48_000).finish(), "");
    }
}
