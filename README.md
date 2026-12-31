# Tuuwa

Tuuwa follows a conversation for you. It listens to an application, a microphone
or everything playing on a device, writes down what is said, tells the speakers
apart, and subtitles every sentence in your language. Everything runs on your
computer. The network is only used once, to download the models.

## Requirements

- Linux with PipeWire
- A GPU with Vulkan support. Without one, recognition falls back to the CPU and
  will not keep up with live speech.
- About 1.3 GB of disk space for the models and 1 GB of memory

To build it, you also need `cmake`, `clang`, `pkg-config`, `glslc`, and the
development files for PipeWire and Vulkan. The Rust toolchain is pinned in
`rust-toolchain.toml`.

## Running

```sh
cargo run --release
```

The first build compiles several native libraries and takes a few minutes. On the
first start, the application offers to download its models to
`~/.local/share/tuuwa/models`. Set `TUUWA_MODELS_DIR` to keep them elsewhere.

1. Choose what to listen to. Applications are listed while they play sound.
2. Choose the language to translate to.
3. Press Start.

Click on a speaker's name to change it. If only one language is spoken, choosing it
under "Spoken" makes recognition faster and more reliable.

## How it works

| Thread        | Module        | Job                                                         |
| ------------- | ------------- | ----------------------------------------------------------- |
| `audio`       | `audio`       | Captures 16 kHz mono audio from PipeWire                    |
| `speech`      | `speech`      | Finds speech, transcribes it, attributes it to speakers     |
| `translation` | `translation` | Translates finished sentences first, then the current draft |
| main          | `ui`          | Shows the `transcript`                                      |

While someone speaks, the current sentence is transcribed again about four times a
second as a draft. It is final once two drafts agree on it and speech has moved on,
or when the speaker pauses.

## Development

```sh
cargo test --release
cargo clippy --release --all-targets

# Judge latency and accuracy with a 16 kHz WAV file, translating to German
cargo run --release --example transcribe -- conversation.wav de

# List audio sources, or check that one can be captured
cargo run --release --example capture

# Render the interface to image files
TUUWA_SCREENSHOTS=/some/directory cargo test --release screenshots -- --ignored
```

## Models

| Purpose             | Model                                 | License         |
| ------------------- | ------------------------------------- | --------------- |
| Speech recognition  | Whisper large-v3-turbo, 5-bit         | MIT             |
| Voice activity      | Silero VAD                            | MIT             |
| Speaker recognition | 3D-Speaker CAM++                      | Apache 2.0      |
| Translation         | NLLB-200 distilled 600M, 8-bit        | CC BY-NC 4.0    |

The translation model may not be used commercially.
