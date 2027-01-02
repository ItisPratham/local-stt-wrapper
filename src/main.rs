//! Menu bar dictation: hold Right Option and talk. The text is typed wherever the cursor is, as you speak.
//! Everything runs on this Mac.
mod bubble;
mod languages;
mod setup;

use std::{cell::Cell, fs, io::{self, Write}, path::PathBuf, process::{Command, Stdio}, sync::{Arc, mpsc}, thread, time::{Duration, Instant}};

use core_foundation::{base::TCFType, boolean::CFBoolean, dictionary::{CFDictionary, CFDictionaryRef}, runloop::CFRunLoop, string::CFString};
use core_graphics::{event::{CGEvent, CGEventFlags, CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventType, CallbackResult, EventField, KeyCode}, event_source::{CGEventSource, CGEventSourceStateID}};
use bubble::Bubble;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use languages::Language;
use setup::{Microphone, Setup};
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSColor, NSImage, NSImageSymbolConfiguration, NSSquareStatusItemLength};
use objc2_foundation::{NSArray, NSString, NSUserDefaults, ns_string};
use objc2_service_management::{SMAppService, SMAppServiceStatus};
use tao::{event::{Event, StartCause}, event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy}, platform::macos::{ActivationPolicy, EventLoopExtMacOS}};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent, menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu}};

/// Held to talk. A modifier key, so it types nothing itself (Control is out: twice opens Apple's own Dictation).
const KEY: i64 = KeyCode::RIGHT_OPTION as i64;
/// A shorter press is a tap: two start hands-free dictation, one is a slip.
const HOLD: Duration = Duration::from_millis(300);
/// The longest wait between two taps that belong together.
const BETWEEN: Duration = Duration::from_millis(400);
/// How long the bubble stays after the last words, and with a problem.
const LINGER: Duration = Duration::from_millis(600);
const PROBLEM: Duration = Duration::from_secs(5);
/// The newest words are still guesses ("to next" becomes "to next Tuesday"): this many wait for more speech. Text
/// then runs about 0.7 s behind; waiting for more words took longer and was no more accurate.
const GUESSES: usize = 2;
/// How strongly the user's own words are favored. In tests tinyasr's default, 1.3, still missed a third of them; 2 got
/// 33 of 36, and none were heard where they weren't said.
const PULL: f32 = 2.0;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
}

/// Has the user allowed typing (Privacy & Security > Accessibility)? Asked each time: they may do it while we run.
fn may_type(ask: bool) -> bool {
    let options = CFDictionary::from_CFType_pairs(&[(CFString::new("AXTrustedCheckOptionPrompt"), CFBoolean::from(ask))]);
    unsafe { AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef()) }
}

/// What the other threads, the icon and the menu tell the app.
enum Msg {
    Key(bool, Instant), // down? and when: opening the microphone can hold up these messages
    OtherKey,           // pressed while KEY was down: a shortcut or a special character, not dictation
    Icon,               // clicked
    Menu(String),
    Permission, // to type, given or taken away
    Problem(String),
    Progress(u64), // of a download, in percent
    Downloaded(Result<(), String>),
    Level(f32),            // how loud it is
    Heard(String, String), // the newest words typed, and the ones that may still change
    Done(bool),            // a dictation is typed; whether there was anything to type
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
                    to.send_event(Msg::Key(down.get(), Instant::now())).ok();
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
                    to.send_event(Msg::Permission).ok();
                    CFRunLoop::run_current();
                }).ok();
            to.send_event(Msg::Permission).ok();
        }
        thread::sleep(Duration::from_secs(1));
    }
}

/// Tells what the presses of KEY mean.
#[derive(Default)]
struct Presses {
    down: Option<Instant>,   // since when, if no other key was pressed meanwhile
    tapped: Option<Instant>, // the end of a tap that a second one may follow
}

#[derive(Debug, PartialEq)]
enum Press {
    Hold,
    Tap,
    SecondTap,
}

impl Presses {
    /// None if it was for another key.
    fn up(&mut self, at: Instant) -> Option<Press> {
        let down = self.down.take()?;
        let second = self.tapped.take().is_some_and(|tapped| down - tapped <= BETWEEN);
        if at - down >= HOLD {
            return Some(Press::Hold);
        }
        if second {
            return Some(Press::SecondTap);
        }
        self.tapped = Some(at);
        Some(Press::Tap)
    }
}

/// What the thread that recognizes and types is told.
enum Job {
    Start(u32, Language), // sample rate
    Audio(Vec<f32>),
    Finish,
    Cancel,
}

