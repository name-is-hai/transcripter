#[cfg(any(feature = "transcription", test))]
use anyhow::Context as _;
use anyhow::{Result, bail};
#[cfg(any(feature = "transcription", test))]
use std::fs::{self, OpenOptions};
#[cfg(any(feature = "transcription", test))]
use std::io::{BufWriter, Write as _};
use std::path::Path;
#[cfg(feature = "transcription")]
use std::path::PathBuf;
#[cfg(feature = "transcription")]
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

#[cfg(feature = "transcription")]
use std::fs::File;
#[cfg(feature = "transcription")]
use std::io::{BufReader, Read as _, Seek as _, SeekFrom};
#[cfg(feature = "transcription")]
use std::sync::{OnceLock, mpsc};
#[cfg(feature = "transcription")]
use whisper_rs::{
    DtwMode, DtwModelPreset, FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters,
};

#[cfg(feature = "transcription")]
static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

#[cfg(any(feature = "transcription", test))]
const SAMPLE_RATE: usize = 16_000;
#[cfg(any(feature = "transcription", test))]
const CHUNK_SECONDS: usize = 120;
#[cfg(any(feature = "transcription", test))]
const OVERLAP_SECONDS: usize = 5;

#[cfg(feature = "bundled-transcription")]
const MODEL_BYTES: &[u8] = include_bytes!(env!("TRANSCRIPTER_EMBEDDED_WHISPER_MODEL"));

#[cfg(feature = "transcription")]
static WHISPER_CONTEXT: OnceLock<std::result::Result<WhisperContext, String>> = OnceLock::new();
#[cfg(feature = "transcription")]
static ACTIVE_BACKEND: OnceLock<&'static str> = OnceLock::new();

pub fn is_available() -> bool {
    cfg!(feature = "transcription")
}

pub fn acceleration_label() -> &'static str {
    if cfg!(feature = "gpu-metal") {
        "Metal GPU with CPU fallback"
    } else if cfg!(feature = "gpu-vulkan") {
        "Vulkan GPU with CPU fallback"
    } else {
        "CPU"
    }
}

#[cfg(feature = "transcription")]
fn active_acceleration_label() -> &'static str {
    ACTIVE_BACKEND
        .get()
        .copied()
        .unwrap_or_else(acceleration_label)
}

#[cfg(not(feature = "transcription"))]
pub fn prepare() -> Result<()> {
    bail!("automatic transcription is unavailable in this build")
}

#[cfg(feature = "transcription")]
pub fn prepare() -> Result<()> {
    whisper_context().map(|_| ())
}

#[cfg(not(feature = "transcription"))]
pub fn transcribe_video(_: &Path, _: &Path) -> Result<usize> {
    bail!(
        "no matching embedded subtitle was found and automatic transcription is unavailable in this build"
    )
}

#[cfg(feature = "transcription")]
pub fn transcribe_video(input: &Path, destination: &Path) -> Result<usize> {
    if destination.exists() {
        bail!(
            "refusing to replace existing subtitle: {}",
            destination.display()
        );
    }
    if let Some(parent) = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("could not create directory {}", parent.display()))?;
    }

    let pcm_path = temporary_path(destination, "audio", "f32le");
    let srt_path = temporary_path(destination, "subtitle", "srt");
    let mut pcm_guard = TemporaryFile::new(pcm_path.clone());
    let mut srt_guard = TemporaryFile::new(srt_path.clone());

    eprintln!("Preparing audio from {}…", input.display());
    let sample_count = decode_audio(input, &pcm_path)?;
    if sample_count == 0 {
        bail!("the selected video contains no decodable audio samples");
    }

    let context = whisper_context()?;
    let chunks = build_audio_chunks(sample_count);
    let (workers, threads_per_worker) = parallel_configuration(chunks.len());
    eprintln!(
        "Transcribing {} chunks with {} using {workers} parallel worker(s), {threads_per_worker} thread(s) each…",
        chunks.len(),
        active_acceleration_label()
    );
    let cues = transcribe_chunks(context, &pcm_path, &chunks, workers, threads_per_worker)?;
    let cues = merge_cues(cues);
    if cues.is_empty() {
        bail!("Whisper did not detect any speech in the selected video");
    }

    write_srt(&srt_path, &cues)?;
    if destination.exists() {
        bail!(
            "refusing to replace a file created while transcribing: {}",
            destination.display()
        );
    }
    fs::rename(&srt_path, destination).with_context(|| {
        format!(
            "could not publish generated subtitle as {}",
            destination.display()
        )
    })?;
    srt_guard.keep();
    pcm_guard.remove_now();
    Ok(cues.len())
}

