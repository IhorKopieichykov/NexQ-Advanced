//! The part of a TDT model that turns encoder frames into tokens, in the two shapes it is
//! exported in. Both are small and run on the processor.

use std::path::Path;

use ort::session::Session;
use ort::value::{DynValue, Tensor, TensorRef, ValueType};

use crate::stt::local::runtime::onnx::{load_session, RunOn};

/// Knows the tokens written so far, one recognition at a time.
pub trait Decoder: Send {
    /// Begins a recognition.
    fn start(&mut self, blank: i32) -> Result<(), String>;
    /// The scores of the next token and of its duration, given an encoder frame.
    fn scores(&mut self, frame: &[f32], scores: &mut Vec<f32>) -> Result<(), String>;
    /// The token those scores gave is written (blank isn't).
    fn write(&mut self, token: i32) -> Result<(), String>;
}

type States = [DynValue; 2];

/// States of zeros for the state inputs, which come after `others` other ones.
fn empty_states(session: &Session, others: usize) -> Result<States, String> {
    let mut states = Vec::new();
    for input in session.inputs().iter().skip(others) {
        let ValueType::Tensor { shape, .. } = input.dtype() else { return Err("NeMo decoder state is not a tensor".into()) };
        let shape: Vec<usize> = shape.iter().map(|&n| n.max(1) as usize).collect();
        let size = shape.iter().product();
        states.push(Tensor::from_array((shape, vec![0.0f32; size])).map_err(|e| e.to_string())?.into_dyn());
    }
    states.try_into().map_err(|_| "NeMo decoder requires hidden and cell state inputs".into())
}

fn copy_scores(output: &DynValue, scores: &mut Vec<f32>) -> Result<(), String> {
    let (_, values) = output.try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
    scores.clear();
    scores.extend_from_slice(values);
    Ok(())
}

/// Decoder and joiner as two graphs, as sherpa-onnx exports them.
pub struct Split {
    decoder: Session,
    joiner: Session,
    prediction: Option<Prediction>,
}

struct Prediction {
    embedding: DynValue,
    states: States,
}

impl Split {
    pub fn load(decoder: &Path, joiner: &Path, threads: usize) -> Result<Self, String> {
        let run_on = RunOn::Processor { threads };
        Ok(Self { decoder: load_session(decoder, run_on)?, joiner: load_session(joiner, run_on)?, prediction: None })
    }

    fn predict(&mut self, token: i32, states: &States) -> Result<(), String> {
        let (targets, length) = ([token], [1i32]);
        let targets = TensorRef::from_array_view(([1, 1], &targets[..])).map_err(|e| e.to_string())?;
        let length = TensorRef::from_array_view(([1], &length[..])).map_err(|e| e.to_string())?;
        let outputs = self.decoder.run(ort::inputs![targets, length, &states[0], &states[1]]).map_err(|e| format!("NeMo decoder: {e}"))?;
        let mut outputs = outputs.into_iter().map(|(_, value)| value);
        let embedding = outputs.next().ok_or("NeMo decoder missing embedding")?;
        outputs.next().ok_or("NeMo decoder missing lengths")?;
        let states = [
            outputs.next().ok_or("NeMo decoder missing hidden state")?,
            outputs.next().ok_or("NeMo decoder missing cell state")?,
        ];
        if outputs.next().is_some() {
            return Err("NeMo decoder returned extra states".into());
        }
        self.prediction = Some(Prediction { embedding, states });
        Ok(())
    }
}

const NOT_STARTED: &str = "The decoder wasn't started";

impl Decoder for Split {
    fn start(&mut self, blank: i32) -> Result<(), String> {
        let states = empty_states(&self.decoder, 2)?;
        self.predict(blank, &states)
    }

    fn scores(&mut self, frame: &[f32], scores: &mut Vec<f32>) -> Result<(), String> {
        let prediction = self.prediction.as_ref().ok_or(NOT_STARTED)?;
        let frame = TensorRef::from_array_view(([1, frame.len(), 1], frame)).map_err(|e| e.to_string())?;
        let outputs = self.joiner.run(ort::inputs![frame, &prediction.embedding]).map_err(|e| format!("NeMo joiner: {e}"))?;
        copy_scores(&outputs[0], scores)
    }

    fn write(&mut self, token: i32) -> Result<(), String> {
        let prediction = self.prediction.take().ok_or(NOT_STARTED)?;
        self.predict(token, &prediction.states)
    }
}

/// Decoder and joiner as one graph, as NeMo exports them. It gives the states after the last
/// token with every frame; they only count once the next token is written.
pub struct Joint {
    session: Session,
    last: i32,
    states: Option<States>,
    next: Option<States>,
}

impl Joint {
    pub fn load(path: &Path, threads: usize) -> Result<Self, String> {
        let session = load_session(path, RunOn::Processor { threads })?;
        Ok(Self { session, last: 0, states: None, next: None })
    }
}

impl Decoder for Joint {
    fn start(&mut self, blank: i32) -> Result<(), String> {
        self.states = Some(empty_states(&self.session, 3)?);
        (self.last, self.next) = (blank, None);
        Ok(())
    }

    fn scores(&mut self, frame: &[f32], scores: &mut Vec<f32>) -> Result<(), String> {
        let states = self.states.as_ref().ok_or(NOT_STARTED)?;
        let (targets, length) = ([self.last], [1i32]);
        let mut outputs = self
            .session
            .run(ort::inputs![
                "encoder_outputs" => TensorRef::from_array_view(([1, frame.len(), 1], frame)).map_err(|e| e.to_string())?,
                "targets" => TensorRef::from_array_view(([1, 1], &targets[..])).map_err(|e| e.to_string())?,
                "target_length" => TensorRef::from_array_view(([1], &length[..])).map_err(|e| e.to_string())?,
                "input_states_1" => &states[0],
                "input_states_2" => &states[1],
            ])
            .map_err(|e| format!("NeMo decoder: {e}"))?;
        copy_scores(&outputs["outputs"], scores)?;
        let mut state = |name: &str| outputs.remove(name).ok_or_else(|| format!("NeMo decoder missing {name}"));
        self.next = Some([state("output_states_1")?, state("output_states_2")?]);
        Ok(())
    }

    fn write(&mut self, token: i32) -> Result<(), String> {
        self.states = Some(self.next.take().ok_or(NOT_STARTED)?);
        self.last = token;
        Ok(())
    }
}
