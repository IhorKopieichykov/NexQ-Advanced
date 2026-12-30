//! Local speaker diarization ("Tell speakers apart on this PC").
//!
//! A speaker embedding model (3D-Speaker CAM++, ONNX, run on our own ONNX
//! Runtime) turns each utterance of the remote side into a voiceprint;
//! clustering groups the voiceprints into people. Live, an incremental
//! clusterer names speakers as they talk; after the meeting, the whole
//! recording is clustered again with hindsight.

pub mod apply;
pub mod assign;
pub mod clips;
pub mod cluster;
pub mod embedder;
#[cfg(test)]
mod eval;
#[cfg(test)]
mod eval_memory;
pub mod fbank;
pub mod joins;
pub mod live;
pub mod live_names;
pub mod memory;
pub mod offline;
pub mod past;
pub mod pipeline;
pub mod post;
pub mod review;
pub mod session;
pub mod tags;
pub mod timeline;
#[cfg(test)]
mod validate_real;
pub mod voiceprint;
