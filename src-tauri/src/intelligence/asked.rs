//! What an answer is about: the user's own words, or a question the other side
//! asked. The model is told which, and gets the question once.

/// Said with a question from the other side: it comes from speech recognition.
pub const HEARD_NOTE: &str = "The other side asked this. It was heard by speech recognition, so it may be cut short or misheard. Work out silently from the transcript what they meant; do not restate or complete the question.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// The user typed it, or picked the transcript lines it is about.
    ByUser(String),
    /// Heard from the other side.
    ByThem(String),
}

impl Asked {
    /// What the request is about. The user's own words come before a question
    /// from the other side.
    pub fn choose(typed: Option<String>, heard: Option<String>) -> Option<Self> {
        let given = |text: Option<String>| text.filter(|text| !text.trim().is_empty());
        given(typed)
            .map(Self::ByUser)
            .or_else(|| given(heard).map(Self::ByThem))
    }

    pub fn text(&self) -> &str {
        match self {
            Self::ByUser(text) | Self::ByThem(text) => text,
        }
    }

    pub fn by_user(&self) -> Option<&str> {
        match self {
            Self::ByUser(text) => Some(text),
            Self::ByThem(_) => None,
        }
    }

    pub fn by_them(&self) -> Option<&str> {
        match self {
            Self::ByThem(text) => Some(text),
            Self::ByUser(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_users_words_come_before_the_other_sides() {
        let some = |text: &str| Some(text.to_string());
        assert_eq!(Asked::choose(some("typed"), some("card")), Some(Asked::ByUser("typed".into())));
        assert_eq!(Asked::choose(some(" "), some("card")), Some(Asked::ByThem("card".into())));
        assert_eq!(Asked::choose(None, some(" ")), None);
    }
}
