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
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(feature = "transcription")]
use std::fs::File;
#[cfg(feature = "transcription")]
use std::io::{BufReader, Read as _};
#[cfg(feature = "transcription")]
use std::sync::OnceLock;
#[cfg(feature = "transcription")]
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

#[cfg(feature = "transcription")]
static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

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
    decode_audio(input, &pcm_path)?;
    let audio = read_pcm(&pcm_path)?;
    if audio.is_empty() {
        bail!("the selected video contains no decodable audio samples");
    }
    if audio.len() > i32::MAX as usize {
        bail!("the selected audio is too long for one transcription pass");
    }

    let context = whisper_context()?;
    eprintln!(
        "Transcribing with {}. This can take several minutes…",
        active_acceleration_label()
    );
    let mut state = context
        .create_state()
        .context("could not create Whisper transcription state")?;
    let threads = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(4)
        .div_ceil(2)
        .clamp(1, 8) as i32;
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
        .context("Whisper could not transcribe the audio")?;

    let cues = state
        .as_iter()
        .filter_map(|segment| {
            let text = segment.to_str_lossy().ok()?.trim().to_owned();
            (!text.is_empty()).then(|| SubtitleCue {
                start_centiseconds: segment.start_timestamp().max(0),
                end_centiseconds: segment
                    .end_timestamp()
                    .max(segment.start_timestamp().max(0) + 1),
                text,
            })
        })
        .collect::<Vec<_>>();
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
    let parameters = WhisperContextParameters::default();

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
            let mut cpu_parameters = WhisperContextParameters::default();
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
fn decode_audio(input: &Path, destination: &Path) -> Result<()> {
    let output = crate::media_tools::ffmpeg_command()?
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"])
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
            "-ar",
            "16000",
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
    Ok(())
}

#[cfg(feature = "transcription")]
fn read_pcm(path: &Path) -> Result<Vec<f32>> {
    let size = fs::metadata(path)
        .with_context(|| format!("could not inspect decoded audio {}", path.display()))?
        .len();
    if size % 4 != 0 {
        bail!("decoded audio has an invalid 32-bit sample length");
    }
    let sample_count: usize = (size / 4)
        .try_into()
        .context("decoded audio is too large for this platform")?;
    let mut samples = Vec::with_capacity(sample_count);
    let mut reader = BufReader::new(
        File::open(path).with_context(|| format!("could not open {}", path.display()))?,
    );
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
