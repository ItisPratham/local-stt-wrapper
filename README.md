# Dictate

Dictation for macOS that lives in the menu bar. Hold Right Option, talk, let go, and the text is typed wherever your cursor is.

Speech recognition runs on your Mac with [tinyasr](https://github.com/dkaraush/tinyasr). Dictate has no networking code, so your audio never leaves the machine.

It's one Rust file. The app is about 40 MB, almost all of it the speech model, and uses around 70 MB of memory when idle.

## Build

You need Rust 1.92 or newer and the Xcode command line tools. This repo uses SHA-256 commit hashes, so very old versions of Git (before 2.29) can't clone it. I've only run it on an Apple Silicon Mac (M1, macOS 27).

Dictate expects tinyasr in a folder next to it. The full tinyasr repo is about 2 GB because it holds models for 75 languages, so this fetches only the two files Dictate uses:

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

`bundle.sh` signs the app with the first code signing certificate in your keychain. If you don't have one it signs ad hoc, which works, but macOS will forget the Accessibility permission every time you rebuild.

## Permissions

macOS asks for two, and Dictate needs both:

- Accessibility, to notice the key and type the text. The icon shows 🔒 until you turn Dictate on in System Settings > Privacy & Security > Accessibility.
- Microphone, the first time you record. That first recording may come out empty.

Accessibility lets an app see every key press. Dictate looks at Right Option, and at whether some other key went down while you were holding it. It doesn't store or log any of them.

## Use

Hold Right Option (⌥) for as long as you're talking. You can also left-click the icon to start and click again to stop, which is easier for long dictation. Right-click it to quit.

| Icon | Meaning |
| --- | --- |
| 🎙 | Ready |
| 🔴 | Recording |
| ⏳ | Transcribing |
| 🔒 | Accessibility is off, so the key doesn't work |
| 📋 | Not allowed to type, so the text is on the clipboard |
| ⚠️ | Couldn't open the microphone |

A press shorter than 0.3 seconds is ignored. If you press another key while holding Right Option, the recording is thrown away, so typing special characters still works.

To start Dictate at login, add it in System Settings > General > Login Items.

## Change the key or language

Both are constants at the top of [src/main.rs](src/main.rs). Run `./bundle.sh` again after editing, then quit and reopen the app.

`KEY` has to be a modifier key. For anything other than an Option key, also change the `CGEventFlagAlternate` check in `watch_key`. I'd avoid Control: pressing it twice can open Apple's own Dictation, which is how the first version of this went wrong.

`LANG` can be `en`, `ru` or `uk` with the included model. For other languages, get the right model from tinyasr's `models/` folder, then change `LANG` and `MODEL` in `main.rs` and the file name in `bundle.sh`.

## Known limits

- Text appears after you let go, not while you speak.
- Spoken times can come out wrong. In testing, "half past seven" was typed as "1:30".
- Nothing stops a recording you started by clicking and forgot about. It uses about 11 MB of memory a minute.
- It never types line breaks, because Enter sends the message in most chat apps.

## If it doesn't work

- The icon stays 🔒 with Accessibility on: turn Dictate off and on again in that list.
- The icon doesn't turn 🔴 on a Logitech multi-device keyboard such as the K380: it may be in Windows mode. Hold fn+O for three seconds to switch to the Mac layout.
- A prompt about sending your voice to Apple comes from Apple's Dictation, not this app. You can turn its shortcut off in System Settings > Keyboard > Dictation.

## Test

```bash
cargo test --release
```

The test has the macOS `say` command speak a sentence, then checks that it's transcribed correctly and that silence produces no text. It doesn't cover the key or typing into other apps.

## How it works

One thread watches the key and sends messages to the main thread, which owns the menu bar icon and the microphone. The microphone is only open while you record. When you stop, a worker thread resamples the audio to 16 kHz, transcribes it and sends the text as keyboard events, so your clipboard is left alone unless typing isn't allowed.

## License

Dictate is under the [MIT License](LICENSE). tinyasr and its models are under the Apache License 2.0, and the speech detector is [Silero VAD](https://github.com/snakers4/silero-vad) (MIT).
