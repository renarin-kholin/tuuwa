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
- **Private:** no audio or text leaves your computer. The network is only used to
  download the models once. If the app you follow stops playing, Tuuwa waits for it
  and never switches to your microphone.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/dark-sources.png">
  <img src="docs/images/light-sources.png" alt="The list of sources, grouped into applications, microphones and output devices">
</picture>

## Install

You need:

- Linux on x86-64 with PipeWire
- A GPU with Vulkan support and about 7 GB of free memory. With less, parts of the
  models run on the CPU, which may not keep up with live speech.
- About 6 GB of disk space for the models
- To build it: [Rust](https://rustup.rs), `cmake`, `clang`, `pkg-config`, `glslc`, and
  the development files for PipeWire and Vulkan

```sh
git clone https://github.com/renarin-kholin/tuuwa.git
cd tuuwa
cargo run --release
```

`rustup` installs the right toolchain by itself. The first build compiles several
native libraries and takes a few minutes.

## Use

1. On the first start, choose your language and what you want to follow, and let Tuuwa
   download its models.
2. Under **Listen to**, choose an app or device. Apps are listed while they play sound.
3. For calls, choose your microphone under **Your voice**. Use headphones, so that it
   does not pick up the others. Tuuwa ignores most of such an echo, but not all of it.
4. Press **Start**.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/dark-guide.png">
  <img src="docs/images/light-guide.png" alt="The guide for new users, with steps for calls, videos and people in the same room">
</picture>

If only one language is spoken, choosing it under **Spoken** makes recognition faster
and more reliable.

Models are stored in `~/.local/share/tuuwa/models`. Set `TUUWA_MODELS_DIR` to keep
them elsewhere.

### Limitations

- Translations can be wrong, in particular about who is meant when a sentence does not
  say. Do not rely on them where mistakes have consequences.
- The marks for doubtful translations only cover short remarks. A translation without
  one can still be wrong.
- Someone new is "Unknown" until they have spoken for about two seconds in total.
- Switching languages between sentences works, but if it happens without any pause, one
  of the sentences may be missing. Languages mixed within a sentence are often misheard.
- Bosnian, Faroese, Hausa, Lingala, Maori, Occitan, Shona and Yoruba are transcribed
  but not translated.

## How it works

```mermaid
flowchart LR
    source([App, microphone<br>or output]) --> audio
    audio[audio<br>PipeWire] --> speech[speech<br>Silero, Whisper]
    speech -- audio --> speakers[speakers<br>Nemotron]
    speakers -- who spoke when --> speech
    speech --> transcript[ui<br>transcript]
    transcript -- sentence and context --> translation[translation<br>Hy-MT3]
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

| Purpose             | Model                                                                                             | License    |
| ------------------- | ------------------------------------------------------------------------------------------------- | ---------- |
| Speech recognition  | [Whisper large-v3-turbo](https://huggingface.co/ggerganov/whisper.cpp), 5-bit                      | MIT        |
| Translation         | [Hy-MT3 7B](https://huggingface.co/tencent/Hy-MT3-7B-GGUF), 4-bit                                  | Apache 2.0 |
| Speaker recognition | [Nemotron 3 Diarization](https://huggingface.co/nvidia/Nemotron-3-Diarization), 8-bit              | OpenMDW 1.1 |
| Voice activity      | [Silero VAD](https://github.com/snakers4/silero-vad)                                               | MIT        |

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

The interface is built with [GPUI](https://github.com/zed-industries/gpui) and
[GPUI Kit](https://github.com/longbridge/gpui-kit), with icons from
[Lucide](https://lucide.dev).

## License

Tuuwa is available under the [MIT License](LICENSE). The models it downloads have their
own licenses, listed [above](#models).
