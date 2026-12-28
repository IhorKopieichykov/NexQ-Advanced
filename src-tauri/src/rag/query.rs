//! What a question is searched by. Nothing here knows a language: the words
//! worth a keyword search are told by how rare they are in the index (see
//! `fts_store::telling_words`) and by the look of a name.

use std::sync::LazyLock;

use regex::Regex;

/// A word with what belongs to it: `Node.js`, `CI/CD`, `C++`.
static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\w[\w.+#/-]*[\w+#]|\w").expect("a valid pattern"));
/// A capital, a digit or a mark inside a word: `PostgreSQL`, `S3`, `C#`.
static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\w[\p{Lu}\d.+#]").expect("a valid pattern"));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Word<'a> {
    pub text: &'a str,
    /// Looks like the name of something: a technology, a company, a project.
    pub is_name: bool,
}

/// The words of `text` as they are written, each once.
pub fn words(text: &str) -> Vec<Word<'_>> {
    let mut words: Vec<Word> = Vec::new();
    for found in WORD.find_iter(text) {
        let word = found.as_str();
        // A capital says nothing at the start of a sentence, nor on a letter alone.
        let capital = word.chars().next().is_some_and(char::is_uppercase)
            && word.chars().nth(1).is_some()
            && !starts_sentence(&text[..found.start()]);
        let is_name = capital || NAME.is_match(word);
        match words.iter_mut().find(|known| known.text == word) {
            Some(known) => known.is_name |= is_name,
            None => words.push(Word { text: word, is_name }),
        }
    }
    words
}

/// Whether what comes after `before` starts a sentence, or a line `[Speaker]: …`.
fn starts_sentence(before: &str) -> bool {
    before
        .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '«' | '“' | '(' | '¿' | '¡'))
        .chars()
        .next_back()
        .is_none_or(|c| matches!(c, '.' | '!' | '?' | '…' | ':' | '[' | '。' | '！' | '？'))
}

/// What to search for: the question, and the question with the recent talk.
/// Whether the talk helped is seen by the results. Without a question the talk
/// is all there is.
pub fn search_texts(question: Option<&str>, talk: &str) -> Vec<String> {
    let given = |text: &str| !text.trim().is_empty();
    match question.filter(|question| given(question)) {
        Some(question) if given(talk) => vec![question.to_string(), format!("{question}\n\n{talk}")],
        Some(question) => vec![question.to_string()],
        None if given(talk) => vec![talk.to_string()],
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(text: &str) -> Vec<&str> {
        words(text).into_iter().filter(|word| word.is_name).map(|word| word.text).collect()
    }

    #[test]
    fn a_word_keeps_the_marks_that_belong_to_it() {
        let texts: Vec<&str> = words("What's Node.js, C++ and CI/CD?").iter().map(|word| word.text).collect();
        assert_eq!(texts, ["What", "s", "Node.js", "C++", "and", "CI/CD"]);
        assert!(words(" ? - ").is_empty());
        assert_eq!(words("why why").len(), 1);
    }

    #[test]
    fn names_are_told_by_their_look_in_any_language() {
        assert_eq!(names("In which projects did you use PostgreSQL?"), ["PostgreSQL"]);
        assert_eq!(names("Чи працювали ви з AWS у компанії Рога?"), ["AWS", "Рога"]);
        assert_eq!(names("Have you used node.js, C++ or .NET?"), ["node.js", "C++", "NET"]);
        assert_eq!(names("Kafka?"), Vec::<&str>::new(), "the first word has a capital anyway");
    }

    #[test]
    fn the_first_word_of_a_sentence_and_a_letter_alone_are_not_names() {
        assert_eq!(names("Okay. Let's move on. What did I do at Acme?"), ["Acme"]);
        assert_eq!(names("[Them]: Tell me more\n[You]: Yes, at Acme"), ["Acme"]);
    }

    #[test]
    fn the_talk_is_searched_with_the_question() {
        assert_eq!(search_texts(Some("What about GCP?"), "talk"), ["What about GCP?", "What about GCP?\n\ntalk"]);
        assert_eq!(search_texts(Some("What about GCP?"), " "), ["What about GCP?"]);
        assert_eq!(search_texts(None, "talk"), ["talk"]);
        assert!(search_texts(Some(" "), "").is_empty());
    }
}