#[cfg(feature = "transcription")]
fn whisper_context() -> Result<&'static WhisperContext> {
    let result = WHISPER_CONTEXT.get_or_init(|| load_whisper_context().map_err(|e| e.to_string()));
    match result {
        Ok(context) => Ok(context),
        Err(error) => bail!("could not load offline English transcription model: {error}"),
    }
}

#[cfg(feature = "transcription")]
fn load_whisper_context() -> Result<WhisperContext> {
    whisper_rs::install_logging_hooks();
    let gpu_enabled = cfg!(any(feature = "gpu-metal", feature = "gpu-vulkan"));
    let parameters = whisper_context_parameters();

    match initialize_whisper_context(parameters) {
        Ok(context) => {
            let active = if cfg!(feature = "gpu-metal") {
                "Metal GPU"
            } else if cfg!(feature = "gpu-vulkan") {
                "Vulkan GPU"
            } else {
                "CPU"
            };
            let _ = ACTIVE_BACKEND.set(active);
            Ok(context)
        }
        Err(gpu_error) if gpu_enabled => {
            eprintln!(
                "{} initialization failed; falling back to CPU: {gpu_error}",
                acceleration_label()
            );
            let mut cpu_parameters = whisper_context_parameters();
            cpu_parameters.use_gpu(false);
            let context = initialize_whisper_context(cpu_parameters)
                .context("GPU and CPU model initialization both failed")?;
            let _ = ACTIVE_BACKEND.set("CPU fallback");
            Ok(context)
        }
        Err(error) => Err(error),
    }
}

#[cfg(feature = "transcription")]
fn whisper_context_parameters() -> WhisperContextParameters<'static> {
    let mut parameters = WhisperContextParameters::default();
    parameters.dtw_parameters.mode = DtwMode::ModelPreset {
        model_preset: DtwModelPreset::BaseEn,
    };
    parameters
}

#[cfg(feature = "transcription")]
fn initialize_whisper_context(parameters: WhisperContextParameters<'_>) -> Result<WhisperContext> {
    #[cfg(feature = "bundled-transcription")]
    {
        return WhisperContext::new_from_buffer_with_params(MODEL_BYTES, parameters)
            .context("embedded model is invalid");
    }

    #[cfg(not(feature = "bundled-transcription"))]
    {
        let path = std::env::var_os("TRANSCRIPTER_WHISPER_MODEL").context(
            "set TRANSCRIPTER_WHISPER_MODEL to ggml-base.en-q5_1.bin or use a release build",
        )?;
        WhisperContext::new_with_params(PathBuf::from(path), parameters)
            .context("model file is invalid")
    }
}