/// The microphone, open; what it hears goes out as jobs.
struct Recording {
    _stream: cpal::Stream, // dropping it releases the microphone
    by_key: bool,          // for as long as KEY is held; otherwise hands-free
}

impl Recording {
    fn start(by_key: bool, language: Language, jobs: mpsc::Sender<Job>, to: EventLoopProxy<Msg>) -> Result<Recording, Box<dyn std::error::Error>> {
        let mic = cpal::default_host().default_input_device().ok_or("none found")?;
        let config = mic.default_input_config()?.config();
        let channels = config.channels as usize;
        jobs.send(Job::Start(config.sample_rate, language))?;
        let (often, mut power, mut count) = (config.sample_rate as usize / 20, 0.0, 0); // 20 times a second
        let stream = mic.build_input_stream(
            config,
            move |data: &[f32], _: &_| {
                let pcm: Vec<f32> = data.chunks(channels).map(|f| f.iter().sum::<f32>() / channels as f32).collect();
                power += pcm.iter().map(|x| x * x).sum::<f32>();
                count += pcm.len();
                if count >= often {
                    to.send_event(Msg::Level((power / count as f32).sqrt())).ok();
                    (power, count) = (0.0, 0);
                }
                jobs.send(Job::Audio(pcm)).ok();
            },
            |e| eprintln!("microphone: {e}"),
            None,
        )?;
        stream.play()?;
        Ok(Recording { _stream: stream, by_key })
    }
}

/// One dictation: audio in, text to type out.
struct Dictation<'m> {
    session: tinyasr::Session<'m>,
    rate: u32,
    raw: Vec<f32>, // not resampled yet, after one block that was (the filter looks both ways)
    typist: Typist,
    spaced: bool, // the language puts spaces between words
}

impl Dictation<'_> {
    /// `words`: the user's own, one per line; lines starting with # are notes.
    fn new<'m>(models: &'m tinyasr::Models, language: &str, rate: u32, words: &str) -> Dictation<'m> {
        let mut session = tinyasr::Session::new(models, language, Default::default()).expect("the model has the language");
        let words: Vec<&str> = words.lines().map(str::trim).filter(|w| !w.is_empty() && !w.starts_with('#')).collect();
        session.set_context_phrases(&words, PULL);
        let spaced = !["zh", "yue", "ja"].contains(&language.split('-').next().unwrap());
        Dictation { session, rate, raw: vec![0.0; rate as usize / 25], typist: Typist::default(), spaced }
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
    fn finish(&mut self) -> String {
        let mut text = self.hear(&vec![0.0; self.rate as usize / 25 * 2]);
        let mut events = self.session.finish();
        for e in &mut events {
            // tinyasr's mark for a sentence that was cut off; letting go of the key soon after a word is enough for it
            if let tinyasr::Event::Commit(words) = e && let Some(last) = words.last_mut() {
                last.text.truncate(last.text.trim_end_matches("...").len());
            }
        }
        text += &self.typist.take(events);
        if self.spaced && !self.typist.typed.is_empty() {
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
    typed: Vec<tinyasr::Word>, // as they were then; `words` may have changed since
    at: usize, // the place in `words` after the last one typed
}

impl Typist {
    fn take(&mut self, events: Vec<tinyasr::Event>) -> String {
        let mut text = String::new();
        if events.is_empty() {
            return text;
        }
        let waiting: Vec<String> = self.words.iter().skip(self.at).map(|w| plain(&w.text)).collect();
        // all events first: a sentence that has become final comes with what follows it, and only both have the place
        let mut ready = self.done;
        for e in events {
            match e {
                tinyasr::Event::Commit(new) => {
                    self.words.truncate(self.done);
                    self.words.extend(new);
                    self.done = self.words.len();
                    ready = self.done;
                }
                tinyasr::Event::Partial { open, .. } => {
                    // heard the same twice in a row, and not among the newest
                    let same = open.iter().zip(&self.words[self.done..]).take_while(|(a, b)| a.text == b.text).count();
                    ready = self.done + same.min(open.len().saturating_sub(GUESSES));
                    self.words.truncate(self.done);
                    self.words.extend(open);
                }
                _ => {}
            }
        }
        self.at = self.place(&waiting);
        while self.at < ready {
            let w = &self.words[self.at];
            if !w.join && !self.typed.is_empty() {
                text.push(' ');
            }
            text += &w.text;
            self.typed.push(w.clone());
            self.at += 1;
        }
        text
    }

    /// For the bubble: the newest words typed, and the ones that wait.
    fn view(&self) -> (String, String) {
        let text = |words: &[tinyasr::Word]| words.iter().map(|w| if w.join { w.text.clone() } else { format!(" {}", w.text) }).collect::<String>();
        let (typed, guess) = (text(&self.typed[self.typed.len().saturating_sub(16)..]), text(&self.words[self.at.min(self.words.len())..]));
        if typed.is_empty() { (typed, guess.trim_start().into()) } else { (typed.trim_start().into(), guess) }
    }

    /// Where to go on in `words`, now that they have changed. A second look can add, drop or change words around the
    /// place ("find option" to "find an option"); going by the count would then skip a word or type one twice. So it
    /// is where the words typed, before it, and the ones that were waiting, after it, fit with the fewest changes.
    fn place(&self, waiting: &[String]) -> usize {
        const SPAN: usize = 12; // words looked at on each side
        let from = self.at.min(self.words.len()).saturating_sub(SPAN + 4);
        let near: Vec<String> = self.words[from..].iter().take(2 * (SPAN + 4)).map(|w| plain(&w.text)).collect();
        let typed: Vec<String> = self.typed.iter().skip(self.typed.len().saturating_sub(SPAN)).map(|w| plain(&w.text)).collect();
        let before = changes(typed.iter(), near.iter());
        let after = changes(waiting.iter().take(SPAN).rev(), near.iter().rev());
        from + (0..=near.len()).min_by_key(|&i| before[i] + after[near.len() - i]).unwrap()
    }
}

/// The fewest words to add, drop or change to make `words` a stretch of `text`, for every place the stretch can end.
fn changes<'a>(words: impl Iterator<Item = &'a String>, text: impl Iterator<Item = &'a String> + Clone) -> Vec<usize> {
    let mut row = vec![0; text.clone().count() + 1];
    for w in words {
        let mut diagonal = row[0];
        row[0] += 1;
        for (i, t) in text.clone().enumerate() {
            let best = (diagonal + (w != t) as usize).min(row[i] + 1).min(row[i + 1] + 1);
            diagonal = std::mem::replace(&mut row[i + 1], best);
        }
    }
    row
}

