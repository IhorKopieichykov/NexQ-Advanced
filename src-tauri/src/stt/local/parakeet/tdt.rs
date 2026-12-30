//! Parakeet TDT: an offline encoder and a transducer decoder that also says how
//! many frames to skip after each token.

use crate::stt::local::buffered::{looks_collapsed, BufferedModel, Word};
use crate::stt::local::downloads::model_discovery::ModelFiles;
use crate::stt::local::runtime::lat_probe;
use crate::stt::local::runtime::onnx::{argmax, load_session, load_tokens};
use crate::stt::time::SAMPLE_RATE;
use super::features::Features;
use super::words;
use ort::session::Session;
use ort::value::{DynValue, Tensor, TensorRef, ValueType};
use std::collections::HashMap;

fn joiner_shape(dim: usize) -> [usize; 3] {
    [1, dim, 1]
}

pub fn gather_encoder_frame(data: &[f32], time: usize, t: usize, frame: &mut [f32]) {
    for (channel, value) in frame.iter_mut().enumerate() {
        *value = data[channel * time + t];
    }
}

fn tdt_step(logits: &[f32], vocab_size: usize, blank: usize, tokens_this_frame: usize) -> Result<(usize, usize), String> {
    if logits.len() != vocab_size + 5 {
        return Err(format!("TDT joiner returned {} logits, expected {} tokens plus five durations", logits.len(), vocab_size));
    }
    let token = argmax(&logits[..vocab_size]);
    let mut skip = argmax(&logits[vocab_size..]);
    if skip == 0 && (token == blank || tokens_this_frame + 1 >= 5) {
        skip = 1;
    }
    Ok((token, skip))
}

pub struct Prediction {
    pub embedding: DynValue,
    pub states: [DynValue; 2],
}

pub fn predict(decoder: &mut Session, token: i32, states: &[DynValue]) -> Result<Prediction, String> {
    let targets = [token];
    let length = [1i32];
    let target_tensor = TensorRef::from_array_view(([1, 1], &targets[..])).map_err(|e| e.to_string())?;
    let length_tensor = TensorRef::from_array_view(([1], &length[..])).map_err(|e| e.to_string())?;
    let outputs = decoder.run(ort::inputs![target_tensor, length_tensor, &states[0], &states[1]])
        .map_err(|e| format!("NeMo decoder: {e}"))?;
    let mut outputs = outputs.into_iter().map(|(_, value)| value);
    let embedding = outputs.next().ok_or("NeMo decoder missing embedding")?;
    outputs.next().ok_or("NeMo decoder missing lengths")?;
    let states = [
        outputs.next().ok_or("NeMo decoder missing hidden state")?,
        outputs.next().ok_or("NeMo decoder missing cell state")?,
    ];
    if outputs.next().is_some() { return Err("NeMo decoder returned extra states".into()); }
    Ok(Prediction { embedding, states })
}