#[cfg(feature = "transcription")]
fn decode_audio(input: &Path, destination: &Path) -> Result<usize> {
    let duration = media_duration(input)?;
    let duration_argument = format!("{duration:.6}");
    let output = crate::media_tools::ffmpeg_command()?
        .args(["-nostdin", "-hide_banner", "-loglevel", "fatal", "-y"])
        .arg("-i")
        .arg(input)
        .args([
            "-map",
            "0:a:0",
            "-vn",
            "-sn",
            "-dn",
            "-ac",
            "1",
            "-af",
            "aresample=16000:async=1:first_pts=0,apad",
            "-t",
            &duration_argument,
            "-c:a",
            "pcm_f32le",
            "-f",
            "f32le",
        ])
        .arg(destination)
        .output()
        .context("could not start ffmpeg while preparing audio for transcription")?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        bail!(
            "ffmpeg could not decode the first audio track: {}",
            detail.trim()
        );
    }

    let sample_count = pcm_sample_count(destination)?;
    validate_timeline_sample_count(sample_count, duration)?;
    Ok(sample_count)
}

#[cfg(any(feature = "transcription", test))]
fn validate_timeline_sample_count(sample_count: usize, duration: f64) -> Result<()> {
    let expected_samples = (duration * SAMPLE_RATE as f64).round() as usize;
    let difference = sample_count.abs_diff(expected_samples);
    if difference > SAMPLE_RATE {
        bail!(
            "decoded audio timeline differs from the video by {:.3} seconds; refusing to generate misaligned subtitles",
            difference as f64 / SAMPLE_RATE as f64
        );
    }
    Ok(())
}

#[cfg(feature = "transcription")]
fn media_duration(input: &Path) -> Result<f64> {
    let output = crate::media_tools::ffprobe_command()?
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(input)
        .output()
        .context("could not start ffprobe while reading video duration")?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        bail!("ffprobe could not read video duration: {}", detail.trim());
    }
    let text = String::from_utf8(output.stdout).context("video duration was not UTF-8")?;
    let duration: f64 = text
        .trim()
        .parse()
        .with_context(|| format!("invalid video duration: {}", text.trim()))?;
    if !duration.is_finite() || duration <= 0.0 {
        bail!("video duration must be a positive finite number");
    }
    Ok(duration)
}

#[cfg(feature = "transcription")]
fn pcm_sample_count(path: &Path) -> Result<usize> {
    let size = fs::metadata(path)
        .with_context(|| format!("could not inspect decoded audio {}", path.display()))?
        .len();
    if size % 4 != 0 {
        bail!("decoded audio has an invalid 32-bit sample length");
    }
    (size / 4)
        .try_into()
        .context("decoded audio is too large for this platform")
}

#[cfg(any(feature = "transcription", test))]
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
struct AudioChunk {
    index: usize,
    core_start: usize,
    core_end: usize,
    window_start: usize,
    window_end: usize,
    is_last: bool,
}

#[cfg(any(feature = "transcription", test))]
fn build_audio_chunks(sample_count: usize) -> Vec<AudioChunk> {
    let chunk_samples = CHUNK_SECONDS * SAMPLE_RATE;
    let overlap_samples = OVERLAP_SECONDS * SAMPLE_RATE;
    let mut chunks = Vec::new();
    let mut core_start = 0;
    while core_start < sample_count {
        let core_end = (core_start + chunk_samples).min(sample_count);
        chunks.push(AudioChunk {
            index: chunks.len(),
            core_start,
            core_end,
            window_start: core_start.saturating_sub(overlap_samples),
            window_end: (core_end + overlap_samples).min(sample_count),
            is_last: core_end == sample_count,
        });
        core_start = core_end;
    }
    chunks
}

#[cfg(feature = "transcription")]
fn parallel_configuration(chunk_count: usize) -> (usize, i32) {
    let available = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(4);
    let gpu_active = active_acceleration_label().contains("GPU");
    let workers = if gpu_active {
        1
    } else {
        (available / 4).clamp(1, 4)
    }
    .min(chunk_count.max(1));
    let threads = (available / workers).clamp(1, 8) as i32;
    (workers, threads)
}