/// Letters and digits only, to compare words.
fn plain(word: &str) -> String {
    word.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The thread that recognizes and types.
fn recognize(queue: mpsc::Receiver<Job>, to: EventLoopProxy<Msg>, mut language: Language) {
    let mut next = None;
    loop {
        let models = load(language);
        let mut dictation = None;
        let mut text = String::new(); // to type
        let mut view = Default::default();
        loop {
            let Some(job) = next.take().or_else(|| queue.recv().ok()) else { return };
            let finished = matches!(job, Job::Finish);
            match job {
                // another model first; what is said meanwhile waits in the queue
                Job::Start(_, l) if l.code != language.code => {
                    language = l;
                    next = Some(job);
                    break;
                }
                Job::Start(rate, _) => match &models {
                    Ok(m) => dictation = Some(Dictation::new(m, language.code, rate, &fs::read_to_string(words_file()).unwrap_or_default())),
                    Err(e) => drop(to.send_event(Msg::Problem(format!("Couldn't load {}: {e}", language.name)))),
                },
                Job::Audio(pcm) => if let Some(d) = &mut dictation { text += &d.hear(&pcm) },
                Job::Finish => if let Some(d) = &mut dictation { text += &d.finish() },
                Job::Cancel => { dictation = None; text.clear() }
            }
            if let Some(d) = &dictation && view != d.typist.view() {
                view = d.typist.view();
                to.send_event(Msg::Heard(view.0.clone(), view.1.clone())).ok();
            }
            if !text.is_empty() && may_type(false) {
                type_text(&text);
                text.clear();
            }
            if finished {
                let said = dictation.take().is_some_and(|d| !d.typist.typed.is_empty());
                if text.is_empty() {
                    to.send_event(Msg::Done(said)).ok();
                } else {
                    copy(&text).ok();
                    text.clear();
                    to.send_event(Msg::Problem("Copied. Typing isn't allowed yet".into())).ok();
                    open_settings("Privacy_Accessibility").ok(); // the switch that fixes this
                }
            }
        }
    }
}

fn load(language: Language) -> Result<tinyasr::Models, &'static str> {
    let mut m = tinyasr::Models::load_file(language.model.path().ok_or("its file is gone")?, languages::bundled("silero_vad.onnx"))?;
    m.set_threads(4);
    // no paragraph model on purpose: a typed line break would send the message in most chat apps
    Ok(m)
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
fn copy(text: &str) -> io::Result<()> {
    let mut p = Command::new("pbcopy").env("LC_CTYPE", "UTF-8").stdin(Stdio::piped()).spawn()?;
    p.stdin.take().unwrap().write_all(text.as_bytes())?;
    p.wait().map(drop)
}

/// A list in System Settings > Privacy & Security.
fn open_settings(list: &str) -> io::Result<()> {
    Command::new("open").arg(format!("x-apple.systempreferences:com.apple.preference.security?{list}")).status().map(drop)
}

/// The setting for whether typing was ever allowed.
fn typed_before() -> &'static NSString {
    ns_string!("typedBefore")
}

