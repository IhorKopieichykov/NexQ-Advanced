//! Whether the speaker has finished their thought, judged by how it sounds:
//! Smart Turn v3.2 (BSD 2-Clause, Daily/Pipecat) in the Speech Core export, which
//! takes the plain audio. Like Silero, the model is compiled into the binary.

use ort::session::Session;
use ort::value::TensorRef;

/// The model hears the last 8 s of the turn.
pub const WINDOW: usize = 8 * 16_000;
/// Probability from which the turn counts as finished.
pub const FINISHED: f32 = 0.5;

static MODEL: &[u8] = include_bytes!("../../../../resources/smart_turn_v3_2_int8.onnx");

pub trait TurnEnd: Send {
    /// The probability that whoever says `turn` (16 kHz mono) has finished.
    fn finished(&mut self, turn: &[f32]) -> Result<f32, String>;
}

pub struct SmartTurn {
    session: Session,
    window: Vec<f32>,
}

impl SmartTurn {
    pub fn load() -> Result<Self, String> {
        crate::ort_runtime::ensure_loaded()?;
        let session = Session::builder()
            .map_err(|e| format!("Smart Turn session builder: {e}"))?
            .with_intra_threads(2)
            .map_err(|e| format!("Smart Turn thread config: {e}"))?
            .commit_from_memory(MODEL)
            .map_err(|e| format!("Smart Turn model: {e}"))?;
        Ok(Self { session, window: vec![0.0; WINDOW] })
    }
}

impl TurnEnd for SmartTurn {
    fn finished(&mut self, turn: &[f32]) -> Result<f32, String> {
        // A shorter turn has silence in front.
        let turn = &turn[turn.len().saturating_sub(WINDOW)..];
        let (silence, speech) = self.window.split_at_mut(WINDOW - turn.len());
        silence.fill(0.0);
        speech.copy_from_slice(turn);
        let audio = TensorRef::from_array_view(([1, WINDOW], &self.window[..])).map_err(|e| e.to_string())?;
        let outputs = self.session.run(ort::inputs!["audio" => audio]).map_err(|e| format!("Smart Turn inference: {e}"))?;
        let (_, probability) = outputs["probability"].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
        probability.first().copied().filter(|p| p.is_finite()).ok_or_else(|| "Smart Turn returned no probability".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bundled speed-check clip: read English, a sentence at its end.
    #[test]
    fn a_whole_sentence_is_finished_and_half_of_one_is_not() {
        let mut model = match SmartTurn::load() {
            Ok(model) => model,
            Err(e) if std::env::var_os("NEXQ_REQUIRE_ORT").is_none() => {
                eprintln!("skipped: {e}");
                return;
            }
            Err(e) => panic!("{e}"),
        };
        let mut clip = hound::WavReader::new(&include_bytes!("../../../../resources/speed_check_clip.wav")[..]).unwrap();
        let audio: Vec<f32> = clip.samples::<i16>().map(|s| s.unwrap() as f32 / 32768.0).collect();
        let whole = model.finished(&audio).unwrap();
        let half = model.finished(&audio[..audio.len() - 16_000 * 3]).unwrap();
        assert!(whole >= FINISHED && half < whole, "whole {whole}, cut off {half}");
        assert!(model.finished(&[]).is_ok(), "no audio at all is no error");
    }
}
