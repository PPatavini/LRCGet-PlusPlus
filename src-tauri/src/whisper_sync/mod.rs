//! Whisper AI sync: turn plain lyrics into synced LRC by listening to the track.
//!
//! Runs whisper.cpp locally (CPU) through `whisper-rs`. Models are downloaded
//! on demand from the official whisper.cpp Hugging Face repository into the
//! app data directory.

pub mod align;
pub mod audio;

use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

pub use align::{AlignmentResult, RecognizedWord};

const MODEL_BASE_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WhisperModelInfo {
    pub id: &'static str,
    pub file_name: &'static str,
    pub size_mb: u32,
    pub description: &'static str,
    pub downloaded: bool,
}

/// (id, file, approx. size in MB, description)
const MODELS: &[(&str, &str, u32, &str)] = &[
    ("base", "ggml-base.bin", 148, "Fastest. Fine for clear vocals; weaker on dense mixes."),
    ("small-q5_1", "ggml-small-q5_1.bin", 190, "Recommended. Good balance for mid-range PCs."),
    ("medium-q5_0", "ggml-medium-q5_0.bin", 539, "More accurate, ~3x slower than small."),
    ("large-v3-turbo-q5_0", "ggml-large-v3-turbo-q5_0.bin", 574, "Best accuracy; slow on CPU, needs ~2 GB RAM."),
];

fn models_dir(app: &AppHandle) -> Result<PathBuf> {
    let dir = app.path().app_data_dir()?.join("whisper-models");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn model_entry(id: &str) -> Result<&'static (&'static str, &'static str, u32, &'static str)> {
    MODELS.iter().find(|m| m.0 == id).ok_or_else(|| anyhow!("Unknown Whisper model: {id}"))
}

pub fn model_path(app: &AppHandle, id: &str) -> Result<PathBuf> {
    Ok(models_dir(app)?.join(model_entry(id)?.1))
}