/// The setting for when the bubble is turned off.
fn no_bubble() -> &'static NSString {
    ns_string!("noBubble")
}

fn words_file() -> PathBuf {
    languages::support_dir().join("words.txt")
}

fn open_words() -> io::Result<()> {
    if !words_file().exists() {
        fs::create_dir_all(languages::support_dir())?;
        fs::write(words_file(), "# Names and words Dictate should know, one per line, spelled the way you want them typed.\n# Save this file and the next dictation uses it. The first 64 count.\n\nGitHub\n")?;
    }
    Command::new("open").arg("-t").arg(words_file()).status().map(drop)
}

fn opens_at_login() -> bool {
    unsafe { SMAppService::mainAppService().status() == SMAppServiceStatus::Enabled }
}

fn open_at_login(on: bool) -> Result<(), String> {
    let app = unsafe { SMAppService::mainAppService() };
    let result = unsafe { if on { app.registerAndReturnError() } else { app.unregisterAndReturnError() } };
    result.map_err(|e| e.localizedDescription().to_string())
}

/// The language used last, if its model is still there; otherwise the first, which comes with the app.
fn last_language() -> Language {
    let code = NSUserDefaults::standardUserDefaults().stringForKey(ns_string!("language")).map(|c| c.to_string());
    languages::all().find(|l| Some(l.code) == code.as_deref() && l.model.path().is_some()).unwrap_or_else(|| languages::all().next().unwrap())
}

/// The languages on this Mac, then the others to download.
fn language_menu(current: Language, downloading: bool) -> Submenu {
    let menu = Submenu::new(format!("Language: {}", current.name), true);
    let (mut here, mut others): (Vec<_>, Vec<_>) = languages::all().partition(|l| l.model.path().is_some());
    here.sort_by_key(|l| l.name);
    for l in here {
        menu.append(&CheckMenuItem::with_id(l.code, l.name, true, l.code == current.code, None)).ok();
    }
    let more = Submenu::new(if downloading { "Downloading…" } else { "Add a Language" }, !downloading);
    // a file has all the ways of writing its languages: one entry gets them all
    let plain = |l: &Language| l.name.split(" (").next().unwrap();
    others.sort_by_key(plain);
    others.dedup_by_key(|l| plain(l));
    for l in others {
        more.append(&MenuItem::with_id(l.code, format!("{} ({} MB)", plain(&l), l.model.megabytes()), true, None)).ok();
    }
    menu.append_items(&[&PredefinedMenuItem::separator(), &more]).ok();
    menu
}

/// One of the system's own symbols. They follow the light or dark menu bar by themselves; red is for recording.
fn symbol(name: &str, says: &str, red: bool) -> Option<Retained<NSImage>> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), Some(&NSString::from_str(says)))?;
    if !red {
        return Some(image);
    }
    image.imageWithSymbolConfiguration(&NSImageSymbolConfiguration::configurationWithPaletteColors(&NSArray::from_retained_slice(&[NSColor::systemRedColor()])))
}

/// The menu bar icon with its menu, and what is going on.
struct App {
    to: EventLoopProxy<Msg>,
    jobs: mpsc::Sender<Job>,
    tray: TrayIcon,
    menu: Menu,
    status: MenuItem,
    hands_free: MenuItem,
    languages: Submenu,
    show_bubble: CheckMenuItem,
    login: CheckMenuItem,
    bubble: Bubble,
    setup: Option<Setup>, // once it was needed
    asked: bool,          // for Accessibility, since the start
    due: Option<Instant>, // when the bubble comes up or goes
    language: Language,
    presses: Presses,
    recording: Option<Recording>,
    download: Option<(Language, u64)>, // percent
    problem: Option<String>,           // until the next dictation
}

