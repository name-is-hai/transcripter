pub mod cli;
#[cfg(feature = "gui-core")]
pub mod gui;
mod media;
mod media_tools;
mod transcription;

pub const THIRD_PARTY_NOTICE: &str = concat!(
    "Transcripter is distributed under the MIT License:\n\n",
    include_str!("../LICENSE"),
    "\nGPUI notice:\n",
    "Transcripter uses a minimally patched vendored copy of official GPUI 0.2.2 under Apache-2.0.\n",
    "Original package: https://crates.io/crates/gpui/0.2.2\n",
    "Patches: remove the Windows u_strlen import and explicitly type two float literals for Rust 1.99.\n\n",
    include_str!("../licenses/GPUI-APACHE-2.0.txt"),
    "\nOffline transcription notice:\n",
    "Release builds include whisper-rs 0.16.0 (Unlicense), whisper.cpp (MIT), and the MIT-licensed quantized Base English model.\n",
    "Model: https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base.en-q5_1.bin\n",
    "Model SHA-256: 4baf70dd0d7c4247ba2b81fafd9c01005ac77c2f9ef064e00dcf195d0e2fdd2f\n\n",
    include_str!("../licenses/WHISPER-RS-UNLICENSE.txt"),
    "\n",
    include_str!("../licenses/WHISPER-CPP-MIT.txt"),
    "\nOpenAI Whisper model license:\n",
    "Copyright (c) 2022 OpenAI\n\n",
    "Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the \\\"Software\\\"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:\n\n",
    "The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.\n\n",
    "THE SOFTWARE IS PROVIDED \\\"AS IS\\\", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.\n",
    "\nLinux package runtime notice:\n",
    "Linux .run packages include libstdc++ and libgcc under GPL-3.0 with the GCC Runtime Library Exception.\n\n",
    include_str!("../licenses/GPL-3.0.txt"),
    "\n",
    include_str!("../licenses/GCC-RUNTIME-LIBRARY-EXCEPTION.txt"),
    "\nOptional Linux Vulkan package notice:\n",
    "The Vulkan GPU package includes the Khronos Vulkan loader under Apache-2.0.\n\n",
    include_str!("../licenses/VULKAN-LOADER-APACHE-2.0.txt"),
    "\nFFmpeg notice:\n",
    "Transcripter release builds include FFmpeg 8.0.1, used as separate helper programs under LGPL-2.1-or-later.\n",
    "FFmpeg source: https://ffmpeg.org/releases/ffmpeg-8.0.1.tar.xz\n",
    "Source SHA-256: 05ee0b03119b45c0bdb4df654b96802e909e0a752f72e4fe3794f487229e5a41\n",
    "Build configuration: scripts/build-ffmpeg.sh\n",
    "FFmpeg project: https://ffmpeg.org/\n\n",
    include_str!("../licenses/FFmpeg-LGPL-2.1.txt")
);

