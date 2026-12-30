//! ONNX sessions and token tables, as every ONNX model here needs them.

use std::collections::HashMap;

/// Where a session runs its operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOn {
    Processor { threads: usize },
    VideoCard,
}

/// Load an ORT session from a file.
pub fn load_session(path: &std::path::Path, run_on: RunOn) -> Result<ort::session::Session, String> {
    let filename = path.file_name().unwrap_or_default().to_string_lossy();

    crate::ort_runtime::ensure_loaded()?;
    let builder = ort::session::Session::builder().map_err(|e| format!("Session builder error: {}", e))?;
    let mut builder = match run_on {
        RunOn::Processor { threads } => builder.with_intra_threads(threads).map_err(|e| format!("Thread config error: {}", e))?,
        RunOn::VideoCard => super::video_card::add_to(builder)?,
    };
    let session = builder.commit_from_file(path).map_err(|e| format!("Failed to load {}: {}", filename, e))?;

    log::info!(
        "Loaded {} ({} inputs, {} outputs, {:?})",
        filename,
        session.inputs().len(),
        session.outputs().len(),
        run_on,
    );
    Ok(session)
}

/// Load tokens from tokens.txt. Format: one token per line, either
/// "token_text id" or just "token_text" (index = line number).
pub fn load_tokens(path: &std::path::Path) -> Result<HashMap<i64, String>, String> {
    use std::io::{BufRead, BufReader};

    let file = std::fs::File::open(path)
        .map_err(|e| format!("Failed to open tokens file: {}", e))?;
    let reader = BufReader::new(file);

    let mut tokens = HashMap::new();
    for (idx, line) in reader.lines().enumerate() {
        let line = line.map_err(|e| format!("Failed to read tokens line: {}", e))?;
        let line = line.trim().to_string();
        if line.is_empty() {
            continue;
        }

        // Try "token_text id" format first
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 2 {
            if let Ok(id) = parts.last().unwrap().parse::<i64>() {
                let text = parts[..parts.len() - 1].join(" ");
                tokens.insert(id, text);
                continue;
            }
        }
        // Fallback: line number is the ID
        tokens.insert(idx as i64, line);
    }

    Ok(tokens)
}

/// State tensor that can be f32, i32, or i64 (matching model expectations).
pub enum StateTensor {
    F32(ndarray::ArrayD<f32>),
    I32(ndarray::ArrayD<i32>),
    I64(ndarray::ArrayD<i64>),
}

pub fn argmax(values: &[f32]) -> usize {
    values.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map(|x| x.0).unwrap_or(0)
}

/// SentencePiece pieces to text: `▁` is a space, `<...>` pieces are dropped.
pub fn decode_tokens(ids: &[i64], vocab: &HashMap<i64, String>) -> String {
    let mut text = String::new();
    for id in ids {
        if let Some(piece) = vocab.get(id) {
            if !piece.starts_with('<') {
                text.extend(piece.chars().map(|c| if c == '▁' { ' ' } else { c }));
            }
        }
    }
    text.trim().to_owned()
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentencepiece_preserves_case_spaces_and_unicode() {
        let vocab = HashMap::from([(0, "<unk>".into()), (1, "▁Hello".into()), (2, ",".into()), (3, "▁café".into()), (4, "!".into()), (5, "<blk>".into())]);
        assert_eq!(decode_tokens(&[1, 2, 3, 4], &vocab), "Hello, café!");
    }

    #[test]
    fn argmax_picks_the_largest_value_index() {
        assert_eq!(argmax(&[0.5, 2.0, 1.0]), 1);
        assert_eq!(argmax(&[]), 0);
    }
}