/// The tokens the model writes for `samples`, each with the encoder frame it is written at.
fn recognize(
    encoder: &mut Session, decoder: &mut Session, joiner: &mut Session,
    features: &Features, samples: &[f32], blank: usize,
) -> Result<Vec<(i64, usize)>, String> {
    let (frames, features) = features.extract(samples, true);
    if frames == 0 { return Ok(Vec::new()); }
    let lengths = [frames as i64];
    let feature_tensor = TensorRef::from_array_view(([1, 128, frames], &features[..])).map_err(|e| e.to_string())?;
    let length_tensor = TensorRef::from_array_view(([1], &lengths[..])).map_err(|e| e.to_string())?;
    let encoded = encoder.run(ort::inputs![feature_tensor, length_tensor]).map_err(|e| format!("NeMo encoder: {e}"))?;
    let (shape, data) = encoded[0].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
    if shape.len() != 3 || shape[0] != 1 || shape[1] != 1024 || shape[2] <= 0 {
        return Err(format!("Unexpected NeMo encoder output shape {shape:?}"));
    }
    let time = shape[2] as usize;
    let (_, encoded_lengths) = encoded[1].try_extract_tensor::<i64>().map_err(|e| e.to_string())?;
    let valid = *encoded_lengths.first().ok_or("NeMo encoder returned no length")?;
    if valid < 0 || valid as usize > time { return Err(format!("Invalid NeMo encoded length {valid} for {time} frames")); }
    let mut states = Vec::new();
    for input in decoder.inputs().iter().skip(2) {
        let ValueType::Tensor { shape, .. } = input.dtype() else { return Err("NeMo decoder state is not a tensor".into()); };
        let shape: Vec<usize> = shape.iter().map(|&n| n.max(1) as usize).collect();
        let size = shape.iter().product();
        states.push(Tensor::from_array((shape, vec![0.0f32; size])).map_err(|e| e.to_string())?.into_dyn());
    }
    if states.len() != 2 { return Err("NeMo decoder requires hidden and cell state inputs".into()); }
    let mut prediction = predict(decoder, blank as i32, &states)?;
    let mut tokens = Vec::new();
    let mut frame = vec![0.0; 1024];
    let mut t = 0;
    let mut tokens_this_frame = 0;
    while t < valid as usize {
        gather_encoder_frame(data, time, t, &mut frame);
        let encoder_tensor = TensorRef::from_array_view((joiner_shape(frame.len()), &frame[..])).map_err(|e| e.to_string())?;
        let logits = joiner.run(ort::inputs![encoder_tensor, &prediction.embedding]).map_err(|e| format!("NeMo joiner: {e}"))?;
        let (_, values) = logits[0].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
        let (token, skip) = tdt_step(values, blank + 1, blank, tokens_this_frame)?;
        #[cfg(test)]
        if std::env::var_os("NEXQ_EVAL_TRACE").is_some() {
            let raw_skip = argmax(&values[blank + 1..]);
            eprintln!("t={t} token={token} skip={skip} raw_skip={raw_skip} valid={valid}");
        }
        if token != blank {
            tokens.push((token as i64, t));
            prediction = predict(decoder, token as i32, &prediction.states)?;
            tokens_this_frame += 1;
        }
        if skip > 0 { tokens_this_frame = 0; }
        t += skip;
    }
    Ok(tokens)
}

/// The blank token of a NeMo TDT export, once its metadata says it is one this decoder can run.
fn check_contract(encoder: &Session, vocab: &HashMap<i64, String>) -> Result<usize, String> {
    let metadata = encoder.metadata().map_err(|e| e.to_string())?;
    let blank: usize = metadata.custom("vocab_size").ok_or("NeMo encoder missing vocab_size")?.parse().map_err(|e| format!("NeMo vocab_size: {e}"))?;
    if metadata.custom("feat_dim").as_deref() != Some("128")
        || metadata.custom("normalize_type").as_deref() != Some("per_feature")
        || metadata.custom("url").is_none_or(|url| !url.contains("tdt"))
        || vocab.get(&(blank as i64)).map(String::as_str) != Some("<blk>") {
        return Err("Unsupported NeMo TDT feature or vocabulary contract".into());
    }
    Ok(blank)
}

/// Whether a transducer's encoder is one of these: NeMo's input, without the caches of a
/// streaming export.
pub fn is_tdt(encoder: &Session) -> bool {
    encoder.inputs().first().is_some_and(|input| input.name() == "audio_signal")
        && !encoder.inputs().iter().any(|input| input.name() == "cache_last_channel")
}

