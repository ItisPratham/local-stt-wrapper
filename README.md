<div align="center">

<img src="docs/icon.png" width="128" alt="">

# Dictate

**Hold a key and talk. The words land wherever your cursor is.**

[![Release](https://img.shields.io/github/v/release/ItisPratham/local-stt-wrapper?color=5a5ef0)](https://github.com/ItisPratham/local-stt-wrapper/releases/latest) ![macOS 13 or later, Apple Silicon](https://img.shields.io/badge/macOS_13+-Apple_Silicon-5a5ef0?logo=apple) ![Speech recognition runs on your Mac](https://img.shields.io/badge/runs-on_your_Mac-5a5ef0) [![MIT License](https://img.shields.io/badge/license-MIT-5a5ef0)](LICENSE)

[Download](https://github.com/ItisPratham/local-stt-wrapper/releases/latest) · [Install](#install) · [Use](#use) · [Languages](#languages) · [How it works](#how-it-works)

<img src="docs/demo.gif" width="800" alt="Holding Right Option types a chat message while it is being spoken. Then two quick presses start hands-free dictation into a note, until one more press stops it. A bubble at the bottom of the screen shows the typed words in white and the guesses in grey.">

<sub>The words, their timing and the bubble come from the app. The speaker is a Mac voice, and the windows are drawn.</sub>

</div>

Dictate is a small macOS menu bar app. Hold Right Option and talk, and it types while you're still speaking. A bubble at the bottom of the screen shows what it hears.

Speech recognition runs on your Mac with [tinyasr](https://github.com/dkaraush/tinyasr), so your audio never leaves the machine. English, Russian and Ukrainian come with the app, and you can add 70 more languages from its menu. Those downloads are the only time Dictate goes online.

The app is about 40 MB, almost all of it the speech model, and uses around 70 MB of memory when idle.

## Install

You need an Apple Silicon Mac on macOS 13 or later, though I've only run it on macOS 27.

With [Homebrew](https://brew.sh):

```bash
brew install --cask itispratham/tap/dictate
```

Then open Dictate and give it the two [permissions](#permissions) it asks for. `brew upgrade` gets you new versions. If Dictate is already in your Applications folder, quit it and add `--force`. I don't pay for an Apple developer account, so Apple hasn't checked the app, and macOS would normally refuse to open it. The Homebrew install removes the mark that makes macOS check.

Without Homebrew:

1. Download the `.dmg` from the [latest release](https://github.com/ItisPratham/local-stt-wrapper/releases/latest), open it, and drag Dictate into Applications.
2. Open Dictate. macOS will refuse, because Apple hasn't checked the app. Close the message.
3. Within an hour, go to System Settings > Privacy & Security, scroll down to Security, click Open Anyway and enter your password. Each new version needs this once.
4. A small window opens for the two [permissions](#permissions) Dictate needs. Click Turn On and Allow there. Each gets a green tick once macOS says yes.

If you'd rather use Terminal, this command replaces steps 2 and 3. It removes the mark macOS puts on downloads, so macOS no longer checks this app before opening it:

```bash
xattr -dr com.apple.quarantine /Applications/Dictate.app
```

Updates keep the permissions, except the one from 0.5.0 or older. After that one macOS forgets Accessibility, even though the switch still looks on. Remove Dictate from the list with the minus button, then click Turn On in the window.

## Build

You need Rust 1.92 or newer and the Xcode command line tools. This repo uses SHA-256 commit hashes, so very old versions of Git (before 2.29) can't clone it. I've only run it on an Apple Silicon Mac (M1, macOS 27).

Dictate expects tinyasr in a folder next to it. The full tinyasr repo is about 2 GB because it holds models for 75 languages, so this fetches only the two files that go into the app:

```bash
git clone https://github.com/ItisPratham/local-stt-wrapper.git dictate
git clone --depth 1 --filter=blob:none --no-checkout https://github.com/dkaraush/tinyasr.git
cd tinyasr
git sparse-checkout set --no-cone '/*' '!/models/' '!/benchmark.*' '/models/en-ru-uk.tzf.gz' '/models/silero_vad.onnx.gz'
git checkout
gunzip -k models/*.gz
```

Then build the app and open it:

```bash
cd ../dictate
./bundle.sh
open Dictate.app
```

This was built against tinyasr commit `c2e03f2`. If a later version breaks the build, that's the one to go back to.

`bundle.sh` signs the app with the first valid code signing certificate in your keychain. If you don't have one it signs ad hoc, which works, but macOS will forget the Accessibility permission every time you rebuild.

To make the `.dmg`, run `./dmg.sh`. It signs with a certificate I made for releases, which is how macOS knows that an update is still the same app. You don't have that one, so use `SIGN=- ./dmg.sh` to sign ad hoc.

## Permissions

Dictate needs two, and its setup window opens whenever one is missing:

- Accessibility, to notice the key and type the text. The switch is in System Settings > Privacy & Security > Accessibility.
- Microphone, to hear you. If you said no the first time, the window takes you to the setting.

If you closed the window, click the crossed-out microphone in the menu bar and choose Finish Setup.

Accessibility lets an app see every key press. Dictate looks at Right Option, and at whether some other key went down while you were holding it. It doesn't store or log any of them.

## Use

Hold Right Option (⌥) for as long as you're talking. Words appear a little under a second after you say them, and the last few when you let go.

For long dictation, press Right Option twice quickly and let go. Dictate keeps listening until you press the key once more. You can also start hands-free mode from the menu, and stop it with the bubble's stop button or a click on the icon.

While you talk, the bubble shows the newest words. Grey words are guesses that can still change, and the rest are typed, so you can see a misheard word coming. It shows up on the screen you're typing on and goes away when the last words are typed. It never takes the keyboard from the app you're in, and clicks go through it, except on the stop button it has in hands-free mode. Turn off Show Bubble in the menu if you don't want it, for example while sharing your screen.

Click the icon for the menu. Its first line always says what's going on, and the version you have is near the bottom.

| Icon | Meaning |
| --- | --- |
| Microphone | Ready |
| Red microphone | Recording |
| Crossed-out microphone | A permission is missing. Choose Finish Setup in the menu |
| Arrow | Downloading a language |
| Warning triangle | Something went wrong, and the first line of the menu says what |

A single press shorter than 0.3 seconds is ignored. If you press another key while holding Right Option to talk, dictation stops, so typing special characters still works. Anything already typed stays. In hands-free mode, special characters don't stop it.

To start Dictate when you log in, turn on Open at Login in the menu. If macOS refuses, Dictate opens Login Items in System Settings, where you can add it with the plus button.

## Languages

Pick one under Language in the menu. To get a new one, open Add a Language there. Each download is 31 to 40 MB and often brings a few related languages with it: Hindi, for example, comes with Marathi and Urdu. Dictate switches to the new language when it's ready, and you can keep dictating in the old one until then.

The files come from tinyasr's GitHub, from a fixed version, and Dictate throws away anything that doesn't match the SHA-256 it expects. They're kept in `~/Library/Application Support/Dictate`. Delete one there to remove it.

## Names and words

Names and jargon are where speech recognition slips most. Choose Names and Words in the menu and list yours, one per line. In tests with six synthetic voices, listing them took names spelled correctly from 17 of 36 to 33 of 36.

## Change the key

The key is `KEY` at the top of [src/main.rs](src/main.rs). Run `./bundle.sh` again after editing, then quit and reopen the app.

It has to be a modifier key. For anything other than an Option key, also change the `CGEventFlagAlternate` check in `watch_key`. I'd avoid Control: pressing it twice can open Apple's own Dictation, which is how the first version of this went wrong.

## Known limits

- Dictate never goes back to correct a word it has typed, because deleting could eat your own text if the cursor had moved. It waits until two more words have been heard before typing one, and in my tests that was as accurate as waiting for the whole recording.
- Text follows the cursor. If you click somewhere else while talking, the rest is typed there.
- Spoken times can come out wrong. In testing, "half past seven" was typed as "1:30".
- Nothing stops a hands-free recording you forgot about. It will type whatever it hears.
- Japanese and Thai arrive a phrase at a time, because they don't put spaces between words. In my tests the Japanese model also dropped the first sentence of some recordings.
- You have to pick the language yourself. Dictate doesn't detect it.
- It never types line breaks, because Enter sends the message in most chat apps.

## If it doesn't work

- The microphone stays crossed out with Accessibility on: turn Dictate off and on again in that list.
- The icon doesn't turn red on a Logitech multi-device keyboard such as the K380: it may be in Windows mode. Hold fn+O for three seconds to switch to the Mac layout.
- Open at Login is refused: macOS remembers an older copy of Dictate that ran from another folder. Add Dictate yourself in System Settings > General > Login Items.
- A prompt about sending your voice to Apple comes from Apple's Dictation, not this app. You can turn its shortcut off in System Settings > Keyboard > Dictation.

## Test

```bash
cargo test --release
```

The macOS `say` command speaks a sentence at three sample rates, and the tests check that most of it is typed before the end and that silence types nothing. They also check that no word is skipped or repeated when the recognizer changes its mind, that the bubble shows what was really typed, that single, double and long presses are told apart, and that a download with the wrong checksum is thrown away. They don't cover the key, the menu, the setup window or typing into other apps.

## How it works

One thread watches the key and tells the main thread, which owns the menu bar icon and opens the microphone only while you record. The audio goes to a third thread, which resamples it to 16 kHz and feeds it to tinyasr's live mode.

tinyasr reports its best guess at the current sentence about three times a second, and the newest words often change. `Typist` in `main.rs` types a word once it has come back the same twice and has two more after it, or once tinyasr marks the sentence as final. When a second look adds or drops a word, it finds its place again by lining up the words on both sides. Text goes out as keyboard events, so your clipboard is left alone unless typing isn't allowed.

The setup window is in `src/setup.rs`. macOS doesn't tell an app when a permission is given, so it looks once a second while it's open.

The bubble is in `src/bubble.rs`. It's a panel that can't become the active window, and its stop button is a second, tiny one on top, because macOS lets clicks through a whole window or not at all.

The languages, their files and checksums are in `src/languages.rs`. They match tinyasr commit `c2e03f2`, so languages added there later need a new entry here.

## License

Dictate is under the [MIT License](LICENSE). tinyasr and its models are under the Apache License 2.0, and the speech detector is [Silero VAD](https://github.com/snakers4/silero-vad) (MIT).
