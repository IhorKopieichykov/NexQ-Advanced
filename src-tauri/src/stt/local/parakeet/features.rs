//! Log-mel features as the NeMo models were trained on them. Nemotron takes its
//! filters from here, too.

use rustfft::{num_complex::Complex, FftPlanner};
use std::sync::Arc;

fn normalize_features(features: &mut [f32], frames: usize) {
    for channel in features.chunks_exact_mut(frames) {
        let mean = channel.iter().map(|&x| x as f64).sum::<f64>() / frames as f64;
        let variance = channel.iter().map(|&x| (x as f64 - mean).powi(2)).sum::<f64>() / (frames - 1) as f64;
        let scale = variance.sqrt() + 1e-5;
        for value in channel {
            *value = ((*value as f64 - mean) / scale) as f32;
        }
    }
}

/// NeMo-family (Slaney mel scale) log-mel feature extractor, parametrized by
/// mel-channel count: 128 for the TDT encoder, 80 for the CTC encoder.
pub struct Features {
    num_mels: usize,
    filters: Vec<Vec<f32>>,
    window: Vec<f32>,
    fft: Arc<dyn rustfft::Fft<f32>>,
}

impl Features {
    /// The mel filter bank, one row per bin over the 257 FFT bins.
    pub fn filters(&self) -> &[Vec<f32>] {
        &self.filters
    }

    pub fn new(num_mels: usize) -> Self {
        let mel_max = 15.0 + (8000.0f64 / 1000.0).ln() / (6.4f64.ln() / 27.0);
        let points: Vec<f64> = (0..num_mels + 2).map(|i| {
            let mel = mel_max * i as f64 / (num_mels + 1) as f64;
            if mel < 15.0 { mel * 200.0 / 3.0 } else { 1000.0 * ((mel - 15.0) * (6.4f64.ln() / 27.0)).exp() }
        }).collect();
        let filters = (0..num_mels).map(|m| {
            let (left, center, right) = (points[m], points[m + 1], points[m + 2]);
            (0..257).map(|k| {
                let hz = k as f64 * 16000.0 / 512.0;
                (((hz - left) / (center - left)).min((right - hz) / (right - center)).max(0.0) * 2.0 / (right - left)) as f32
            }).collect()
        }).collect();
        let window = (0..400).map(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / 399.0).cos()) as f32).collect();
        Self { num_mels, filters, window, fft: FftPlanner::new().plan_fft_forward(512) }
    }

    /// Extract log-mel features. `normalize` applies the per-feature
    /// mean/variance normalization most NeMo exports expect; a model whose
    /// metadata declares no normalization (e.g. `normalize_type: "NA"`)
    /// wants the raw log-mel energies instead.
    pub fn extract(&self, samples: &[f32], normalize: bool) -> (usize, Vec<f32>) {
        let frames = samples.len() / 160;
        if frames < 2 { return (0, Vec::new()); }
        let mut features = vec![0.0; self.num_mels * frames];
        let mut spectrum = vec![Complex::new(0.0, 0.0); 512];
        let mut scratch = vec![Complex::new(0.0, 0.0); self.fft.get_inplace_scratch_len()];
        let mut power = [0.0f32; 257];
        for t in 0..frames {
            spectrum.fill(Complex::new(0.0, 0.0));
            for i in 0..400 {
                let index = (t * 160 + i) as isize - 200;
                if index >= 0 && (index as usize) < samples.len() {
                    let index = index as usize;
                    let value = samples[index] - if index > 0 { 0.97 * samples[index - 1] } else { 0.0 };
                    spectrum[i + 56].re = value * self.window[i];
                }
            }
            self.fft.process_with_scratch(&mut spectrum, &mut scratch);
            for (value, bin) in power.iter_mut().zip(&spectrum) { *value = bin.norm_sqr(); }
            for (m, filter) in self.filters.iter().enumerate() {
                let energy: f32 = filter.iter().zip(&power).map(|(a, b)| a * b).sum();
                features[m * frames + t] = (energy + 2.0f32.powi(-24)).ln();
            }
        }
        if normalize {
            normalize_features(&mut features, frames);
        }
        (frames, features)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_feature_normalization_uses_unbiased_variance() {
        let mut features = [1.0, 2.0, 3.0, 4.0, 4.0, 4.0];
        normalize_features(&mut features, 3);
        assert!((features[0] + 0.99999).abs() < 0.0001);
        assert!(features[1].abs() < 0.0001);
        assert!((features[2] - 0.99999).abs() < 0.0001);
        assert_eq!(&features[3..], &[0.0, 0.0, 0.0]);
    }

    #[test]
    fn silent_features_have_valid_frame_count_and_no_nan() {
        let (frames, features) = Features::new(128).extract(&vec![0.0; 16000], true);
        assert_eq!(frames, 100);
        assert_eq!(features.len(), 12800);
        assert!(features.iter().all(|&x| x == 0.0));
    }

    #[test]
    fn eighty_mel_features_keep_the_log_floor_without_normalization() {
        let floor = 2.0f32.powi(-24).ln();
        let (frames, raw) = Features::new(80).extract(&vec![0.0; 16000], false);
        assert_eq!(frames, 100);
        assert_eq!(raw.len(), 8000);
        assert!(raw.iter().all(|&x| x == floor));
        // The same silence, normalized per feature, is all zeros.
        let (_, normalized) = Features::new(80).extract(&vec![0.0; 16000], true);
        assert_eq!(normalized.len(), 8000);
        assert!(normalized.iter().all(|&x| x == 0.0));
    }
}