/// Runs of the model so far, retries included, for the evaluation harness.
#[cfg(test)]
static RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(test)]
pub fn runs() -> u64 {
    RUNS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Parakeet TDT 0.6B v3 or Orukeet.
pub struct Tdt {
    encoder: Session,
    decoder: Session,
    joiner: Session,
    vocab: HashMap<i64, String>,
    blank: usize,
    features: Features,
    retry: Retry,
}

impl Tdt {
    pub fn load(files: &ModelFiles, threads: usize) -> Result<Self, String> {
        Self::with_encoder(load_session(&files.encoder, threads)?, files, threads)
    }

    /// For an encoder that had to be loaded to see what it is.
    pub fn with_encoder(encoder: Session, files: &ModelFiles, threads: usize) -> Result<Self, String> {
        let vocab = load_tokens(&files.tokens)?;
        let blank = check_contract(&encoder, &vocab)?;
        Ok(Self {
            encoder,
            decoder: load_session(&files.decoder, threads)?,
            joiner: load_session(&files.joiner, threads)?,
            vocab,
            blank,
            features: Features::new(128),
            retry: retry_mode(),
        })
    }
}

impl BufferedModel for Tdt {
    fn recognize(&mut self, audio: &[f32], speech: usize, thorough: bool) -> Result<Vec<Word>, String> {
        let Self { encoder, decoder, joiner, vocab, blank, features, retry } = self;
        lat_probe::timed(|| {
            recognize_robust(audio, speech, thorough, *retry, |piece, quiet_secs| {
                #[cfg(test)]
                RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let tokens = recognize(encoder, decoder, joiner, features, piece, *blank)?;
                let shift = (quiet_secs * SAMPLE_RATE as f64) as usize;
                Ok(words(&tokens, vocab, SUBSAMPLING, shift, audio.len()))
            })
        })
    }
}

/// How many 10 ms feature frames make one encoder frame of a TDT model.
const SUBSAMPLING: usize = 8;

/// When a collapsed decode is tried again (see `recognize_robust`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
enum Retry {
    /// Never: one decode per segment, partial or final.
    Off,
    /// Every decode, partials included (up to three model runs each).
    Everything,
    /// Only the decode that becomes a final line; partials run once.
    FinalsOnly,
}

/// What the app does: only the decode that becomes a final line is tried again. A partial is shown
/// for under a second and replaced, and retrying it tripled the p95 decode time (2.5 to 3 times) on
/// audio that a weak voice detector let through (music, typing, babble), for no gain in the final text.
const RETRY: Retry = Retry::FinalsOnly;

/// The app's mode; the evaluation harness overrides it with `NEXQ_EVAL_RETRY=off|all|final`.
fn retry_mode() -> Retry {
    #[cfg(test)]
    match std::env::var("NEXQ_EVAL_RETRY").as_deref() {
        Ok("off") => return Retry::Off,
        Ok("all") => return Retry::Everything,
        Ok("final") => return Retry::FinalsOnly,
        _ => {}
    }
    RETRY
}

/// How a piece of audio is framed for a second attempt: seconds of quiet in front and behind, and the
/// size of the noise that quiet is made of, in 16-bit steps (0 is digital silence).
const RETRY_FRAMINGS: [(f64, f64, f32); 2] = [(0.3, 0.3, 4.0), (0.5, 1.0, 0.0)];

fn framed(samples: &[f32], front_secs: f64, back_secs: f64, noise_steps: f32) -> Vec<f32> {
    let mut seed = 1u32;
    let mut quiet = |secs: f64| -> Vec<f32> {
        (0..(secs * 16_000.0) as usize)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((seed >> 8) as f32 / 16_777_216.0 * 2.0 - 1.0) * noise_steps / 32_768.0
            })
            .collect()
    };
    let mut out = quiet(front_secs);
    out.extend_from_slice(samples);
    out.extend(quiet(back_secs));
    out
}

