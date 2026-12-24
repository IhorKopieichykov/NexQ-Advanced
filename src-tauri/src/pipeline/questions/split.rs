//! Where a text's sentences are: `sentencex` plus the rules speech transcripts
//! need. The only place that knows the library.

use std::ops::Range;

use sentencex::get_sentence_boundaries;

/// A period after one of these doesn't end a sentence.
const ABBREVIATIONS: &[&str] = &["напр.", "т. е.", "т.е.", "вул.", "буд.", "ул.", "просп.", "інж."];

/// Words the library takes for abbreviations that do end a sentence before a
/// capital letter.
const SENTENCE_ENDS: &[&str] = &["б", "me"];

/// The sentences of `text` in order, as trimmed byte ranges.
pub(super) fn split(text: &str) -> Vec<Range<usize>> {
    let mut sentences = Vec::new();
    let mut start = 0;
    for boundary in get_sentence_boundaries(language(text), text) {
        let end = boundary.end_byte;
        if !continues(&text[start..end], &text[end..]) {
            push(text, start..end, &mut sentences);
            start = end;
        }
    }
    push(text, start..text.len(), &mut sentences);
    sentences
}

fn language(text: &str) -> &'static str {
    let mut cyrillic = false;
    for c in text.chars().flat_map(char::to_lowercase) {
        if matches!(c, 'і' | 'ї' | 'є' | 'ґ') {
            return "uk";
        }
        cyrillic |= ('\u{400}'..='\u{52f}').contains(&c);
    }
    if cyrillic {
        "ru"
    } else {
        "en"
    }
}

/// Whether the sentence goes on after the boundary the library found.
fn continues(before: &str, after: &str) -> bool {
    // Nothing between the two: ".NET", "ASP.NET".
    let glued = !after.is_empty() && !before.ends_with(char::is_whitespace) && !after.starts_with(char::is_whitespace);
    let lower = before.trim_end().to_lowercase();
    let abbreviated = ABBREVIATIONS.iter().any(|abbreviation| {
        lower
            .strip_suffix(abbreviation)
            .is_some_and(|head| !head.ends_with(char::is_alphabetic))
    });
    glued || abbreviated
}

/// Add `range`, cut further after the [`SENTENCE_ENDS`] inside it.
fn push(text: &str, range: Range<usize>, sentences: &mut Vec<Range<usize>>) {
    let mut start = range.start;
    for (at, _) in text[range.clone()].match_indices('.') {
        let end = range.start + at + 1;
        let word = text[start..end - 1].rsplit(|c: char| !c.is_alphabetic()).next();
        let rest = &text[end..range.end];
        if word.is_some_and(|word| SENTENCE_ENDS.contains(&word))
            && rest.starts_with(char::is_whitespace)
            && rest.trim_start().starts_with(char::is_uppercase)
        {
            push_trimmed(text, start..end, sentences);
            start = end;
        }
    }
    push_trimmed(text, start..range.end, sentences);
}

fn push_trimmed(text: &str, range: Range<usize>, sentences: &mut Vec<Range<usize>>) {
    let piece = &text[range.clone()];
    let start = range.start + (piece.len() - piece.trim_start().len());
    let end = start + piece.trim().len();
    if start < end {
        sentences.push(start..end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sentences(text: &str) -> Vec<&str> {
        split(text).into_iter().map(|range| &text[range]).collect()
    }

    #[test]
    fn each_language_splits_into_its_sentences() {
        for expected in [
            ["How do you store data?", "Tell me about caching."],
            ["Как вы храните данные?", "Расскажите про кэш."],
            ["Досвід у вас є.", "Як ви зберігаєте дані?"],
        ] {
            assert_eq!(sentences(&expected.join(" ")), expected);
        }
    }

    #[test]
    fn dotted_names_and_abbreviations_stay_whole() {
        for text in [
            "We moved from .NET Framework to .NET 8.0 last year.",
            "We use Node.js and ASP.NET Core.",
            "Это брокер, т. е. очередь сообщений.",
            "Сравните, напр. Redis и Memcached.",
            "Офіс на вул. Шевченка, буд. 5.",
            "У команді є інж. Мельник.",
            "Це брокер, т. б. черга повідомлень.",
        ] {
            assert_eq!(sentences(text), [text]);
        }
    }

    #[test]
    fn words_that_only_look_like_abbreviations_end_a_sentence() {
        assert_eq!(
            sentences("Хотілося б хоча б. Ну добре."),
            ["Хотілося б хоча б.", "Ну добре."]
        );
        assert_eq!(
            sentences("A question from me. Can you?"),
            ["A question from me.", "Can you?"]
        );
    }

    #[test]
    fn text_without_punctuation_is_one_sentence() {
        assert_eq!(sentences("  как вы храните данные  "), ["как вы храните данные"]);
        assert!(sentences("   ").is_empty());
    }
}
