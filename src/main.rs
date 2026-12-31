//! Menu bar dictation: hold Right Option and talk, let go and it's typed. Clicking the icon starts and stops too.
//! The text is typed wherever the cursor is. Everything runs on this Mac.
use std::{cell::Cell, io::Write, path::PathBuf, process::{Command, Stdio}, sync::{Arc, Mutex, mpsc}, thread, time::{Duration, Instant}};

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

/// The microphone, open, and what it has heard.
struct Recording {
    _stream: cpal::Stream, // dropping it releases the microphone
    // ponytail: grows ~11 MB a minute until stopped; add a time limit if it gets left on
    samples: Arc<Mutex<Vec<f32>>>,
    rate: u32,
    since: Instant,
    by_key: bool,
}

impl Recording {
    fn start(by_key: bool) -> Result<Recording, Box<dyn std::error::Error>> {
        let mic = cpal::default_host().default_input_device().ok_or("no microphone")?;
        let config = mic.default_input_config()?.config();
        let (rate, channels) = (config.sample_rate, config.channels as usize);
        let samples = Arc::new(Mutex::new(Vec::new()));
        let sink = samples.clone();
        let stream = mic.build_input_stream(
            config,
            move |data: &[f32], _: &_| sink.lock().unwrap().extend(data.chunks(channels).map(|f| f.iter().sum::<f32>() / channels as f32)),
            |e| eprintln!("microphone: {e}"),
            None,
        )?;
        stream.play()?;
        Ok(Recording { _stream: stream, samples, rate, since: Instant::now(), by_key })
    }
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
    m
}

/// No paragraph model on purpose: a typed line break would send the message in most chat apps.
fn transcribe(models: &tinyasr::Models, pcm: &[f32], rate: u32) -> String {
    let mut t = tinyasr::Transcription::new(models, LANG, tinyasr::DEFAULT_BEAM).expect("language");
    t.push(&tinyasr::lid::resample(pcm, rate, tinyasr::SAMPLE_RATE));
    t.finish();
    let mut text = String::new();
    for w in t.flatten() {
        if !w.join && !text.is_empty() {
            text.push(' ');
        }
        text += &w.text;
    }
    text
}

/// Types as keyboard events, so the clipboard is left alone.
fn type_text(text: &str) {
    let source = CGEventSource::new(CGEventSourceStateID::Private).expect("event source");
    // an event carries only a short string
    for part in text.chars().collect::<Vec<_>>().chunks(16) {
        for down in [true, false] {
            let e = CGEvent::new_keyboard_event(source.clone(), 0, down).expect("key event");
            e.set_string(&part.iter().collect::<String>());
            e.set_flags(CGEventFlags::empty()); // whatever keys are held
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

    let (audio, jobs) = mpsc::channel::<(Vec<f32>, u32)>();
    let to = event_loop.create_proxy();
    thread::spawn(move || {
        let models = load_models();
        for (pcm, rate) in jobs {
            let text = transcribe(&models, &pcm, rate);
            let mut status = IDLE;
            if !text.is_empty() {
                if may_type(false) {
                    type_text(&(text + " "));
                } else {
                    copy(&text).ok();
                    // the switch that fixes this
                    Command::new("open").arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility").status().ok();
                    status = ON_CLIPBOARD;
                }
            }
            to.send_event(Msg::Show(status)).ok();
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
            Msg::Key(true) | Msg::Click if recording.is_none() => match Recording::start(matches!(msg, Msg::Key(_))) {
                Ok(r) => { recording = Some(r); show(RECORDING) }
                Err(e) => { eprintln!("microphone: {e}"); show(NO_MIC) }
            },
            Msg::OtherKey if by_key => { recording = None; show(IDLE) }
            Msg::Key(false) if by_key && recording.as_ref().unwrap().since.elapsed() < HOLD => { recording = None; show(IDLE) }
            Msg::Key(false) if !by_key => {}
            Msg::Key(false) | Msg::Click => {
                let r = recording.take().unwrap();
                show(BUSY);
                let pcm = std::mem::take(&mut *r.samples.lock().unwrap());
                audio.send((pcm, r.rate)).ok();
            }
            Msg::Key(true) | Msg::OtherKey => {}
        }
    });
}

#[test]
fn hears_speech_at_microphone_rate() {
    let wav = std::env::temp_dir().join("dictate-test.wav");
    assert!(Command::new("say").args(["--data-format=LEF32@48000", "-o"]).arg(&wav).arg("The quick brown fox jumps over the lazy dog.").status().unwrap().success());
    let bytes = std::fs::read(&wav).unwrap();
    let data = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
    let pcm: Vec<f32> = bytes[data..].chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
    let models = load_models();
    assert_eq!(transcribe(&models, &pcm, 48_000).to_lowercase().trim_end_matches('.'), "the quick brown fox jumps over the lazy dog");
    assert_eq!(transcribe(&models, &[0.0; 48_000], 48_000), ""); // silence types nothing
    assert_eq!(transcribe(&models, &[], 48_000), "");
}