#[cfg(feature = "transcription")]
fn transcribe_chunks(
    context: &WhisperContext,
    pcm_path: &Path,
    chunks: &[AudioChunk],
    workers: usize,
    threads_per_worker: i32,
) -> Result<Vec<SubtitleCue>> {
    let next = AtomicUsize::new(0);
    let (sender, receiver) = mpsc::channel();
    let mut ordered = Vec::with_capacity(chunks.len());
    ordered.resize_with(chunks.len(), || None);

    std::thread::scope(|scope| -> Result<()> {
        for _ in 0..workers {
            let sender = sender.clone();
            let next = &next;
            scope.spawn(move || {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(chunk) = chunks.get(index).copied() else {
                        break;
                    };
                    let result = transcribe_chunk(context, pcm_path, chunk, threads_per_worker)
                        .map_err(|error| format!("{error:#}"));
                    if sender.send((index, result)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(sender);

        for completed in 1..=chunks.len() {
            let (index, result) = receiver
                .recv()
                .context("parallel transcription worker stopped unexpectedly")?;
            ordered[index] = Some(result);
            eprintln!("Finished transcription chunk {completed}/{}", chunks.len());
        }
        Ok(())
    })?;

    let mut cues = Vec::new();
    for (index, result) in ordered.into_iter().enumerate() {
        match result.context("transcription worker returned no result")? {
            Ok(mut chunk_cues) => cues.append(&mut chunk_cues),
            Err(error) => bail!("transcription chunk {} failed: {error}", index + 1),
        }
    }
    Ok(cues)
}

#[cfg(feature = "transcription")]
fn transcribe_chunk(
    context: &WhisperContext,
    pcm_path: &Path,
    chunk: AudioChunk,
    threads: i32,
) -> Result<Vec<SubtitleCue>> {
    let audio = read_pcm_range(pcm_path, chunk.window_start, chunk.window_end)?;
    if audio.len() > i32::MAX as usize {
        bail!("audio chunk {} is too large", chunk.index + 1);
    }

    let mut state = context
        .create_state()
        .context("could not create Whisper transcription state")?;
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 2 });
    params.set_n_threads(threads);
    params.set_language(Some("en"));
    params.set_translate(false);
    params.set_no_context(false);
    params.set_single_segment(false);
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_token_timestamps(true);
    params.set_max_len(42);
    params.set_split_on_word(true);
    params.set_suppress_blank(true);
    params.set_suppress_nst(true);
    state
        .full(params, &audio)
        .with_context(|| format!("Whisper could not transcribe chunk {}", chunk.index + 1))?;

    let offset = samples_to_centiseconds(chunk.window_start);
    let window_end = samples_to_centiseconds(chunk.window_end);
    let core_start = samples_to_centiseconds(chunk.core_start);
    let core_end = samples_to_centiseconds(chunk.core_end);
    Ok(state
        .as_iter()
        .filter_map(|segment| {
            let text = segment.to_str_lossy().ok()?.trim().to_owned();
            if text.is_empty() {
                return None;
            }
            let start = (offset + segment.start_timestamp().max(0)).min(window_end);
            let end = (offset + segment.end_timestamp().max(0))
                .max(start + 1)
                .min(window_end);
            if end <= start {
                return None;
            }
            let midpoint = start + (end - start) / 2;
            let belongs_to_core = midpoint >= core_start
                && (midpoint < core_end || (chunk.is_last && midpoint <= core_end));
            belongs_to_core.then_some(SubtitleCue {
                start_centiseconds: start,
                end_centiseconds: end,
                text,
            })
        })
        .collect())
}

#[cfg(feature = "transcription")]
fn read_pcm_range(path: &Path, start_sample: usize, end_sample: usize) -> Result<Vec<f32>> {
    if end_sample < start_sample {
        bail!("invalid decoded audio range");
    }
    let sample_count = end_sample - start_sample;
    let byte_offset = u64::try_from(start_sample)
        .ok()
        .and_then(|start| start.checked_mul(4))
        .context("decoded audio offset is too large")?;
    let mut samples = Vec::with_capacity(sample_count);
    let mut reader = BufReader::new(
        File::open(path).with_context(|| format!("could not open {}", path.display()))?,
    );
    reader
        .seek(SeekFrom::Start(byte_offset))
        .with_context(|| format!("could not seek {}", path.display()))?;
    let mut bytes = [0_u8; 64 * 1024];
    let mut remaining = sample_count;
    while remaining > 0 {
        let samples_to_read = remaining.min(bytes.len() / 4);
        let byte_count = samples_to_read * 4;
        reader
            .read_exact(&mut bytes[..byte_count])
            .with_context(|| format!("could not read {}", path.display()))?;
        samples.extend(
            bytes[..byte_count]
                .chunks_exact(4)
                .map(|chunk| f32::from_le_bytes(chunk.try_into().expect("four-byte chunk"))),
        );
        remaining -= samples_to_read;
    }
    Ok(samples)
}

#[cfg(any(feature = "transcription", test))]
fn samples_to_centiseconds(samples: usize) -> i64 {
    let centiseconds = (samples as u128).saturating_mul(100) / SAMPLE_RATE as u128;
    centiseconds.min(i64::MAX as u128) as i64
}

#[cfg(any(feature = "transcription", test))]
fn merge_cues(mut cues: Vec<SubtitleCue>) -> Vec<SubtitleCue> {
    cues.sort_by_key(|cue| (cue.start_centiseconds, cue.end_centiseconds));
    let mut merged: Vec<SubtitleCue> = Vec::with_capacity(cues.len());
    for mut cue in cues {
        let cue_text = cue.text.trim();
        if cue_text.is_empty() {
            continue;
        }
        cue.text = cue_text.to_owned();
        if let Some(previous) = merged.last_mut() {
            if previous.text.eq_ignore_ascii_case(&cue.text)
                && cue.start_centiseconds <= previous.end_centiseconds + 100
            {
                previous.end_centiseconds = previous.end_centiseconds.max(cue.end_centiseconds);
                continue;
            }
            if cue.start_centiseconds < previous.end_centiseconds {
                let boundary = cue.start_centiseconds
                    + (previous.end_centiseconds - cue.start_centiseconds) / 2;
                if boundary > previous.start_centiseconds {
                    previous.end_centiseconds = boundary;
                }
                cue.start_centiseconds = previous.end_centiseconds;
            }
        }
        if cue.end_centiseconds > cue.start_centiseconds {
            merged.push(cue);
        }
    }
    merged
}

#[cfg(any(feature = "transcription", test))]
#[derive(Debug, Clone, Eq, PartialEq)]
struct SubtitleCue {
    start_centiseconds: i64,
    end_centiseconds: i64,
    text: String,
}

#[cfg(any(feature = "transcription", test))]
fn write_srt(path: &Path, cues: &[SubtitleCue]) -> Result<()> {
    let mut writer = BufWriter::new(
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .with_context(|| format!("could not create {}", path.display()))?,
    );
    for (index, cue) in cues.iter().enumerate() {
        writeln!(writer, "{}", index + 1)?;
        writeln!(
            writer,
            "{} --> {}",
            srt_timestamp(cue.start_centiseconds),
            srt_timestamp(cue.end_centiseconds)
        )?;
        writeln!(writer, "{}\n", cue.text)?;
    }
    writer
        .flush()
        .with_context(|| format!("could not finish {}", path.display()))?;
    Ok(())
}

#[cfg(any(feature = "transcription", test))]
fn srt_timestamp(centiseconds: i64) -> String {
    let milliseconds = centiseconds.max(0).saturating_mul(10);
    let hours = milliseconds / 3_600_000;
    let minutes = (milliseconds / 60_000) % 60;
    let seconds = (milliseconds / 1_000) % 60;
    let millis = milliseconds % 1_000;
    format!("{hours:02}:{minutes:02}:{seconds:02},{millis:03}")
}

#[cfg(feature = "transcription")]
fn temporary_path(destination: &Path, label: &str, extension: &str) -> PathBuf {
    let directory = destination.parent().unwrap_or_else(|| Path::new("."));
    let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    directory.join(format!(
        ".transcripter-{label}-{}-{timestamp}-{id}.{extension}",
        std::process::id()
    ))
}

#[cfg(feature = "transcription")]
struct TemporaryFile {
    path: PathBuf,
    keep: bool,
}

#[cfg(feature = "transcription")]
impl TemporaryFile {
    fn new(path: PathBuf) -> Self {
        Self { path, keep: false }
    }

    fn keep(&mut self) {
        self.keep = true;
    }

    fn remove_now(&mut self) {
        let _ = fs::remove_file(&self.path);
        self.keep = true;
    }
}

#[cfg(feature = "transcription")]
impl Drop for TemporaryFile {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_collapsed_audio_timelines() {
        let duration = 120.0;
        assert!(validate_timeline_sample_count(120 * SAMPLE_RATE, duration).is_ok());
        assert!(validate_timeline_sample_count(119 * SAMPLE_RATE, duration).is_ok());
        assert!(validate_timeline_sample_count(100 * SAMPLE_RATE, duration).is_err());
    }

    #[test]
    fn creates_overlapping_parallel_audio_chunks() {
        let chunks = build_audio_chunks(250 * SAMPLE_RATE);
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0].core_start, 0);
        assert_eq!(chunks[0].core_end, 120 * SAMPLE_RATE);
        assert_eq!(chunks[0].window_end, 125 * SAMPLE_RATE);
        assert_eq!(chunks[1].window_start, 115 * SAMPLE_RATE);
        assert_eq!(chunks[1].core_end, 240 * SAMPLE_RATE);
        assert_eq!(chunks[2].window_start, 235 * SAMPLE_RATE);
        assert_eq!(chunks[2].window_end, 250 * SAMPLE_RATE);
        assert!(chunks[2].is_last);
        assert_eq!(samples_to_centiseconds(5 * SAMPLE_RATE), 500);
    }

    #[test]
    fn merges_duplicate_and_overlapping_boundary_cues() {
        let cues = merge_cues(vec![
            SubtitleCue {
                start_centiseconds: 1_000,
                end_centiseconds: 1_300,
                text: "Same boundary words".to_owned(),
            },
            SubtitleCue {
                start_centiseconds: 1_150,
                end_centiseconds: 1_400,
                text: "same boundary words".to_owned(),
            },
            SubtitleCue {
                start_centiseconds: 1_350,
                end_centiseconds: 1_600,
                text: "Next sentence".to_owned(),
            },
        ]);
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].start_centiseconds, 1_000);
        assert!(cues[0].end_centiseconds <= cues[1].start_centiseconds);
        assert_eq!(cues[1].text, "Next sentence");
    }

    #[test]
    fn formats_srt_timestamps() {
        assert_eq!(srt_timestamp(0), "00:00:00,000");
        assert_eq!(srt_timestamp(4_788), "00:00:47,880");
        assert_eq!(srt_timestamp(372_345), "01:02:03,450");
    }

    #[test]
    fn writes_numbered_srt_cues() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("generated.srt");
        write_srt(
            &path,
            &[
                SubtitleCue {
                    start_centiseconds: 10,
                    end_centiseconds: 250,
                    text: "Hello there.".to_owned(),
                },
                SubtitleCue {
                    start_centiseconds: 260,
                    end_centiseconds: 400,
                    text: "General Kenobi.".to_owned(),
                },
            ],
        )
        .unwrap();
        let text = fs::read_to_string(path).unwrap();
        assert_eq!(
            text,
            "1\n00:00:00,100 --> 00:00:02,500\nHello there.\n\n2\n00:00:02,600 --> 00:00:04,000\nGeneral Kenobi.\n\n"
        );
    }
}