/// Decodes a segment, and decodes it again with a little quiet around it when the first decode came
/// back nearly empty for a long piece of audio.
///
/// The int8 Parakeet TDT graphs (Parakeet v3, Orukeet) sometimes write almost nothing for a whole
/// segment of clear speech: the encoder output is blank in every frame. The same audio shifted by a
/// few hundred milliseconds or framed with a short stretch of quiet usually decodes fine, so the
/// second attempt rarely repeats the failure. Measured by NexQ on the bundled clip; see
/// docs/user-guide/ai-providers.md. Whatever attempt wrote the most words wins.
/// `speech` is how much of the audio is speech; `decode` gets the audio and how much quiet
/// (seconds) was put in front of it.
fn recognize_robust(
    samples: &[f32], speech: usize, final_pass: bool, retry: Retry, mut decode: impl FnMut(&[f32], f64) -> Result<Vec<Word>, String>,
) -> Result<Vec<Word>, String> {
    let mut best = decode(samples, 0.0)?;
    let collapsed = |words: &[Word]| looks_collapsed(words.len(), samples.len(), speech);
    let may_retry = match retry {
        Retry::Off => false,
        Retry::Everything => true,
        Retry::FinalsOnly => final_pass,
    };
    if !may_retry || !collapsed(&best) {
        return Ok(best);
    }
    log::debug!("Parakeet wrote only {} words for {:.1} s of audio: trying again with quiet around it", best.len(), samples.len() as f64 / SAMPLE_RATE as f64);
    for (front, back, noise) in RETRY_FRAMINGS {
        let started = std::time::Instant::now();
        let Ok(words) = decode(&framed(samples, front, back, noise), front) else { continue };
        crate::pipeline::trace::sample("stt second tries", started.elapsed().as_millis() as u64);
        log::debug!(
            "Parakeet's second try took {} ms and wrote {} words: \"{}\"",
            started.elapsed().as_millis(), words.len(), crate::stt::local::buffered::text(&words)
        );
        // A real recovery writes a sentence; one or two words could be the model making something up.
        if words.len() >= 3 && words.len() > best.len() {
            best = words;
        }
        if !collapsed(&best) {
            break;
        }
    }
    Ok(best)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decodes pieces of a recording of several lengths with the same code the app runs on one
    /// segment, to see whether a model's output depends on how long the piece is (the 15 s cut).
    /// `NEXQ_EVAL_MODEL_DIR=<folder> NEXQ_EVAL_WAV=<16 kHz mono wav> NEXQ_EVAL_AT_S=<start second>
    /// NEXQ_EVAL_LENGTHS_S=10,14,15,16 NEXQ_REQUIRE_ORT=1 cargo test --release --lib eval_decode_pieces
    /// -- --ignored --nocapture`. Prints, per length, the number of words written and the text.
    #[test]
    #[ignore = "needs a downloaded model and a recording"]
    fn eval_decode_pieces() {
        let (Some(dir), Some(wav)) = (std::env::var_os("NEXQ_EVAL_MODEL_DIR"), std::env::var_os("NEXQ_EVAL_WAV")) else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let at: f64 = std::env::var("NEXQ_EVAL_AT_S").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
        let lengths: Vec<f64> = std::env::var("NEXQ_EVAL_LENGTHS_S")
            .unwrap_or_else(|_| "10,14,15".into())
            .split(',')
            .filter_map(|v| v.trim().parse().ok())
            .collect();
        let files = crate::stt::local::downloads::model_discovery::discover_model_files(&dir).unwrap();
        crate::ort_runtime::ensure_loaded().unwrap();
        let mut encoder = load_session(&files.encoder, 4).unwrap();
        let mut decoder = load_session(&files.decoder, 4).unwrap();
        let mut joiner = load_session(&files.joiner, 4).unwrap();
        let vocab = load_tokens(&files.tokens).unwrap();
        let blank: usize = encoder.metadata().unwrap().custom("vocab_size").unwrap().parse().unwrap();
        let mut reader = hound::WavReader::open(wav).unwrap();
        let samples: Vec<f32> = reader.samples::<i16>().map(|s| s.unwrap() as f32 / 32768.0).collect();
        let features = Features::new(128);
        let from = (at * 16_000.0) as usize;
        for secs in lengths {
            let to = (from + (secs * 16_000.0) as usize).min(samples.len());
            let mut piece = samples[from..to].to_vec();
            // Optional: noise of +/- this many 16-bit steps added first, to see how much the output depends on near-constant channels.
            if let Some(lsb) = std::env::var("NEXQ_EVAL_DITHER_LSB").ok().and_then(|v| v.parse::<f32>().ok()) {
                let mut seed = 12345u32;
                for x in piece.iter_mut() {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    *x += ((seed >> 8) as f32 / 16_777_216.0 * 2.0 - 1.0) * lsb / 32768.0;
                }
            }
            // Optional: this many seconds of quiet (zeros, or noise of +/- NEXQ_EVAL_PAD_NOISE_LSB steps) in front and behind.
            let secs_env = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
            let noise = secs_env("NEXQ_EVAL_PAD_NOISE_LSB") as f32;
            let pad = |seconds: f64, seed: u32| -> Vec<f32> {
                let mut seed = seed;
                (0..(seconds * 16_000.0) as usize)
                    .map(|_| {
                        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                        ((seed >> 8) as f32 / 16_777_216.0 * 2.0 - 1.0) * noise / 32768.0
                    })
                    .collect()
            };
            let mut padded = pad(secs_env("NEXQ_EVAL_PAD_FRONT_S"), 1);
            padded.extend_from_slice(&piece);
            padded.extend(pad(secs_env("NEXQ_EVAL_PAD_BACK_S"), 2));
            let piece = padded;
            let tokens = recognize(&mut encoder, &mut decoder, &mut joiner, &features, &piece, blank).unwrap();
            let text = crate::stt::local::buffered::text(&words(&tokens, &vocab, SUBSAMPLING, 0, piece.len()));
            let (frames, raw) = features.extract(&piece, false);
            let stds: Vec<f64> = raw
                .chunks_exact(frames)
                .map(|c| {
                    let mean = c.iter().map(|&x| x as f64).sum::<f64>() / frames as f64;
                    (c.iter().map(|&x| (x as f64 - mean).powi(2)).sum::<f64>() / (frames - 1) as f64).sqrt()
                })
                .collect();
            let low = stds.iter().filter(|&&s| s < 0.1).count();
            let min_std = stds.iter().cloned().fold(f64::MAX, f64::min);
            println!("[{at:.1} s + {secs:.1} s] {} words (channels with std < 0.1: {low}, min std {min_std:.4}): {text}", text.split_whitespace().count());
        }
    }

    /// The tests below tell the words of a decode by their text only.
    fn recognize_robust(
        samples: &[f32], final_pass: bool, retry: Retry, mut decode: impl FnMut(&[f32], f64) -> Result<String, String>,
    ) -> Result<String, String> {
        let said = |text: String| text.split_whitespace().map(|word| Word { text: word.into(), start: 0, end: 0 }).collect();
        super::recognize_robust(samples, samples.len(), final_pass, retry, |piece, quiet| decode(piece, quiet).map(said))
            .map(|words| crate::stt::local::buffered::text(&words))
    }

    fn seconds(secs: f64) -> Vec<f32> {
        vec![0.1; (secs * 16_000.0) as usize]
    }

    #[test]
    fn a_decode_that_wrote_a_sentence_is_not_repeated() {
        let mut calls = 0;
        let text: String = recognize_robust(&seconds(10.0), true, Retry::Everything, |_, _| {
            calls += 1;
            Ok("one two three four five six seven eight nine ten".into())
        })
        .unwrap();
        assert_eq!((calls, text.as_str()), (1, "one two three four five six seven eight nine ten"));
    }

    #[test]
    fn a_collapsed_decode_is_retried_with_quiet_around_the_audio_and_the_better_text_wins() {
        let audio = seconds(15.0);
        let mut lengths = Vec::new();
        let text: String = recognize_robust(&audio, true, Retry::Everything, |piece, _| {
            lengths.push(piece.len());
            Ok(if lengths.len() == 1 { "and to be".into() } else { "god as a direct consequence of the sin which man thus punished had given her a lovely child".into() })
        })
        .unwrap();
        assert!(text.starts_with("god as a direct"));
        assert_eq!(lengths.len(), 2, "the first retry fixed it, so there is no second");
        assert_eq!(lengths[1], audio.len() + 9_600, "0.3 s in front and behind");
    }

    #[test]
    fn when_every_attempt_collapses_the_longest_text_is_kept_after_three_decodes_at_most() {
        let mut calls = 0;
        let text: String = recognize_robust(&seconds(15.0), true, Retry::Everything, |_, _| {
            calls += 1;
            Ok(["a b", "", "a b c d"][calls - 1].to_string())
        })
        .unwrap();
        assert_eq!((calls, text.as_str()), (3, "a b c d"));
    }

    #[test]
    fn short_audio_and_one_or_two_made_up_words_are_never_retried_or_taken() {
        let mut calls = 0;
        assert_eq!(recognize_robust(&seconds(3.0), true, Retry::Everything, |_, _| { calls += 1; Ok(String::new()) }).unwrap(), "");
        assert_eq!(calls, 1);
        let mut calls = 0;
        let text: String = recognize_robust(&seconds(8.0), true, Retry::Everything, |_, _| { calls += 1; Ok(if calls == 1 { String::new() } else { "thank you".into() }) }).unwrap();
        assert_eq!((calls, text.as_str()), (3, ""), "two words from the padded audio are not a recovery");
    }

    #[test]
    fn with_finals_only_a_partial_decodes_once_and_a_five_second_final_up_to_three_times() {
        let count = |final_pass: bool, retry: Retry| {
            let mut calls = 0;
            let text: String = recognize_robust(&seconds(5.0), final_pass, retry, |_, _| { calls += 1; Ok(String::new()) }).unwrap();
            assert_eq!(text, "");
            calls
        };
        assert_eq!(count(false, Retry::FinalsOnly), 1, "a partial is never retried");
        assert_eq!(count(true, Retry::FinalsOnly), 3, "a final retries twice");
        assert_eq!(count(false, Retry::Everything), 3);
        assert_eq!(count(true, Retry::Off), 1);
        assert_eq!(count(false, Retry::Off), 1);
    }

    #[test]
    fn a_final_that_recovers_on_the_first_retry_stops_there() {
        let mut calls = 0;
        let text: String = recognize_robust(&seconds(5.0), true, Retry::FinalsOnly, |_, _| {
            calls += 1;
            Ok(if calls == 1 { String::new() } else { "this is a whole sentence of speech".into() })
        })
        .unwrap();
        assert_eq!((calls, text.as_str()), (2, "this is a whole sentence of speech"));
    }

    #[test]
    fn a_failed_retry_keeps_the_first_text() {
        let mut calls = 0;
        let text: String = recognize_robust(&seconds(8.0), true, Retry::Everything, |_, _| {
            calls += 1;
            if calls == 1 { Ok("hello there".into()) } else { Err("boom".into()) }
        })
        .unwrap();
        assert_eq!(text, "hello there");
    }

    #[test]
    fn encoder_channels_are_gathered_at_one_time_step() {
        let mut frame = vec![0.0; 3];
        gather_encoder_frame(&[1.0, 2.0, 10.0, 20.0, 100.0, 200.0], 2, 1, &mut frame);
        assert_eq!(frame, [2.0, 20.0, 200.0]);
        assert_eq!(joiner_shape(1024), [1, 1024, 1]);
    }

    #[test]
    fn duration_logits_are_not_tokens_and_zero_duration_can_emit_again() {
        assert_eq!(tdt_step(&[0.0, 3.0, 1.0, 100.0, 2.0, 0.0, 0.0, 0.0], 3, 2, 0).unwrap(), (1, 0));
        assert_eq!(tdt_step(&[0.0, 1.0, 3.0, 100.0, 2.0, 0.0, 0.0, 0.0], 3, 2, 0).unwrap(), (2, 1));
        assert_eq!(tdt_step(&[0.0, 3.0, 1.0, 100.0, 2.0, 0.0, 0.0, 0.0], 3, 2, 4).unwrap(), (1, 1));
        assert_eq!(tdt_step(&[0.0, 3.0, 1.0, 2.0, 0.0, 100.0, 0.0, 0.0], 3, 2, 0).unwrap(), (1, 2));
    }

}