impl App {
    fn new(to: EventLoopProxy<Msg>, jobs: mpsc::Sender<Job>, language: Language) -> App {
        let menu = Menu::new();
        let status = MenuItem::with_id("status", "", false, None);
        let hands_free = MenuItem::with_id("hands-free", "", true, None);
        let languages = language_menu(language, false);
        let show_bubble = CheckMenuItem::with_id("bubble", "Show Bubble", true, !NSUserDefaults::standardUserDefaults().boolForKey(no_bubble()), None);
        let login = CheckMenuItem::with_id("login", "Open at Login", true, opens_at_login(), None);
        menu.append_items(&[
            &status,
            &hands_free,
            &PredefinedMenuItem::separator(),
            &languages, // LANGUAGES_AT
            &MenuItem::with_id("words", "Names and Words…", true, None),
            &PredefinedMenuItem::separator(),
            &show_bubble,
            &login,
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("version", concat!("Version ", env!("CARGO_PKG_VERSION")), false, None),
            &PredefinedMenuItem::quit(Some("Quit Dictate")),
        ]).expect("menu");
        let tray = TrayIconBuilder::new().with_menu(Box::new(menu.clone())).build().expect("menu bar icon");
        if let Some(item) = tray.ns_status_item() {
            item.setLength(NSSquareStatusItemLength); // or the icons beside it would move with every change
        }
        let click = to.clone();
        let bubble = Bubble::new(MainThreadMarker::new().unwrap(), move || drop(click.send_event(Msg::Icon)));
        let app = App {
            to, jobs, tray, menu, status, hands_free, languages, show_bubble, login, bubble, setup: None, asked: false, due: None, language, presses: Presses::default(), recording: None, download: None, problem: None,
        };
        app.show();
        app
    }

    fn handle(&mut self, msg: Msg) {
        let by_key = self.recording.as_ref().is_some_and(|r| r.by_key);
        match msg {
            // many a second, and nothing for the icon or the menu
            Msg::Level(loud) => return if self.recording.is_some() { self.bubble.level(loud) },
            Msg::Heard(typed, guess) => return self.bubble.hear(&typed, &guess),
            Msg::Key(true, at) => {
                self.presses.down = Some(at);
                if self.recording.is_none() {
                    self.start(true);
                }
            }
            Msg::Key(false, at) => match (self.presses.up(at), &mut self.recording) {
                (Some(Press::SecondTap), Some(r)) if r.by_key => {
                    r.by_key = false; // goes on without the key
                    self.due = Some(Instant::now());
                }
                (Some(press), Some(r)) if r.by_key => self.stop(press == Press::Hold),
                (Some(_), Some(_)) => {
                    self.presses.tapped = None; // or a second tap to be sure would start it again
                    self.stop(true);
                }
                _ => {}
            },
            Msg::OtherKey => {
                self.presses = Presses::default();
                if by_key {
                    self.stop(false);
                }
            }
            Msg::Icon if self.recording.is_some() && !by_key => self.stop(true),
            Msg::Menu(id) => {
                self.problem = None;
                if let Err(p) = self.choose(&id) {
                    self.fail(p);
                }
            }
            Msg::Problem(p) => self.fail(p),
            Msg::Done(said) => if self.recording.is_none() {
                let end = Instant::now() + if said { LINGER } else { Duration::ZERO };
                self.due = Some(self.due.map_or(end, |due| due.max(end))); // a problem stays longer
            },
            Msg::Permission if may_type(false) => NSUserDefaults::standardUserDefaults().setBool_forKey(true, typed_before()),
            Msg::Progress(percent) => if let Some(d) = &mut self.download { d.1 = percent },
            Msg::Downloaded(result) => if let Some((language, _)) = self.download.take() {
                match result {
                    Ok(()) => self.speak(language),
                    Err(e) => self.fail(format!("Couldn't download {}: {e}", language.name)),
                }
                self.list_languages();
            },
            _ => {}
        }
        self.show();
    }

    fn start(&mut self, by_key: bool) {
        self.problem = None;
        if setup::microphone() != Microphone::Allowed {
            return self.set_up(); // it would record silence
        }
        match Recording::start(by_key, self.language, self.jobs.clone(), self.to.clone()) {
            Ok(r) => {
                self.recording = Some(r);
                self.due = Some(Instant::now() + HOLD); // not for a slip, or a special character
            }
            Err(e) => self.fail(format!("Couldn't open the microphone: {e}")),
        }
    }

