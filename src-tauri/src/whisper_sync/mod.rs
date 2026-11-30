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
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};
use whisper_rs::{
    DtwMode, DtwModelPreset, DtwParameters, FullParams, SamplingStrategy, WhisperContext,
    WhisperContextParameters,
};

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

static DOWNLOADING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

struct DownloadGuard(String);

impl Drop for DownloadGuard {
    fn drop(&mut self) {
        DOWNLOADING.lock().unwrap().retain(|id| id != &self.0);
    }
}

pub async fn download_model(app: &AppHandle, id: &str) -> Result<PathBuf> {
    let (_, file, size_mb, _) = model_entry(id)?;
    {
        let mut active = DOWNLOADING.lock().unwrap();
        if active.iter().any(|a| a == id) {
            bail!("This model is already being downloaded");
        }
        active.push(id.to_owned());
    }
    let _guard = DownloadGuard(id.to_owned());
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
    let expected_min = (*size_mb as u64) * 1_000_000 * 9 / 10;
    if (total > 0 && downloaded != total) || downloaded < expected_min {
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
    /// Optional initial prompt. LRCGet++ leaves it empty: feeding the lyrics makes
    /// Whisper echo them over instrumental parts with bogus timestamps.
    pub prompt: String,
}

fn default_threads() -> i32 {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8) as i32
}

const DTW_ONSET_COMPENSATION_MS: i64 = 250;

/// Whisper language code detected from the known lyrics. Audio-based detection
/// is unreliable on songs (instrumental intros, silence) and a wrong guess makes
/// Whisper emit garbage in another script, so the text decides instead.
pub fn detect_language(text: &str) -> Option<String> {
    let info = whatlang::detect(text)?;
    if !info.is_reliable() && info.confidence() < 0.5 {
        return None;
    }
    let code = match info.lang().code() {
        "eng" => "en", "ita" => "it", "spa" => "es", "fra" => "fr", "deu" => "de", "por" => "pt",
        "nld" => "nl", "swe" => "sv", "dan" => "da", "nob" => "no", "fin" => "fi", "pol" => "pl",
        "ces" => "cs", "slk" => "sk", "slv" => "sl", "hrv" => "hr", "srp" => "sr", "ron" => "ro",
        "hun" => "hu", "ell" => "el", "tur" => "tr", "rus" => "ru", "ukr" => "uk", "bul" => "bg",
        "bel" => "be", "lit" => "lt", "lav" => "lv", "est" => "et", "cat" => "ca", "jpn" => "ja",
        "kor" => "ko", "cmn" => "zh", "vie" => "vi", "tha" => "th", "ind" => "id", "tgl" => "tl",
        "heb" => "he", "arb" => "ar", "pes" => "fa", "hin" => "hi", "ben" => "bn", "tam" => "ta",
        "tel" => "te", "urd" => "ur", "afr" => "af", "epo" => "eo", "lat" => "la", "zul" => "zu",
        _ => return None,
    };
    Some(code.to_owned())
}

/// Drop hallucinated stretches: Whisper sometimes "echoes" text with all words
/// collapsed onto one timestamp (or emits a token loop). Runs of >= 3
/// consecutive words starting at the same millisecond are discarded.
pub fn drop_collapsed_runs(words: Vec<RecognizedWord>) -> Vec<RecognizedWord> {
    let mut out = Vec::with_capacity(words.len());
    let mut i = 0;
    while i < words.len() {
        let mut j = i + 1;
        while j < words.len() && words[j].start_ms == words[i].start_ms {
            j += 1;
        }
        if j - i < 3 {
            out.extend_from_slice(&words[i..j]);
        }
        i = j;
    }
    out
}

fn dtw_preset(model_path: &Path) -> Option<DtwModelPreset> {
    let name = model_path.file_name()?.to_str()?.to_lowercase();
    Some(if name.contains("large-v3-turbo") {
        DtwModelPreset::LargeV3Turbo
    } else if name.contains("large-v3") {
        DtwModelPreset::LargeV3
    } else if name.contains("medium.en") {
        DtwModelPreset::MediumEn
    } else if name.contains("medium") {
        DtwModelPreset::Medium
    } else if name.contains("small.en") {
        DtwModelPreset::SmallEn
    } else if name.contains("small") {
        DtwModelPreset::Small
    } else if name.contains("base.en") {
        DtwModelPreset::BaseEn
    } else if name.contains("base") {
        DtwModelPreset::Base
    } else if name.contains("tiny.en") {
        DtwModelPreset::TinyEn
    } else if name.contains("tiny") {
        DtwModelPreset::Tiny
    } else {
        return None;
    })
}