pub fn list_models(app: &AppHandle) -> Result<Vec<WhisperModelInfo>> {
    let dir = models_dir(app)?;
    Ok(MODELS
        .iter()
        .map(|(id, file, size, description)| WhisperModelInfo {
            id,
            file_name: file,
            size_mb: *size,
            description,
            downloaded: dir.join(file).is_file(),
        })
        .collect())
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DownloadProgress {
    model_id: String,
    downloaded: u64,
    total: u64,
}

pub async fn download_model(app: &AppHandle, id: &str) -> Result<PathBuf> {
    let (_, file, _, _) = model_entry(id)?;
    let target = models_dir(app)?.join(file);
    if target.is_file() {
        return Ok(target);
    }
    let partial = target.with_extension("bin.part");
    let client = reqwest::Client::builder()
        .user_agent(concat!("LRCGet++/", env!("CARGO_PKG_VERSION")))
        .build()?;
    let mut response = client
        .get(format!("{MODEL_BASE_URL}/{file}"))
        .send()
        .await?
        .error_for_status()
        .context("Model download failed")?;
    let total = response.content_length().unwrap_or(0);
    let mut out = tokio::fs::File::create(&partial).await?;
    let mut downloaded = 0u64;
    let mut last_emit = 0u64;
    use tokio::io::AsyncWriteExt;
    while let Some(chunk) = response.chunk().await? {
        out.write_all(&chunk).await?;
        downloaded += chunk.len() as u64;
        if downloaded - last_emit > 2 * 1024 * 1024 || downloaded == total {
            last_emit = downloaded;
            let _ = app.emit(
                "whisper-download-progress",
                DownloadProgress { model_id: id.to_owned(), downloaded, total },
            );
        }
    }
    out.flush().await?;
    drop(out);
    if total > 0 && downloaded != total {
        let _ = tokio::fs::remove_file(&partial).await;
        bail!("Model download incomplete ({downloaded}/{total} bytes)");
    }
    tokio::fs::rename(&partial, &target).await?;
    Ok(target)
}

pub fn delete_model(app: &AppHandle, id: &str) -> Result<()> {
    let path = model_path(app, id)?;
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncProgress {
    pub track_id: Option<i64>,
    pub stage: String,
    pub percent: i32,
}

pub struct TranscribeOptions {
    pub model_path: PathBuf,
    pub language: Option<String>,
    pub threads: u32,
    /// Lyrics used as initial prompt: biases recognition towards the right words.
    pub prompt: String,
}

fn default_threads() -> i32 {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8) as i32
}

/// Blocking: run Whisper and return one entry per recognized word.
pub fn transcribe_words(
    pcm: &[f32],
    options: &TranscribeOptions,
    cancel: Arc<AtomicBool>,
    mut on_progress: impl FnMut(i32) + 'static,
) -> Result<Vec<RecognizedWord>> {
    let ctx = WhisperContext::new_with_params(&options.model_path, WhisperContextParameters::default())
        .map_err(|e| anyhow!("Cannot load Whisper model: {e}"))?;
    let mut state = ctx.create_state().map_err(|e| anyhow!("Whisper init failed: {e}"))?;

    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_n_threads(if options.threads == 0 { default_threads() } else { options.threads as i32 });
    params.set_language(Some(options.language.as_deref().unwrap_or("auto")));
    params.set_translate(false);
    params.set_token_timestamps(true);
    // One word per segment: whisper.cpp's standard way to get word-level timestamps.
    params.set_max_len(1);
    params.set_split_on_word(true);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_special(false);
    params.set_print_timestamps(false);
    params.set_suppress_blank(true);
    let prompt: String = options.prompt.chars().take(600).collect();
    if !prompt.trim().is_empty() {
        params.set_initial_prompt(&prompt);
    }
    params.set_progress_callback_safe(move |p: i32| on_progress(p));
    params.set_abort_callback_safe(move || cancel.load(Ordering::Relaxed));

    state.full(params, pcm).map_err(|e| anyhow!("Whisper transcription failed: {e}"))?;

    let mut words = Vec::new();
    for i in 0..state.full_n_segments() {
        let Some(segment) = state.get_segment(i) else { continue };
        let text = segment.to_str_lossy().map(|t| t.trim().to_owned()).unwrap_or_default();
        if text.is_empty() || text.starts_with('[') {
            continue;
        }
        words.push(RecognizedWord {
            text,
            start_ms: segment.start_timestamp() * 10,
            end_ms: segment.end_timestamp() * 10,
        });
    }
    Ok(words)
}

/// Full pipeline for one audio file: decode → transcribe → align.
pub async fn sync_file(
    app: &AppHandle,
    track_id: Option<i64>,
    audio_path: &Path,
    plain_lyrics: &str,
    duration_secs: f64,
    options: TranscribeOptions,
) -> Result<AlignmentResult> {
    if !options.model_path.is_file() {
        bail!("The Whisper model is not downloaded yet: download it in LRCGet++ settings → AI sync");
    }
    let emit = {
        let app = app.clone();
        move |stage: &str, percent: i32| {
            let _ = app.emit(
                "whisper-sync-progress",
                SyncProgress { track_id, stage: stage.to_owned(), percent },
            );
        }
    };
    emit("decoding", 0);
    let path = audio_path.to_owned();
    let pcm = tokio::task::spawn_blocking(move || audio::decode_to_whisper_pcm(&path)).await??;

    emit("transcribing", 0);
    let cancel = Arc::new(AtomicBool::new(false));
    let progress_emit = emit.clone();
    let words = tokio::task::spawn_blocking(move || {
        transcribe_words(&pcm, &options, cancel, move |p| progress_emit("transcribing", p))
    })
    .await??;

    emit("aligning", 100);
    let result = align::align_lyrics(plain_lyrics, &words, (duration_secs * 1000.0) as i64);
    emit("done", 100);
    Ok(result)
}