    /// Until the next dictation the menu says it. The bubble does for a while, unless it is showing words.
    fn fail(&mut self, problem: String) {
        if self.show_bubble.is_checked() && !(self.recording.is_some() && self.bubble.is_up()) {
            self.bubble.warn(&problem);
            self.due = Some(Instant::now() + PROBLEM);
        }
        self.problem = Some(problem);
    }

    /// Opens the window for the permissions.
    fn set_up(&mut self) {
        let to = self.to.clone();
        self.setup.get_or_insert_with(|| Setup::new(MainThreadMarker::new().unwrap(), move |ask| drop(to.send_event(Msg::Menu(ask.into()))))).open();
        self.look_at_permissions();
    }

    fn look_at_permissions(&mut self) {
        let Some(setup) = self.setup.as_mut().filter(|s| s.is_open()) else { return };
        if setup.show(may_type(false), NSUserDefaults::standardUserDefaults().boolForKey(typed_before()), setup::microphone()) {
            self.show();
        }
    }

    /// Brings the bubble up or takes it away, when that is due.
    fn tick(&mut self) {
        if self.due.is_none_or(|due| Instant::now() < due) {
            return;
        }
        self.due = None;
        match &self.recording {
            Some(r) if self.problem.is_none() && self.show_bubble.is_checked() => {
                let name = self.language.name.split(" (").next();
                self.bubble.listen(name.filter(|_| self.language.code != "en"), !r.by_key);
            }
            _ => self.bubble.hide(),
        }
    }

    fn stop(&mut self, keep: bool) {
        self.recording = None; // first, so that all of its audio is in the queue
        self.jobs.send(if keep { Job::Finish } else { Job::Cancel }).ok();
        self.bubble.quiet();
        if !keep {
            self.due = Some(Instant::now());
        }
    }

    /// Does what the menu item with this id says.
    fn choose(&mut self, id: &str) -> Result<(), String> {
        match id {
            "status" => self.set_up(),
            "accessibility" => {
                may_type(true); // puts Dictate in the list and asks, but maybe not a second time
                if std::mem::replace(&mut self.asked, true) {
                    open_settings("Privacy_Accessibility").map_err(|e| e.to_string())?;
                }
            }
            "microphone" if setup::microphone() == Microphone::NotAsked => setup::ask_for_microphone(),
            "microphone" => open_settings("Privacy_Microphone").map_err(|e| e.to_string())?,
            "done" => if let Some(setup) = &self.setup { setup.close() },
            "hands-free" if self.recording.is_some() => self.stop(true),
            "hands-free" => self.start(false),
            "words" => open_words().map_err(|e| format!("Couldn't open the list: {e}"))?,
            "bubble" => {
                NSUserDefaults::standardUserDefaults().setBool_forKey(!self.show_bubble.is_checked(), no_bubble());
                self.due = Some(Instant::now());
            }
            "login" => {
                let result = open_at_login(!opens_at_login());
                self.login.set_checked(opens_at_login());
                result.map_err(|e| {
                    unsafe { SMAppService::openSystemSettingsLoginItems() }; // there it can be done by hand
                    format!("macOS refused. Add or remove Dictate in Login Items ({e})")
                })?;
            }
            code => if let Some(language) = languages::all().find(|l| l.code == code) {
                if language.model.path().is_some() {
                    self.speak(language);
                } else if self.download.is_none() {
                    self.download = Some((language, 0));
                    let to = self.to.clone();
                    thread::spawn(move || {
                        let result = language.model.download(|percent| drop(to.send_event(Msg::Progress(percent))));
                        to.send_event(Msg::Downloaded(result)).ok();
                    });
                }
                self.list_languages();
            },
        }
        Ok(())
    }

    /// From the next dictation on.
    fn speak(&mut self, language: Language) {
        self.language = language;
        unsafe { NSUserDefaults::standardUserDefaults().setObject_forKey(Some(&NSString::from_str(language.code)), ns_string!("language")) };
    }

    fn list_languages(&mut self) {
        const LANGUAGES_AT: usize = 3;
        let new = language_menu(self.language, self.download.is_some());
        self.menu.remove(&self.languages).ok();
        self.menu.insert(&new, LANGUAGES_AT).ok();
        self.languages = new;
    }

