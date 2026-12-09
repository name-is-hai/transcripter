# Transcripter

Transcripter is a Rust desktop application and CLI for inspecting, extracting, generating, and adding subtitle tracks in video files. The interface uses the official [`gpui`](https://crates.io/crates/gpui) crate documented at [gpui.rs](https://gpui.rs/). GPUI 0.2.2 is vendored with two compatibility-only changes for Windows startup and Rust 1.99; details and its Apache-2.0 license are in [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).

A release executable contains both interfaces:

- run it without arguments to open the GPUI desktop interface;
- pass `inspect`, `extract`, `generate`, `add`, `info`, or `licenses` to use the CLI.

The program never overwrites an existing output. Adding a subtitle copies the original video, audio, attachments, chapters, metadata, and subtitle streams into a new MKV without re-encoding them.

If an English subtitle track is missing, release builds transcribe the first audio track locally with the bundled quantized Base English Whisper model. No audio or text is uploaded. `extract --language English` automatically falls back to transcription, while `generate` always creates both an English SRT and a new `.subtitled.mkv`.

Supported release inputs include MKV/WebM, MP4/MOV/M4V, AVI, MPEG-TS/PS, FLV, ASF/WMV, and Ogg containers. Embedded text subtitles in SubRip, ASS, WebVTT, and MP4 timed-text formats can be extracted. New selectable subtitle tracks are written to a separate MKV because Matroska preserves the widest range of source video and audio codecs without re-encoding.

## Portable releases

Tagged releases contain one downloadable application package per platform:

| Platform | Release file | Usage |
| --- | --- | --- |
| Linux x86_64 CPU | `transcripter-v0.4.1-linux-x86_64.run` | `chmod +x FILE && ./FILE` |
| Linux x86_64 Vulkan GPU | `transcripter-v0.4.1-linux-x86_64-vulkan.run` | Requires a Vulkan-capable graphics driver |
| Linux ARM64 CPU | `transcripter-v0.4.1-linux-arm64.run` | `chmod +x FILE && ./FILE` |
| Windows x86_64 | `transcripter-v0.4.1-windows-x86_64.exe` | Open it normally or use it from PowerShell |
| Windows ARM64 | `transcripter-v0.4.1-windows-arm64.exe` | Open it normally or use it from PowerShell |
| macOS Intel | `transcripter-v0.4.1-macos-x86_64.tar.gz` | Metal GPU with automatic CPU fallback |
| macOS Apple Silicon | `transcripter-v0.4.1-macos-arm64.tar.gz` | Metal GPU with automatic CPU fallback |

Every release filename includes the Cargo package version. The executable also reports it through `--version` and `info`.

Release builds embed minimal `ffmpeg` and `ffprobe` helper programs plus the approximately 57 MB `ggml-base.en-q5_1` speech model. Users do not install Rust, FFmpeg, Whisper, models, or development libraries. The application extracts the media helpers into a private user cache and verifies their SHA-256 digest before execution; the speech model is read directly from the application.

The operating system still supplies its normal windowing, graphics-driver, and C runtime components. The Linux `.run` files carry the non-core GUI libraries linked by each native build. The Windows ARM64 application is native ARM64; its small x86_64 FFmpeg helpers run through Windows 11 on ARM's built-in x64 emulation and are smoke-tested on the ARM64 runner. macOS packages are ad-hoc signed; without Apple signing credentials, Gatekeeper may require using **Open** from the context menu on first launch.

macOS release packages use Metal and automatically fall back to CPU if GPU initialization fails. Linux offers a separate Vulkan package for AMD, Intel, and NVIDIA GPUs; the regular Linux package is CPU-only and works without Vulkan. Windows packages currently use CPU transcription for maximum portability. Run `transcripter info` to see the version, model, and compiled acceleration backend.

## Desktop interface during development

Development builds use `ffmpeg` and `ffprobe` from `PATH` unless the `bundled-media-tools` feature is enabled.

On Fedora, install the local build requirements with:

```bash
sudo dnf install \
  cmake \
  ffmpeg \
  gcc-c++ \
  libxcb-devel \
  libxkbcommon-devel \
  libxkbcommon-x11-devel
```

Run the GUI. Set the model path when testing transcription from a development build:

```bash
WHISPER_DONT_GENERATE_BINDINGS=1 \
TRANSCRIPTER_WHISPER_MODEL=/path/to/ggml-base.en-q5_1.bin \
  cargo run --features gui --bin transcripter
```

Tagged releases embed the model and do not use this environment variable. For a local Vulkan build, additionally install `vulkan-loader-devel` and `glslc`, then add `gpu-vulkan` to the feature list.

## CLI

Inspect the tracks in both episodes:

```bash
cargo run --bin transcripter -- inspect \
  "/home/liam/Downloads/Friends S1E1.mkv" \
  "/home/liam/Downloads/Friends S1E2.mkv"
```

Extract the track titled `English`. If it is missing in a release build, this command generates it from audio instead:

```bash
cargo run --bin transcripter -- extract \
  "/home/liam/Downloads/Friends S1E1.mkv" \
  "/home/liam/Downloads/Friends S1E2.mkv" \
  --language English \
  --output-dir "/home/liam/Downloads/subtitles"
```

This produces:

```text
/home/liam/Downloads/subtitles/Friends S1E1.en.srt
/home/liam/Downloads/subtitles/Friends S1E2.en.srt
```

Generate English subtitles from audio and attach them to new MKV files explicitly:

```bash
transcripter generate \
  "/path/to/episode1.mkv" \
  "/path/to/episode2.mkv" \
  --output-dir "/path/to/generated"
```

Each input produces an `.en.srt` and a `.subtitled.mkv`. A full episode can take several minutes; Metal or Vulkan packages accelerate inference when a compatible GPU is available.

Add an external SRT as a selectable track:

```bash
cargo run --bin transcripter -- add \
  "/home/liam/Downloads/Friends S1E1.mkv" \
  "/path/to/subtitle.srt" \
  --language eng \
  --title English
```

The default output is `Friends S1E1.subtitled.mkv`. Use `--output FILE` to choose another destination.

## Automated releases

The workflow in `.github/workflows/release.yml` builds Linux and Windows applications for x86_64 and ARM64, plus Intel and Apple Silicon macOS applications. It runs automatically for tags matching `v*` and can also be started manually from the Actions page.

Create a release with:

```bash
git tag v0.4.1
git push origin v0.4.1
```

A tag run creates the GitHub Release and uploads all platform packages, `SHA256SUMS`, notices, and the exact FFmpeg source archive required for license compliance. A manual run builds downloadable workflow artifacts but does not create a GitHub Release.

## Embedded FFmpeg

`scripts/build-ffmpeg.sh` builds FFmpeg 8.0.1 with the Matroska and SRT features used for subtitle remuxing, common audio decoders, and raw 16 kHz float PCM output for transcription. GPL and nonfree components are disabled.

## Offline transcription model

Release builds use `ggml-base.en-q5_1.bin` from the official whisper.cpp model repository. The release workflow downloads it once, verifies SHA-256 `4baf70dd0d7c4247ba2b81fafd9c01005ac77c2f9ef064e00dcf195d0e2fdd2f`, and embeds it into every architecture package. Inference runs locally through `whisper-rs` and whisper.cpp on CPU, Metal, or Vulkan depending on the selected package.

For long videos, Transcripter decodes the first audio track once, divides it into two-minute transcription windows with five-second overlap, and processes several CPU windows in parallel. Base-English DTW and token timestamps align each cue to the exact 16 kHz sample offset. Overlap cues are assigned by midpoint, deduplicated, sorted, and repaired so adjacent SRT time ranges do not collide. GPU builds process one window at a time because the GPU backend already parallelizes inference internally.

Audio decoding preserves the container timeline even when source packets are corrupt: asynchronous resampling inserts silence for missing timestamp ranges, trailing gaps are padded to the video duration, and Transcripter rejects decoded audio whose sample count differs from the video timeline by more than one second. This prevents dropped packets from shifting every later subtitle earlier.

Check the exact release version, model, and acceleration backend with:

```bash
transcripter info
```

See [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md). A release executable also prints its notices and complete license text:

```bash
transcripter licenses
```

## Tests

```bash
cargo test --lib --test cli
```

The integration test creates temporary MKV and MP4 inputs, verifies inspection and text-subtitle extraction, adds an SRT, confirms every original stream remains present, and checks that existing outputs and source videos are not changed.