use anyhow::{Context as _, Result, bail};
use cli::{Cli, Command};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub use media::{MediaInfo, SubtitleTrack};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Extraction {
    pub video: PathBuf,
    pub subtitle: PathBuf,
    pub stream_index: Option<usize>,
    pub track_title: String,
    pub generated: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GeneratedVideo {
    pub video: PathBuf,
    pub subtitle: PathBuf,
    pub output: PathBuf,
}

pub fn inspect_video(path: impl AsRef<Path>) -> Result<MediaInfo> {
    media::inspect(path.as_ref())
}

pub fn inspect_videos(paths: &[PathBuf]) -> Result<Vec<MediaInfo>> {
    paths
        .iter()
        .map(|path| media::inspect(path))
        .collect::<Result<Vec<_>>>()
}

pub fn extract_subtitles(
    videos: &[PathBuf],
    language: &str,
    output_dir: Option<&Path>,
) -> Result<Vec<Extraction>> {
    if videos.is_empty() {
        bail!("at least one video is required");
    }
    if let Some(directory) = output_dir
        && directory.exists()
        && !directory.is_dir()
    {
        bail!(
            "output directory is not a directory: {}",
            directory.display()
        );
    }

    enum JobSource {
        Embedded(SubtitleTrack),
        Generated,
    }

    struct Job {
        video: PathBuf,
        source: JobSource,
        output: PathBuf,
    }

    let mut jobs = Vec::with_capacity(videos.len());
    let mut destinations = HashSet::new();
    for video in videos {
        let info = media::inspect(video)?;
        let source = match media::select_subtitle(&info.subtitle_tracks, language) {
            Ok(track) => JobSource::Embedded(track.clone()),
            Err(_)
                if transcription::is_available()
                    && media::should_transcribe_english(&info.subtitle_tracks, language) =>
            {
                JobSource::Generated
            }
            Err(error) => return Err(error),
        };
        let output = media::default_extract_path(video, language, output_dir);
        if output.exists() {
            bail!(
                "refusing to replace existing subtitle: {}",
                output.display()
            );
        }
        if !destinations.insert(output.clone()) {
            bail!(
                "more than one input would produce the same subtitle: {}",
                output.display()
            );
        }
        jobs.push(Job {
            video: video.clone(),
            source,
            output,
        });
    }

    if jobs
        .iter()
        .any(|job| matches!(job.source, JobSource::Generated))
    {
        transcription::prepare()?;
    }

    let mut completed = Vec::with_capacity(jobs.len());
    for job in jobs {
        match job.source {
            JobSource::Embedded(track) => {
                media::extract_subtitle(&job.video, &track, &job.output).with_context(|| {
                    format!("could not extract subtitles from {}", job.video.display())
                })?;
                completed.push(Extraction {
                    video: job.video,
                    subtitle: job.output,
                    stream_index: Some(track.stream_index),
                    track_title: track.display_title().to_owned(),
                    generated: false,
                });
            }
            JobSource::Generated => {
                transcription::transcribe_video(&job.video, &job.output).with_context(|| {
                    format!("could not generate subtitles for {}", job.video.display())
                })?;
                completed.push(Extraction {
                    video: job.video,
                    subtitle: job.output,
                    stream_index: None,
                    track_title: "English (generated)".to_owned(),
                    generated: true,
                });
            }
        }
    }
    Ok(completed)
}

pub fn generate_and_add_subtitles(
    videos: &[PathBuf],
    output_dir: Option<&Path>,
) -> Result<Vec<GeneratedVideo>> {
    if videos.is_empty() {
        bail!("at least one video is required");
    }
    if let Some(directory) = output_dir
        && directory.exists()
        && !directory.is_dir()
    {
        bail!(
            "output directory is not a directory: {}",
            directory.display()
        );
    }

    struct Job {
        video: PathBuf,
        subtitle: PathBuf,
        output: PathBuf,
    }

    let mut jobs = Vec::with_capacity(videos.len());
    let mut destinations = HashSet::new();
    for video in videos {
        media::inspect(video)?;
        let subtitle = media::default_extract_path(video, "English", output_dir);
        let output = media::default_added_path_in(video, output_dir);
        for destination in [&subtitle, &output] {
            if destination.exists() {
                bail!(
                    "refusing to replace existing output: {}",
                    destination.display()
                );
            }
            if !destinations.insert(destination.clone()) {
                bail!(
                    "more than one input would produce the same output: {}",
                    destination.display()
                );
            }
        }
        jobs.push(Job {
            video: video.clone(),
            subtitle,
            output,
        });
    }

    transcription::prepare()?;
    let mut completed = Vec::with_capacity(jobs.len());
    for job in jobs {
        transcription::transcribe_video(&job.video, &job.subtitle)
            .with_context(|| format!("could not generate subtitles for {}", job.video.display()))?;
        media::add_external_subtitle(
            &job.video,
            &job.subtitle,
            &job.output,
            "eng",
            "English (generated)",
        )
        .with_context(|| {
            format!(
                "subtitle was generated at {}, but could not be added to {}",
                job.subtitle.display(),
                job.video.display()
            )
        })?;
        completed.push(GeneratedVideo {
            video: job.video,
            subtitle: job.subtitle,
            output: job.output,
        });
    }
    Ok(completed)
}

pub fn add_subtitle(
    video: impl AsRef<Path>,
    subtitle: impl AsRef<Path>,
    output: Option<&Path>,
    language: &str,
    title: &str,
) -> Result<PathBuf> {
    let video = video.as_ref();
    let subtitle = subtitle.as_ref();
    let destination = output
        .map(Path::to_path_buf)
        .unwrap_or_else(|| media::default_added_path(video));

    media::add_external_subtitle(video, subtitle, &destination, language, title)?;
    Ok(destination)
}

pub fn run_cli(cli: Cli) -> Result<()> {
    match cli.command {
        Command::Inspect { videos } => {
            for (position, video) in videos.iter().enumerate() {
                let info = inspect_video(video)?;
                if position > 0 {
                    println!();
                }
                println!("{}", info.path.display());
                if info.subtitle_tracks.is_empty() {
                    println!("  No embedded subtitle tracks");
                    continue;
                }
                for track in info.subtitle_tracks {
                    println!(
                        "  stream {:>2}  codec={:<8} language={:<8} title={}",
                        track.stream_index,
                        track.codec,
                        track.display_language(),
                        track.display_title()
                    );
                }
            }
        }
        Command::Extract {
            videos,
            language,
            output_dir,
        } => {
            for result in extract_subtitles(&videos, &language, output_dir.as_deref())? {
                if let Some(stream_index) = result.stream_index {
                    println!(
                        "Extracted '{}' (stream {}) from {}\n  -> {}",
                        result.track_title,
                        stream_index,
                        result.video.display(),
                        result.subtitle.display()
                    );
                } else {
                    println!(
                        "Generated '{}' from {}\n  -> {}",
                        result.track_title,
                        result.video.display(),
                        result.subtitle.display()
                    );
                }
            }
        }
        Command::Generate { videos, output_dir } => {
            for result in generate_and_add_subtitles(&videos, output_dir.as_deref())? {
                println!(
                    "Generated subtitles from {}\n  SRT -> {}\n  MKV -> {}",
                    result.video.display(),
                    result.subtitle.display(),
                    result.output.display()
                );
            }
        }
        Command::Add {
            video,
            subtitle,
            output,
            language,
            title,
        } => {
            let destination =
                add_subtitle(&video, &subtitle, output.as_deref(), &language, &title)?;
            println!(
                "Added {} to {}\n  -> {}",
                subtitle.display(),
                video.display(),
                destination.display()
            );
        }
        Command::Info => {
            println!("Transcripter {}", env!("CARGO_PKG_VERSION"));
            println!("Model: Base English q5_1 (offline)");
            println!("Acceleration: {}", transcription::acceleration_label());
            println!("Chunking: 120 seconds with 5-second overlap; parallel on CPU");
            println!("Output container: Matroska (.mkv)");
        }
        Command::Licenses => print!("{THIRD_PARTY_NOTICE}"),
    }
    Ok(())
}