    /// The icon, and the same in words as the menu's first line.
    fn show(&self) {
        let allowed = may_type(false) && setup::microphone() == Microphone::Allowed;
        let hands_free = self.recording.as_ref().is_some_and(|r| !r.by_key);
        let (icon, says) = match (&self.recording, &self.problem, &self.download) {
            (Some(r), ..) => ("mic.fill", if r.by_key { "Listening…" } else { "Listening. Press Right Option (⌥) to stop" }.into()),
            _ if !allowed => ("mic.slash", "Finish Setup…".into()),
            (_, Some(p), _) => ("exclamationmark.triangle", p.clone()),
            (.., Some((l, percent))) => ("arrow.down.circle", format!("Downloading {}… {percent}%", l.name)),
            _ => ("mic", "Hold Right Option (⌥) and talk".into()),
        };
        self.status.set_text(&says);
        self.status.set_enabled(!allowed); // then a click opens the window for it
        self.hands_free.set_text(if hands_free { "Stop Dictating" } else { "Dictate Hands-Free (Press Right Option Twice)" });
        self.tray.set_show_menu_on_left_click(!hands_free);
        if let Some(button) = self.tray.ns_status_item().and_then(|i| i.button(MainThreadMarker::new()?)) {
            button.setImage(symbol(icon, &says, self.recording.is_some()).as_deref());
        }
        self.tray.set_tooltip(Some(&says)).ok(); // also fits the clickable area to the icon
    }
}

