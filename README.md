<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
  <img src="assets/logo.svg" alt="Tuuwa" width="360">
</picture>

**Live transcription, speaker identification and translation, entirely on your computer.**

[Install](#install) · [Use](#use) · [How it works](#how-it-works) · [Models](#models) · [Development](#development)

</div>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/dark-conversation.png">
  <img src="docs/images/light-conversation.png" alt="A conversation in Japanese, English, German and Spanish, with English subtitles and a color for each speaker">
</picture>

Tuuwa is an interpreter for anything you can hear. It listens to an application, a
microphone or everything playing on a device, writes down what is said, tells the
speakers apart, and subtitles every sentence in your language.

## Features

- **Live:** text appears while people are still speaking, together with a translation.
- **Any source:** follow a single app, such as a call or a browser tab, a microphone,
  or a whole output device.
- **Your side, too:** include your microphone to have both sides of a call in the
  transcript.
- **Speakers:** up to eight voices are told apart automatically. Click on a name to
  change it. Giving two speakers the same name merges them.
- **Multilingual:** the language is detected for every sentence, so a conversation can
  switch between languages freely.
- **Translation with context:** sentences are translated together with what was said
  before. This matters for languages such as Japanese, which leave out whatever is
  clear from context.
- **Honest about doubts:** short remarks that could be meant differently are marked,
  together with the other meaning.
- **Floating captions:** the latest sentences stay above all other windows, even in
  fullscreen. On Linux, clicks go through to whatever is below.
- **History:** conversations are saved as they happen. Search, reopen, export or delete
  them at any time.
- **Private:** no audio or text leaves your computer. The network is only used to
  download models and to look for updates. Audio is never saved, and saving transcripts can be turned
  off. If the app you follow stops playing, Tuuwa waits for it
  and never switches to your microphone.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/dark-sources.png">
  <img src="docs/images/light-sources.png" alt="The list of sources, grouped into applications, microphones and output devices">
</picture>

## Install

You need:

- One of these systems:
  - Linux on x86-64 with PipeWire, as recent as Ubuntu 24.04, Fedora 40 or Debian 13
  - Windows 11, or Windows 10 version 2004 and later, on x86-64
  - macOS 14.4 or later on a Mac with an Apple chip
- On Linux and Windows, a GPU with Vulkan support. The best models need about 7 GB of its
  memory, the light ones about 3 GB. With less, parts of them run on the CPU, which may
  not keep up with live speech. Without such a GPU, text appears many seconds late.
- On Macs, the light models are recommended unless you have a Pro, Max or Ultra chip and
  24 GB of memory
- On Linux and Windows, a processor with AVX2, which most have since about 2015
- 3 to 6 GB of disk space for the models

When there is a new version, Tuuwa offers to update itself. On macOS, it only tells you
about it. This can be turned off in the settings.

### Linux

Download `Tuuwa-x86_64.AppImage` from the
[latest release](https://github.com/renarin-kholin/tuuwa/releases/latest), make it
executable and start it:

```sh
chmod +x Tuuwa-x86_64.AppImage
./Tuuwa-x86_64.AppImage
```

It adds itself to the application menu, unless you turn that off in the settings.

### Windows

Download `Tuuwa-x86_64-setup.exe` from the
[latest release](https://github.com/renarin-kholin/tuuwa/releases/latest) and open it. It
installs Tuuwa for your user only and needs no administrator. Windows may warn that the
publisher is unknown, because the installer is not signed. To continue, choose
**More info** and **Run anyway**.

### macOS

Download `Tuuwa-arm64.dmg` from the
[latest release](https://github.com/renarin-kholin/tuuwa/releases/latest), open it and drag
Tuuwa to the applications. The app is not signed by a registered developer, so macOS
refuses to open it at first. To allow it, try to open it once, then go to **System
Settings**, **Privacy & Security** and choose **Open Anyway**.

macOS asks for permission when Tuuwa listens to an app or the microphone for the first
time. After an update, it may ask again.

### Check a download

To check that a file was built from this repository, use the GitHub CLI:

```sh
gh attestation verify Tuuwa-x86_64.AppImage --repo renarin-kholin/tuuwa
```

### Build from source

This needs [Rust](https://rustup.rs), `cmake`, `clang`, `pkg-config`, `glslc`, and the
development files for PipeWire, Vulkan and xkbcommon. On Windows, it needs Visual Studio
with C++, [LLVM](https://llvm.org) and the [Vulkan SDK](https://vulkan.lunarg.com), version
1.4.363. On macOS, it needs Xcode and `cmake`.

```sh
git clone https://github.com/renarin-kholin/tuuwa.git
cd tuuwa
cargo run --release
```

`rustup` installs the right toolchain by itself. The first build compiles several
native libraries and takes a few minutes.

## Use

1. On the first start, choose your language and the models, and let Tuuwa download them.
2. Say what you want to follow: a call, a video, or people nearby.
3. Choose the app or microphone. Apps are listed while they play sound.
4. For calls, add your microphone. Wear headphones, so that it does not pick up the
   others. Tuuwa ignores most of such an echo, but not all of it.
5. Press **Start listening**.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/dark-guide.png">
  <img src="docs/images/light-guide.png" alt="The start screen, with a choice of what to follow, the apps playing sound, a microphone and the languages">
</picture>

If only one language is spoken, choosing it under **Spoken** makes recognition faster
and more reliable.

**Captions** shows the latest sentences above all other windows. Drag them by the handle
to move them anywhere on the screen. The buttons next to it change the text size and
close them.

![Floating captions with the names of the speakers](docs/images/captions.png)

The button at the top left lists earlier conversations. Drag its edge to change its
width. Conversations are stored in
`~/.local/share/tuuwa/conversations`, or `%APPDATA%\tuuwa\conversations` on Windows and
`~/Library/Application Support/tuuwa/conversations` on macOS, in files that only you can
read. **New** starts a new conversation and keeps the last one.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/dark-history.png">
  <img src="docs/images/light-history.png" alt="The list of saved conversations next to one of them">
</picture>

On a Mac, use <kbd>Cmd</kbd> instead of <kbd>Ctrl</kbd>.

| Shortcut                                          | Action                       |
| ------------------------------------------------- | ---------------------------- |
| <kbd>Ctrl</kbd> <kbd>B</kbd>                      | Show earlier conversations   |
| <kbd>Ctrl</kbd> <kbd>F</kbd>                      | Search them                  |
| <kbd>Ctrl</kbd> <kbd>N</kbd>                      | Start a new conversation     |
| <kbd>Ctrl</kbd> <kbd>Shift</kbd> <kbd>C</kbd>     | Show or hide captions        |
| <kbd>Ctrl</kbd> <kbd>,</kbd>                      | Open the settings            |
| <kbd>Esc</kbd>                                    | Go back                      |

**Settings** has the choice of [models](#models), the appearance, text sizes and more.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/dark-settings.png">
  <img src="docs/images/light-settings.png" alt="The settings, with a list of models to choose from">
</picture>

Models are stored in `~/.local/share/tuuwa/models`, or `%LOCALAPPDATA%\tuuwa\models` on
Windows and `~/Library/Application Support/tuuwa/models` on macOS. Set `TUUWA_MODELS_DIR`
to keep them elsewhere.

### Limitations

- Translations can be wrong, in particular about who is meant when a sentence does not
  say. Do not rely on them where mistakes have consequences.
- The marks for doubtful translations only cover short remarks. A translation without
  one can still be wrong.
- Someone new is "Unknown" until they have spoken for about two seconds in total.
- Switching languages between sentences works, but if it happens without any pause, one
  of the sentences may be missing. Languages mixed within a sentence are often misheard.
- On Linux, captions need a desktop with the `wlr-layer-shell` protocol, such as KDE
  Plasma, Sway or Hyprland, to stay above fullscreen windows. Elsewhere, for example on
  GNOME, they are an ordinary popup window.
- On Windows and macOS, clicks do not go through the captions to what is below. On
  Windows 10, a faint frame surrounds them.
- Bosnian, Faroese, Hausa, Lingala, Maori, Occitan, Shona and Yoruba are transcribed
  but not translated.

## How it works

```mermaid
flowchart LR
    source([App, microphone<br>or output]) --> audio
    audio[audio<br>PipeWire, WASAPI<br>or Core Audio] --> speech[speech<br>Silero, Whisper]
    speech -- audio --> speakers[speakers<br>Nemotron]
    speakers -- who spoke when --> speech
    speech --> transcript[ui<br>transcript]
    transcript -- sentence and context --> translation[translation<br>Hy-MT3 or PLaMo]
    translation --> transcript
```

Each box is a thread that owns its own resources.

While someone speaks, the current sentence is transcribed again about four times a
second as a draft. It is final once two drafts agree on it and speech has moved on, or
when the speaker pauses. Every sentence is then translated together with the 8 to 15
sentences before it. A short remark is translated once more without them. If the result
is entirely different, the remark is marked as doubtful.

Who is speaking is determined from the continuous audio, not from single sentences. That
takes about a second longer, so the speaker of a sentence may be corrected shortly after
it appears.

The translation model runs in a separate `llama-server` process that only Tuuwa can
access and that ends with it. It is downloaded from the
[llama.cpp releases](https://github.com/ggml-org/llama.cpp/releases) together with the
models. Linking llama.cpp is not possible, as it clashes with whisper.cpp.

## Models

The recommended models are used unless you choose others in the settings. Switching
works during a conversation.

| Purpose             | Model                                                                             | Download | License       |
| ------------------- | --------------------------------------------------------------------------------- | -------- | ------------- |
| Speech recognition  | [Whisper large-v3-turbo](https://huggingface.co/ggerganov/whisper.cpp) (recommended) | 574 MB   | MIT           |
|                     | Whisper large-v3                                                                  | 1.1 GB   | MIT           |
|                     | Whisper small                                                                     | 190 MB   | MIT           |
| Translation         | [Hy-MT3 7B](https://huggingface.co/tencent/Hy-MT3-7B-GGUF) (recommended)          | 5.1 GB   | Apache 2.0    |
|                     | [PLaMo 3 Translate 8B](https://huggingface.co/pfnet/plamo-3-translate-8b-GGUF)    | 5.3 GB   | [PLaMo][plamo] |
|                     | [PLaMo 3 Translate 2B](https://huggingface.co/pfnet/plamo-3-translate-2b-GGUF)    | 1.8 GB   | [PLaMo][plamo] |
|                     | [Hy-MT3 1.8B](https://huggingface.co/tencent/Hy-MT3-1.8B-GGUF)                    | 1.3 GB   | Apache 2.0    |
| Speaker recognition | [Nemotron 3 Diarization](https://huggingface.co/nvidia/Nemotron-3-Diarization)    | 68 MB    | OpenMDW 1.1   |
| Voice activity      | [Silero VAD](https://github.com/snakers4/silero-vad)                              | 1 MB     | MIT           |

The PLaMo models are made for Japanese and translate to 53 languages, the others to about
100. They are free for personal use, but companies need to register with the developer.

[plamo]: https://plamo.preferredai.jp/info/plamo-community-license-en

## Development

```sh
cargo test --release
cargo clippy --release --all-targets

# Judge latency and accuracy with a 16 kHz WAV file, translating to German
cargo run --release --example transcribe -- conversation.wav de

# List audio sources, or check that one can be captured
cargo run --release --example capture

# Render the interface to image files, which is how the screenshots above are made
TUUWA_SCREENSHOTS=/some/directory cargo test --release screenshots -- --ignored
```

### Releases

Commit messages follow [Conventional Commits](https://www.conventionalcommits.org). From
them, a pull request with the next version and the changelog is kept up to date. Merging
it builds the packages and publishes the release. To build them yourself, run
`packaging/appimage.sh` on Linux, `packaging/macos.sh` on macOS, or `packaging/windows.ps1`
on Windows, which also needs [Inno Setup](https://jrsoftware.org/isinfo.php).

The interface is built with [GPUI](https://github.com/zed-industries/gpui) and
[GPUI Kit](https://github.com/longbridge/gpui-kit), with icons from
[Lucide](https://lucide.dev).

## License

Tuuwa is available under the [MIT License](LICENSE). The models it downloads have their
own licenses, listed [above](#models).