/// Blocking: run Whisper and return one entry per recognized word.
pub fn transcribe_words(
    pcm: &[f32],
    options: &TranscribeOptions,
    cancel: Arc<AtomicBool>,
    mut on_progress: impl FnMut(i32) + 'static,
) -> Result<Vec<RecognizedWord>> {
    // DTW token timestamps (attention-based) are far more accurate than the
    // default timestamp heuristics, which put a word's start at the end of the
    // previous word (i.e. lines ended up starting too early after pauses).
    let mut ctx_params = WhisperContextParameters::default();
    if let Some(preset) = dtw_preset(&options.model_path) {
        ctx_params.dtw_parameters(DtwParameters {
            mode: DtwMode::ModelPreset { model_preset: preset },
            ..DtwParameters::default()
        });
    }
    let ctx = WhisperContext::new_with_params(&options.model_path, ctx_params)
        .map_err(|e| anyhow!("Cannot load Whisper model: {e}"))?;
    let eot = ctx.token_eot();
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
    // No temperature fallback: re-decoding windows at higher temperatures is
    // slow and, for alignment, a deterministic greedy pass is what we want.
    params.set_temperature_inc(0.0);
    let prompt: String = options.prompt.chars().take(300).collect();
    if !prompt.trim().is_empty() {
        params.set_initial_prompt(&prompt);
    }
    params.set_progress_callback_safe(move |p: i32| on_progress(p));
    // NOTE: whisper-rs 0.16's `set_abort_callback_safe` registers its trampoline
    // with the wrong closure type (UB: it reads the boxed closure as `F`), which
    // makes whisper.cpp abort the encoder (error -6). Cancellation is therefore
    // not wired to whisper.cpp; `_cancel` is kept for a future fixed release.
    let _cancel = cancel;

    state.full(params, pcm).map_err(|e| anyhow!("Whisper transcription failed: {e}"))?;

    let mut words = Vec::new();
    for i in 0..state.full_n_segments() {
        let Some(segment) = state.get_segment(i) else { continue };
        let text = segment.to_str_lossy().map(|t| t.trim().to_owned()).unwrap_or_default();
        if text.is_empty() || text.starts_with('[') {
            continue;
        }
        let mut start_ms = segment.start_timestamp() * 10;
        let mut end_ms = segment.end_timestamp() * 10;
        // First text token with a DTW timestamp gives the real onset. The
        // segment's own t0/t1 are often degenerate (t0 == t1 glued to the end
        // of the previous word), so they must not bound the DTW value.
        // DTW marks a token ~0.25 s after its acoustic onset: compensate.
        for t in 0..segment.n_tokens() {
            let Some(token) = segment.get_token(t) else { continue };
            let data = token.token_data();
            if data.id < eot && data.t_dtw >= 0 {
                start_ms = (data.t_dtw * 10 - DTW_ONSET_COMPENSATION_MS).max(0);
                break;
            }
        }
        end_ms = end_ms.max(start_ms);
        words.push(RecognizedWord { text, start_ms, end_ms });
    }
    Ok(drop_collapsed_runs(words))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str, start: i64) -> RecognizedWord {
        RecognizedWord { text: text.into(), start_ms: start, end_ms: start + 100 }
    }

    #[test]
    fn detects_lyrics_language() {
        assert_eq!(detect_language("Twinkle, twinkle, little star, how I wonder what you are. Up above the world so high, like a diamond in the sky").as_deref(), Some("en"));
        assert_eq!(detect_language("Nel mezzo del cammin di nostra vita mi ritrovai per una selva oscura, che la diritta via era smarrita").as_deref(), Some("it"));
    }

    #[test]
    fn drops_collapsed_runs_only() {
        let words = vec![w("a", 100), w("b", 200), w("c", 300), w("c", 300), w("x", 900), w("y", 900), w("z", 900), w("d", 1000)];
        let kept: Vec<String> = drop_collapsed_runs(words).into_iter().map(|w| w.text).collect();
        assert_eq!(kept, vec!["a", "b", "c", "c", "d"]);
    }
}

/// End-to-end check on a real audio file:
/// WHISPER_E2E_MODEL=ggml-base.bin WHISPER_E2E_AUDIO=song.wav WHISPER_E2E_LYRICS=lyrics.txt \
///   cargo test --release live_whisper_e2e -- --ignored --nocapture
#[cfg(test)]
mod live_tests {
    use super::*;

    #[test]
    #[ignore]
    fn live_whisper_e2e() {
        let (Ok(model), Ok(audio), Ok(lyrics)) = (
            std::env::var("WHISPER_E2E_MODEL"),
            std::env::var("WHISPER_E2E_AUDIO"),
            std::env::var("WHISPER_E2E_LYRICS"),
        ) else {
            println!("skipped: set WHISPER_E2E_MODEL / WHISPER_E2E_AUDIO / WHISPER_E2E_LYRICS");
            return;
        };
        let plain = std::fs::read_to_string(lyrics).unwrap();
        let started = std::time::Instant::now();
        let pcm = audio::decode_to_whisper_pcm(Path::new(&audio)).unwrap();
        let decoded = started.elapsed();
        let options = TranscribeOptions {
            model_path: model.into(),
            language: detect_language(&plain),
            threads: 0,
            prompt: if std::env::var("WHISPER_E2E_PROMPT").is_ok() { plain.replace('\n', " ") } else { String::new() },
        };
        let words = transcribe_words(&pcm, &options, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        let transcribed = started.elapsed();
        if std::env::var("WHISPER_E2E_WORDS").is_ok() {
            for w in &words {
                println!("  {:>7} {:>7} {}", w.start_ms, w.end_ms, w.text);
            }
        }
        let result = align::align_lyrics(&plain, &words, (pcm.len() as i64) * 1000 / 16_000);
        println!(
            "audio {:.1}s | decode {:?} | whisper {:?} | {} words | matched {:.0}% | interpolated {}/{}",
            pcm.len() as f64 / 16_000.0,
            decoded,
            transcribed - decoded,
            words.len(),
            result.matched_percent,
            result.interpolated_lines,
            result.total_lines
        );
        println!("{}", result.lrc);
        assert!(result.matched_percent > 50.0);
    }
}
