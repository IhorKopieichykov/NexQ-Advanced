//! Which word of a text became which word of its newer version.

/// For each word of `new`, the index of the word of `old` it came from: the
/// same word or one rewritten in its place. `None` for an added word.
pub(super) fn align(old: &[&str], new: &[&str]) -> Vec<Option<usize>> {
    // A growing transcript mostly keeps its start: only the rest needs comparing.
    let same = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let mut origin: Vec<Option<usize>> = (0..new.len()).map(|i| (i < same).then_some(i)).collect();
    let (old, new) = (&old[same..], &new[same..]);

    // Edit distance between every pair of prefixes.
    let width = new.len() + 1;
    let mut cost = vec![0usize; (old.len() + 1) * width];
    for i in 0..=old.len() {
        for j in 0..=new.len() {
            cost[i * width + j] = if i == 0 || j == 0 {
                i + j
            } else {
                let replaced = cost[(i - 1) * width + j - 1] + usize::from(old[i - 1] != new[j - 1]);
                let added = cost[i * width + j - 1] + 1;
                let dropped = cost[(i - 1) * width + j] + 1;
                replaced.min(added).min(dropped)
            };
        }
    }

    // Walk back. Calling a word added before calling it rewritten keeps a
    // rewritten word next to the words that stayed.
    let (mut i, mut j) = (old.len(), new.len());
    while i > 0 && j > 0 {
        let here = cost[i * width + j];
        let equal = old[i - 1] == new[j - 1] && here == cost[(i - 1) * width + j - 1];
        if !equal && here == cost[i * width + j - 1] + 1 {
            j -= 1;
        } else if equal || here == cost[(i - 1) * width + j - 1] + 1 {
            origin[same + j - 1] = Some(same + i - 1);
            (i, j) = (i - 1, j - 1);
        } else {
            i -= 1;
        }
    }
    origin
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(old: &str, new: &str) -> Vec<Option<usize>> {
        let words = |text: &str| text.split(' ').map(str::to_string).collect::<Vec<_>>();
        let (old, new) = (words(old), words(new));
        align(
            &old.iter().map(String::as_str).collect::<Vec<_>>(),
            &new.iter().map(String::as_str).collect::<Vec<_>>(),
        )
    }

    #[test]
    fn added_words_have_no_origin() {
        assert_eq!(run("a b", "a b c d"), [Some(0), Some(1), None, None]);
        assert_eq!(run("b c", "a b c"), [None, Some(0), Some(1)]);
    }

    #[test]
    fn a_rewritten_word_keeps_its_origin() {
        assert_eq!(run("a b c", "a x c"), [Some(0), Some(1), Some(2)]);
        assert_eq!(run("a b", "a c d e"), [Some(0), Some(1), None, None]);
    }

    #[test]
    fn a_dropped_word_is_skipped() {
        assert_eq!(run("a b c", "a c"), [Some(0), Some(2)]);
    }
}