fn main() {
    let mut event_loop = EventLoopBuilder::<Msg>::with_user_event().build();
    event_loop.set_activation_policy(ActivationPolicy::Accessory); // no Dock icon
    event_loop.set_activate_ignoring_other_apps(false); // nor does it take the keyboard when it starts

    let to = event_loop.create_proxy();
    let (send, language) = (to.clone(), last_language());
    thread::spawn(move || watch_key(send));
    let (jobs, queue) = mpsc::channel();
    let send = to.clone();
    thread::spawn(move || recognize(queue, send, language));
    let send = to.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| drop(send.send_event(Msg::Menu(e.id.0))))));
    let send = to.clone();
    TrayIconEvent::set_event_handler(Some(move |e| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Down, .. } = e {
            send.send_event(Msg::Icon).ok();
        }
    }));

    let mut app = None;
    event_loop.run(move |event, _, flow| {
        match event {
            Event::NewEvents(StartCause::Init) => {
                let app = app.insert(App::new(to.clone(), jobs.clone(), language));
                if !may_type(false) || setup::microphone() != Microphone::Allowed {
                    app.set_up();
                }
            }
            Event::UserEvent(msg) => if let Some(app) = &mut app { app.handle(msg) },
            _ => {}
        }
        *flow = ControlFlow::Wait;
        if let Some(app) = &mut app {
            app.tick();
            app.look_at_permissions();
            // nothing tells when a permission is given
            let look = app.setup.as_ref().is_some_and(Setup::is_open).then(|| Instant::now() + Duration::from_secs(1));
            if let Some(due) = app.due.into_iter().chain(look).min() {
                *flow = ControlFlow::WaitUntil(due);
            }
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
    fn the_menu_and_macos_name_the_same_version() {
        assert!(include_str!("../Info.plist").contains(concat!("<string>", env!("CARGO_PKG_VERSION"), "</string>")));
    }

    #[test]
    fn presses_mean_what_they_should() {
        let start = Instant::now();
        // (down, up) in milliseconds; what the last one means
        let last = |presses: &[(u64, u64)]| {
            let (mut p, at) = (Presses::default(), |ms| start + Duration::from_millis(ms));
            presses.iter().map(|&(down, up)| { p.down = Some(at(down)); p.up(at(up)) }).last().unwrap()
        };
        assert_eq!(last(&[(0, 120)]), Some(Press::Tap));
        assert_eq!(last(&[(0, 2000)]), Some(Press::Hold));
        assert_eq!(last(&[(0, 120), (300, 420)]), Some(Press::SecondTap));
        assert_eq!(last(&[(0, 120), (900, 1000)]), Some(Press::Tap), "too long after the first");
        assert_eq!(last(&[(0, 120), (900, 1000), (1200, 1300)]), Some(Press::SecondTap));
        assert_eq!(last(&[(0, 120), (300, 2000)]), Some(Press::Hold), "a slip, then dictation");
        assert_eq!(last(&[(0, 2000), (2200, 2300)]), Some(Press::Tap), "dictation, then a slip");
        assert_eq!(last(&[(0, 120), (300, 420), (600, 700)]), Some(Press::Tap), "the third starts over");
        // with another key meanwhile it means nothing
        assert_eq!(Presses::default().up(start), None);
    }

    #[test]
    fn the_bubble_tells_typed_words_from_guesses() {
        let mut t = Typist::default();
        let open = |s: &str| vec![Event::Partial { open: words(s), tail: vec![] }];
        t.take(open("Move it"));
        assert_eq!(t.view(), (String::new(), "Move it".into()));
        t.take(open("Move it to next to"));
        t.take(open("Move it to next Tuesday"));
        assert_eq!(t.view(), ("Move it to".into(), " next Tuesday".into()));
        // typed is typed, whatever the recognizer thinks of it now
        t.take(vec![Event::Commit(words("Moved it to next Tuesday.")), open("").remove(0)]);
        assert_eq!(t.view(), ("Move it to next Tuesday.".into(), String::new()));
    }

    #[test]
    fn neither_skips_nor_repeats_when_words_come_and_go() {
        let a = "Okay, so I was thinking about the";
        assert_eq!(typed(&[a, a, "=So I was thinking about the trip."]).concat(), "Okay, so I was thinking about the trip.");
        let a = "I was thinking about the trip next";
        assert_eq!(typed(&[a, a, "=So I was thinking about the trip next month."]).concat(), "I was thinking about the trip next month.");
        // a sentence that becomes final when much of the next one is already typed
        let next = (0..40).map(|i| format!("word{i}")).collect::<Vec<_>>().join(" ");
        let (open, mut t) = (|s: &str| Event::Partial { open: words(s), tail: vec![] }, Typist::default());
        let mut all = t.take(vec![open(&format!("One two. {next}"))]) + &t.take(vec![open(&format!("One two. {next}"))]);
        all += &t.take(vec![Event::Commit(words("One two.")), open(&next)]);
        assert_eq!(all + &t.take(vec![Event::Commit(words(&next)), open("")]), format!("One two. {next}"));
        // a word added among the last ones typed
        let (a, b) = ("Or find option to directly", "Or find an option to directly add other languages");
        assert_eq!(typed(&[a, a, b, b, "=Or find an option to directly add other languages."]).concat(), "Or find option to directly add other languages.");
        // or one of them dropped
        let (a, b) = ("I want to to go there now", "I want to go there now and stay");
        assert_eq!(typed(&[a, a, b, b, "=I want to go there now and stay."]).concat(), "I want to to go there now and stay.");
        let a = "the design teams still need a";
        assert_eq!(typed(&[a, a, "=The design team still needs a break."]).concat(), "the design teams still needs a break.");
    }

    #[test]
    fn hears_speech_at_microphone_rates() {
        let models = load(languages::all().next().unwrap()).unwrap();
        let speech = |rate: u32| -> Vec<f32> {
            let wav = std::env::temp_dir().join(format!("dictate-test-{rate}.wav"));
            assert!(Command::new("say").arg(format!("--data-format=LEF32@{rate}")).arg("-o").arg(&wav)
                .arg("The quick brown fox jumps over the lazy dog, and then it sleeps in the sun.").status().unwrap().success());
            let bytes = fs::read(&wav).unwrap();
            let data = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
            bytes[data..].chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect()
        };
        for rate in [48_000, 44_100, 16_000] {
            let pcm = speech(rate);
            let mut d = Dictation::new(&models, "en", rate, "");
            let live: String = pcm.chunks(512).map(|c| d.hear(c)).collect();
            assert!(live.split(' ').count() >= 10, "typed while speaking: {live:?}");
            let all = live + &d.finish();
            let (heard, said) = (all.split_whitespace().map(plain), "the quick brown fox jumps over the lazy dog and then it sleeps in the sun".split(' '));
            assert_eq!(heard.clone().count(), said.clone().count(), "{all:?}");
            assert!(heard.zip(said).filter(|(h, s)| h != s).count() <= 1, "more than one word misheard: {all:?}");
        }
        // stopped in the middle of a sentence: no "..." after it
        let mut d = Dictation::new(&models, "en", 48_000, "");
        let cut = d.hear(&speech(48_000)[..90_000]) + &d.finish();
        assert!(cut.starts_with("The quick") || cut.starts_with("A quick"), "{cut:?}");
        assert!(!cut.contains(".."), "{cut:?}");
        // silence, or nothing at all, types nothing
        let mut d = Dictation::new(&models, "en", 48_000, "");
        assert_eq!(d.hear(&[0.0; 96_000]) + &d.finish(), "");
        assert_eq!(Dictation::new(&models, "en", 48_000, "").finish(), "");
    }
}
