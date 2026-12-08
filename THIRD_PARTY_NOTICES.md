# Third-party notices

## GPUI 0.2.2

Transcripter uses the official [GPUI](https://gpui.rs/) source under Apache-2.0. The release is vendored in `vendor/gpui` with two compatibility changes: a Rust UTF-16 terminator scan replaces the unresolved Windows `u_strlen` import, and two float literals are explicitly typed for Rust 1.99. Neither change alters application behavior.

- Original package: <https://crates.io/crates/gpui/0.2.2>
- Vendored source: [`vendor/gpui`](vendor/gpui)
- License text: [`licenses/GPUI-APACHE-2.0.txt`](licenses/GPUI-APACHE-2.0.txt)

## Offline English transcription

Release builds contain `whisper-rs` 0.16.0 and its bundled whisper.cpp engine for CPU speech recognition. They also embed the quantized Base English model `ggml-base.en-q5_1.bin` from the [official whisper.cpp model repository](https://huggingface.co/ggerganov/whisper.cpp), whose repository metadata declares the MIT license.

- Model: <https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base.en-q5_1.bin>
- Model SHA-256: `4baf70dd0d7c4247ba2b81fafd9c01005ac77c2f9ef064e00dcf195d0e2fdd2f`
- `whisper-rs` license: [`licenses/WHISPER-RS-UNLICENSE.txt`](licenses/WHISPER-RS-UNLICENSE.txt)
- whisper.cpp license: [`licenses/WHISPER-CPP-MIT.txt`](licenses/WHISPER-CPP-MIT.txt)

Linux `.run` packages also carry `libstdc++.so.6` and `libgcc_s.so.1` so users do not install a C++ runtime separately. These GCC runtime libraries are distributed under GPL-3.0 with the GCC Runtime Library Exception.

- GPL-3.0 text: [`licenses/GPL-3.0.txt`](licenses/GPL-3.0.txt)
- GCC Runtime Library Exception: [`licenses/GCC-RUNTIME-LIBRARY-EXCEPTION.txt`](licenses/GCC-RUNTIME-LIBRARY-EXCEPTION.txt)

The optional Linux Vulkan GPU package also carries the Khronos Vulkan loader under Apache-2.0; graphics drivers remain supplied by the operating system.

- Vulkan loader license: [`licenses/VULKAN-LOADER-APACHE-2.0.txt`](licenses/VULKAN-LOADER-APACHE-2.0.txt)

## FFmpeg 8.0.1

Transcripter release executables contain separate `ffmpeg` and `ffprobe` helper programs from the [FFmpeg project](https://ffmpeg.org/). They are built without GPL or nonfree components and are used under LGPL-2.1-or-later.

- Exact source: <https://ffmpeg.org/releases/ffmpeg-8.0.1.tar.xz>
- SHA-256: `05ee0b03119b45c0bdb4df654b96802e909e0a752f72e4fe3794f487229e5a41`
- Reproducible configuration: [`scripts/build-ffmpeg.sh`](scripts/build-ffmpeg.sh)
- License text: [`licenses/FFmpeg-LGPL-2.1.txt`](licenses/FFmpeg-LGPL-2.1.txt)

Tagged GitHub Releases attach the exact FFmpeg source archive next to the application executables. Run `transcripter licenses` to print this notice and the complete license from a release executable.

FFmpeg remains a separate program. Transcripter writes the embedded helper bytes into a user-private cache, verifies their SHA-256 digest, and invokes them as child processes.
