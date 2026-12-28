//! What a question is searched by: its words for the keyword search, and the
//! talk before it when it does not stand on its own.

/// Words that say nothing about the subject. They are in every document, so a
/// keyword search by them finds anything.
const STOP_WORDS: &[&str] = &[
    // English
    "a", "about", "after", "all", "am", "an", "and", "any", "are", "aren", "as", "at", "be", "been", "before", "being",
    "but", "by", "can", "could", "couldn", "describe", "did", "didn", "do", "does", "doesn", "don", "ever", "for", "from",
    "had", "hadn", "has", "hasn", "have", "haven", "having", "he", "her", "him", "his", "how", "i", "if", "in", "into",
    "is", "isn", "it", "its", "just", "may", "me", "might", "more", "most", "my", "no", "not", "of", "on", "or", "other",
    "our", "out", "over", "own", "same", "shall", "she", "should", "shouldn", "so", "some", "such", "tell", "than", "that",
    "the", "their", "them", "then", "there", "these", "they", "this", "those", "to", "too", "up", "us", "very", "was",
    "wasn", "we", "were", "weren", "what", "when", "where", "which", "who", "whom", "why", "will", "with", "won", "would",
    "wouldn", "you", "your", "yours",
    // Russian
    "а", "без", "был", "была", "были", "было", "быть", "в", "вам", "вас", "ваш", "ваша", "ваше", "ваши", "во", "вот", "вы",
    "где", "да", "для", "до", "его", "ее", "её", "если", "есть", "же", "за", "и", "из", "или", "их", "к", "как", "какая",
    "какие", "какой", "когда", "кто", "ли", "мне", "мы", "на", "над", "не", "нет", "но", "о", "об", "он", "она", "они",
    "от", "по", "почему", "при", "про", "расскажите", "с", "со", "так", "такой", "там", "то", "тоже", "у", "уже", "что",
    "чтобы", "чем", "эта", "эти", "это", "этот", "я",
    // Ukrainian
    "або", "але", "був", "була", "були", "було", "бути", "вас", "ваша", "ваше", "ваші", "ви", "від", "він", "вона", "вони",
    "де", "для", "є", "з", "за", "зі", "й", "його", "її", "їх", "коли", "ми", "мені", "ні", "розкажіть", "та", "так", "те",
    "ти", "у", "хто", "це", "цей", "ці", "ця", "чи", "чому", "що", "щоб", "як", "яка", "який", "які", "і",
];

/// Words that point back at something said before.
const POINTERS: &[&str] = &[
    "it", "its", "that", "this", "they", "them", "their", "there", "these", "those", "he", "she", //
    "это", "этого", "этому", "этим", "этом", "эту", "этот", "эти", "этих", "он", "она", "оно", "они", "его", "ее", "её", "их",
    "им", "ним", "них", "там", "тот", "той", "том", //
    "це", "цього", "цьому", "цим", "цю", "цей", "ці", "цих", "він", "вона", "воно", "вони", "його", "її", "їх", "ним", "них",
    "той", "тому",
];

/// First words of a question that goes on from the one before.
const LINKS: &[&str] = &["and", "but", "so", "also", "а", "и", "но", "і", "й", "але", "та"];

/// A question with fewer words rarely stands on its own.
const FEW_WORDS: usize = 5;

/// A word without the marks around it and without what follows an apostrophe: `What's` is `what`.
fn bare(word: &str) -> String {
    let word = word.trim_matches(|c: char| !c.is_alphanumeric());
    word.split(['\'', '’']).next().unwrap_or_default().to_lowercase()
}

/// The words of `text` worth a keyword search, as they are written.
pub fn keywords(text: &str) -> Vec<&str> {
    text.split_whitespace()
        .filter(|word| {
            let bare = bare(word);
            !bare.is_empty() && !STOP_WORDS.contains(&bare.as_str())
        })
        .collect()
}

/// Whether a question needs the talk before it to be understood:
/// "And what results did you achieve?", "What did you use to build it?".
pub fn is_follow_up(question: &str) -> bool {
    let words: Vec<String> = question.split_whitespace().map(bare).filter(|word| !word.is_empty()).collect();
    words.len() < FEW_WORDS
        || words.first().is_some_and(|word| LINKS.contains(&word.as_str()))
        || words.iter().any(|word| POINTERS.contains(&word.as_str()))
}

/// What to search for: the question, and with it the recent talk for a
/// follow-up. Without a question the talk is all there is.
pub fn search_texts(question: Option<&str>, talk: &str) -> Vec<String> {
    let given = |text: &str| !text.trim().is_empty();
    match question.filter(|question| given(question)) {
        Some(question) if given(talk) && is_follow_up(question) => {
            vec![question.to_string(), format!("{question}\n\n{talk}")]
        }
        Some(question) => vec![question.to_string()],
        None if given(talk) => vec![talk.to_string()],
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_words_of_the_subject_are_searched() {
        assert_eq!(keywords("What's your experience with Node.js, C++ and AWS?"), ["experience", "Node.js,", "C++", "AWS?"]);
        assert_eq!(keywords("Какой у вас опыт с Kafka?"), ["опыт", "Kafka?"]);
        assert!(keywords("How do you do that?").is_empty());
        assert!(keywords(" ? - ").is_empty());
    }

    #[test]
    fn a_question_that_points_back_is_a_follow_up() {
        for question in [
            "And what results did you achieve?",
            "What technologies did you use to build it?",
            "Is that negotiable?",
            "What was your role?",
            "А какие результаты вы получили в итоге?",
            "Какие технологии вы использовали, чтобы его построить?",
        ] {
            assert!(is_follow_up(question), "{question}");
        }
        for question in [
            "How many database migrations did you personally write?",
            "What was your biggest mistake at work?",
            "Какие базы данных вы использовали в проектах?",
        ] {
            assert!(!is_follow_up(question), "{question}");
        }
    }

    #[test]
    fn the_talk_joins_only_a_follow_up() {
        let whole = "How many database migrations did you personally write?";
        assert_eq!(search_texts(Some(whole), "talk"), [whole]);
        assert_eq!(search_texts(Some("What about GCP?"), "talk"), ["What about GCP?", "What about GCP?\n\ntalk"]);
        assert_eq!(search_texts(Some("What about GCP?"), " "), ["What about GCP?"]);
        assert_eq!(search_texts(None, "talk"), ["talk"]);
        assert!(search_texts(Some(" "), "").is_empty());
    }
}
