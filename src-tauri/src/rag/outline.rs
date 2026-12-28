//! Splits a document into sections by the shape of its lines, and the sections
//! into blocks for the search. Nothing here depends on the language: no word
//! lists, only marks, line lengths, capitals and repeats. The same text always
//! gives the same result.
//!
//! A block starts with the path of its section (`Experience > Acme > Shop`), so
//! that both the search and the model see what the text is about. A text
//! without any structure is cut by sentences.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionKind {
    /// The document itself.
    Root,
    Heading,
    /// A bold line of its own inside a Markdown section.
    Label,
    Question,
}

impl SectionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SectionKind::Root => "root",
            SectionKind::Heading => "heading",
            SectionKind::Label => "label",
            SectionKind::Question => "question",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    /// Text of the document.
    Block,
    /// What a section consists of: its introduction and the titles under it.
    Card,
}

impl BlockKind {
    pub fn as_str(self) -> &'static str {
        match self {
            BlockKind::Block => "block",
            BlockKind::Card => "card",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// Index of the parent in [`Outline::sections`]; none for the root.
    pub parent: Option<usize>,
    pub kind: SectionKind,
    /// Empty for the root.
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// Index of its section in [`Outline::sections`].
    pub section: usize,
    pub kind: BlockKind,
    pub text: String,
}

/// A document split up. Without any text there are no blocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outline {
    /// The root comes first, every parent before its children.
    pub sections: Vec<Section>,
    pub blocks: Vec<Block>,
}

/// Characters in a token, roughly.
const TOKEN_CHARS: usize = 4;
/// The least block limit that still leaves room for a path and some text.
const LEAST_LIMIT: usize = 32;

/// How often a label with a number ("Question 5:") repeats to mark sections, and
/// how many answered questions a text has to be split by them.
const LEAST_REPEATS: usize = 3;
/// The longest sentence (characters) taken for a question that opens a section.
const QUESTION_CHARS: usize = 250;
/// The longest part of a path (characters).
const PATH_PART_CHARS: usize = 120;

/// The line widths (90th percentile, characters) of a text wrapped by width.
const WRAPPED_WIDTHS: std::ops::RangeInclusive<usize> = 41..=160;
/// The share of that width a line reaches when the next one goes on from it.
const FULL_LINE: f64 = 0.65;

/// The longest line that can be a heading.
const HEADING_CHARS: usize = 90;
const HEADING_WORDS: usize = 12;
/// Short lines in a row beyond this are a list, not headings inside each other.
const HEADINGS_IN_A_ROW: usize = 6;
/// With a larger share of lines in capitals, capitals do not mark headings.
const MOST_CAPITALS: f64 = 0.4;

/// Ranks: a section goes inside the nearest one above with a lower rank.
/// Markdown levels take 10 to 60, plain headings 20 and up.
const RANK_CAPITALS: usize = 5;
const RANK_MARKDOWN: usize = 10;
const RANK_PLAIN: usize = 20;
const RANK_LABEL: usize = 70;
const RANK_QUESTION: usize = 90;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

static MARKDOWN_HEADING: LazyLock<Regex> = LazyLock::new(|| regex(r"^(#{1,6}) (.*)"));
static MARKDOWN_LABEL: LazyLock<Regex> = LazyLock::new(|| regex(r"^\*\*([^*]+?):?\*\*$"));
static BULLET: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*(?:[•●▪◦‣*\-–—]|\d{1,3}[.)])\s+"));
/// "Question 5: text": the repeated word is the first group.
static NUMBERED: LazyLock<Regex> = LazyLock::new(|| regex(r"^([^\W\d_][^\d:.!?\n]{0,30}?)\s*\d{1,3}\s*[:.)]\s*\S"));
/// "Role: text" at the start of a line.
static LABELLED: LazyLock<Regex> = LazyLock::new(|| regex(r"^[^\W\d_][^:.!?]{1,40}: "));
/// A line that is a label and its value; never a heading.
static LABEL_AND_VALUE: LazyLock<Regex> = LazyLock::new(|| regex(r"^[^:]{2,40}: \S"));
/// A line whose text does not go on in the next one.
static FINISHED: LazyLock<Regex> = LazyLock::new(|| regex(r#"[.!?…。！？:;]["»”)\]]*$"#));

fn chars(text: &str) -> usize {
    text.chars().count()
}

fn tokens(text: &str) -> usize {
    chars(text) / TOKEN_CHARS
}

/// The first `count` characters.
fn head(text: &str, count: usize) -> &str {
    text.char_indices().nth(count).map_or(text, |(end, _)| &text[..end])
}

fn is_question(sentence: &str) -> bool {
    sentence.trim_end().ends_with(['?', '？'])
}

fn is_table_row(line: &str) -> bool {
    line.contains('|')
}

/// Without Markdown marks and repeated spaces.
fn clean(text: &str) -> String {
    let plain = text.replace("**", "").replace("\\*", "").replace('`', "");
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The word that repeats with a number: `question` for "Question 5: Why?".
fn numbered_label(text: &str) -> Option<String> {
    NUMBERED.captures(text).map(|found| found[1].trim().to_lowercase())
}

/// The sentences of `text`. The full-width marks end one without a space after them.
fn sentences(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut start = 0;
    let mut rest = text.char_indices().peekable();
    while let Some((at, c)) = rest.next() {
        let ends = matches!(c, '.' | '!' | '?' | '。' | '！' | '？');
        let Some(&(_, next)) = rest.peek() else { break };
        let wide = matches!(c, '。' | '！' | '？') && next.is_alphanumeric();
        if ends && (next.is_whitespace() || wide) {
            found.push(&text[start..at + c.len_utf8()]);
            while rest.next_if(|(_, c)| c.is_whitespace()).is_some() {}
            start = rest.peek().map_or(text.len(), |(at, _)| *at);
        }
    }
    found.push(&text[start..]);
    found.retain(|sentence| !sentence.trim().is_empty());
    found
}

/// A line of the text as it was before it was wrapped by width.
#[derive(Debug, Clone)]
struct Line {
    text: String,
    /// Whether an empty line follows it.
    gap_after: bool,
}

/// The lines of the text, those wrapped by width joined back.
fn logical_lines(text: &str) -> Vec<Line> {
    let text = text.replace('\r', "");
    let raw: Vec<&str> = text.split('\n').map(str::trim_end).collect();
    let mut widths: Vec<usize> = raw.iter().filter(|line| !line.trim().is_empty()).map(|line| chars(line)).collect();
    widths.sort_unstable();
    let width = widths.get((widths.len() as f64 * 0.9) as usize).copied().unwrap_or(0);
    let wrapped = WRAPPED_WIDTHS.contains(&width);

    let mut lines: Vec<Line> = Vec::new();
    let mut gap = true;
    let mut previous_width = 0;
    for line in raw {
        let line = line.trim();
        let Some(first) = line.chars().next() else {
            gap = true;
            continue;
        };
        let opens = MARKDOWN_HEADING.is_match(line)
            || BULLET.is_match(line)
            || is_table_row(line)
            || numbered_label(line).is_some()
            || (first.is_uppercase() && LABELLED.is_match(line));
        if let Some(last) = lines.last_mut() {
            let goes_on = wrapped
                && !opens
                && previous_width as f64 >= FULL_LINE * width as f64
                && !FINISHED.is_match(&last.text)
                && !is_table_row(&last.text)
                // An empty line inside a sentence is a page break.
                && (!gap || first.is_lowercase());
            if goes_on {
                last.text.push(' ');
                last.text.push_str(line);
                previous_width = chars(line);
                gap = false;
                continue;
            }
            last.gap_after = gap;
        }
        lines.push(Line { text: line.to_string(), gap_after: true });
        previous_width = chars(line);
        gap = false;
    }
    lines
}

/// What opens a question section in this text.
enum Openers {
    None,
    /// These labels with a number.
    Numbered(HashSet<String>),
    /// Any question.
    Questions,
}

impl Openers {
    fn find(lines: &[Line]) -> Self {
        let all: Vec<&str> = lines.iter().flat_map(|line| sentences(&line.text)).collect();
        let mut repeats: HashMap<String, usize> = HashMap::new();
        for label in all.iter().filter_map(|sentence| numbered_label(sentence)) {
            *repeats.entry(label).or_default() += 1;
        }
        let labels: HashSet<String> =
            repeats.into_iter().filter(|(_, count)| *count >= LEAST_REPEATS).map(|(label, _)| label).collect();
        if !labels.is_empty() {
            return Openers::Numbered(labels);
        }
        let asked: Vec<bool> = all.iter().map(|sentence| short_question(sentence)).collect();
        // The last one has nothing after it.
        let answered = asked.windows(2).filter(|pair| pair[0] && !pair[1]).count();
        if answered >= LEAST_REPEATS { Openers::Questions } else { Openers::None }
    }

    fn opens(&self, sentence: &str) -> bool {
        match self {
            Openers::None => false,
            Openers::Numbered(labels) => numbered_label(sentence).is_some_and(|label| labels.contains(&label)),
            Openers::Questions => short_question(sentence),
        }
    }
}

fn short_question(sentence: &str) -> bool {
    is_question(sentence) && chars(sentence) <= QUESTION_CHARS
}

/// Puts every question that opens a section on a line of its own, with the
/// questions right after it.
fn split_at_questions(lines: Vec<Line>, openers: &Openers) -> Vec<Line> {
    if matches!(openers, Openers::None) {
        return lines;
    }
    let numbered = matches!(openers, Openers::Numbered(_));
    let mut out = Vec::new();
    for line in lines {
        let parts = sentences(&line.text);
        if parts.len() < 2 || line.text.starts_with('#') || !parts.iter().any(|part| openers.opens(part)) {
            out.push(line);
            continue;
        }
        let mut pieces: Vec<Vec<&str>> = Vec::new();
        let mut in_question = false;
        for part in parts {
            let opens = openers.opens(part);
            if numbered && in_question && !opens && is_question(part) {
                if let Some(piece) = pieces.last_mut() {
                    piece.push(part);
                }
                continue;
            }
            let new_piece = if opens { !in_question || numbered } else { in_question };
            match pieces.last_mut() {
                Some(piece) if !new_piece => piece.push(part),
                _ => pieces.push(vec![part]),
            }
            in_question = opens;
        }
        let last = pieces.len() - 1;
        out.extend(pieces.iter().enumerate().map(|(i, piece)| Line {
            text: piece.join(" "),
            gap_after: i == last && line.gap_after,
        }));
    }
    out
}

/// Whether a line has the shape of a heading: short, without the marks of a sentence.
fn heading_shape(line: &str) -> bool {
    chars(line) <= HEADING_CHARS
        && line.split_whitespace().count() <= HEADING_WORDS
        && !line.ends_with(['.', '!', ';', ',', '…'])
        && line.matches(", ").count() < 2
        && !line.starts_with('|')
        && !LABEL_AND_VALUE.is_match(line)
        && !BULLET.is_match(line)
        && line.chars().any(char::is_alphabetic)
}

fn in_capitals(line: &str) -> bool {
    line.to_uppercase() == line && line.to_lowercase() != line && chars(line) > 3
}

/// What a line opens.
#[derive(Debug, Clone)]
enum Mark {
    Section { kind: SectionKind, rank: usize, title: String },
    /// A short line of its own; its level depends on those around it.
    Plain(String),
}

fn marks(lines: &[Line], openers: &Openers) -> Vec<Option<Mark>> {
    let markdown = lines.iter().any(|line| MARKDOWN_HEADING.captures(&line.text).is_some_and(|m| !m[2].trim().is_empty()));
    let mut capitals: Vec<bool> =
        lines.iter().map(|line| !markdown && heading_shape(&line.text) && in_capitals(&line.text)).collect();
    if capitals.iter().filter(|is| **is).count() as f64 > MOST_CAPITALS * lines.len() as f64 {
        capitals.fill(false);
    }

    let mut marks: Vec<Option<Mark>> = vec![None; lines.len()];
    // From the end: a short line is a heading when a heading follows it.
    for i in (0..lines.len()).rev() {
        let text = lines[i].text.as_str();
        if let Some(found) = MARKDOWN_HEADING.captures(text) {
            let rank = found[1].len() * RANK_MARKDOWN;
            marks[i] = Some(Mark::Section { kind: SectionKind::Heading, rank, title: clean(&found[2]) });
            continue;
        }
        let parts = sentences(text);
        let asks = parts.first().is_some_and(|part| openers.opens(part))
            || (matches!(openers, Openers::Questions) && parts.last().is_some_and(|part| openers.opens(part)));
        if asks {
            marks[i] = Some(Mark::Section { kind: SectionKind::Question, rank: RANK_QUESTION, title: clean(text) });
            continue;
        }
        if markdown {
            marks[i] = MARKDOWN_LABEL
                .captures(text)
                .map(|found| Mark::Section { kind: SectionKind::Label, rank: RANK_LABEL, title: clean(&found[1]) });
            continue;
        }
        let Some(next) = lines.get(i + 1) else { continue };
        if !heading_shape(text) {
            continue;
        }
        if capitals[i] {
            marks[i] = Some(Mark::Section { kind: SectionKind::Heading, rank: RANK_CAPITALS, title: clean(text) });
        } else if lines[i].gap_after || BULLET.is_match(&next.text) || matches!(marks[i + 1], Some(Mark::Plain(_))) {
            marks[i] = Some(Mark::Plain(clean(text)));
        }
    }
    // A long run of short lines is a list.
    let mut start = 0;
    while start < marks.len() {
        let run = plain_run(&marks[start..]).len();
        if run > HEADINGS_IN_A_ROW {
            marks[start..start + run].fill(None);
        }
        start += run.max(1);
    }
    marks
}

/// The titles of the plain headings that `marks` starts with.
fn plain_run(marks: &[Option<Mark>]) -> Vec<String> {
    marks
        .iter()
        .map_while(|mark| match mark {
            Some(Mark::Plain(title)) => Some(title.clone()),
            _ => None,
        })
        .collect()
}

/// A section while the text is read.
struct Node {
    section: Section,
    rank: usize,
    /// The lines of its own text.
    items: Vec<String>,
}

/// The sections being built, and the open ones from the root down.
struct Tree {
    nodes: Vec<Node>,
    open: Vec<usize>,
}

impl Tree {
    fn new() -> Self {
        let section = Section { parent: None, kind: SectionKind::Root, title: String::new() };
        Self { nodes: vec![Node { section, rank: 0, items: Vec::new() }], open: vec![0] }
    }

    fn current(&mut self) -> &mut Node {
        let at = self.open.last().copied().unwrap_or(0);
        &mut self.nodes[at]
    }

    fn add(&mut self, kind: SectionKind, rank: usize, title: String) {
        while self.open.len() > 1 && self.current().rank >= rank {
            self.open.pop();
        }
        let parent = self.open.last().copied();
        self.nodes.push(Node { section: Section { parent, kind, title }, rank, items: Vec::new() });
        self.open.push(self.nodes.len() - 1);
    }
}

fn read_sections(text: &str) -> Vec<Node> {
    let lines = logical_lines(text);
    let openers = Openers::find(&lines);
    let lines = split_at_questions(lines, &openers);
    let marks = marks(&lines, &openers);

    let mut tree = Tree::new();
    // How many plain headings are open inside each other.
    let mut depth = 0usize;
    let mut i = 0;
    while i < lines.len() {
        match &marks[i] {
            Some(Mark::Plain(_)) => {
                // A shorter run takes the place of the end of the one before: after
                // "Company / Role / Project" a single line is the next project.
                let run = plain_run(&marks[i..]);
                let count = run.len();
                let base = depth.saturating_sub(count);
                for (level, title) in run.into_iter().enumerate() {
                    tree.add(SectionKind::Heading, RANK_PLAIN + base + level, title);
                }
                depth = base + count;
                i += count;
                continue;
            }
            Some(Mark::Section { kind, rank, title }) => {
                if *kind == SectionKind::Heading && *rank < RANK_PLAIN {
                    depth = 0;
                }
                let joins = *kind == SectionKind::Question && !matches!(openers, Openers::Numbered(_));
                let current = tree.current();
                if joins && current.section.kind == SectionKind::Question && current.items.is_empty() {
                    current.section.title.push(' ');
                    current.section.title.push_str(title);
                } else {
                    tree.add(*kind, *rank, title.clone());
                }
            }
            None => {
                let text = &lines[i].text;
                let item = if text.starts_with('|') { text.clone() } else { clean(text) };
                if !item.is_empty() {
                    tree.current().items.push(item);
                }
            }
        }
        i += 1;
    }
    tree.nodes
}

/// The titles from the top down to a section. A question is not part of its path.
fn path(nodes: &[Node], section: usize) -> String {
    let mut parts = Vec::new();
    let mut at = Some(section);
    while let Some(i) = at {
        let section = &nodes[i].section;
        if !section.title.is_empty() && section.kind != SectionKind::Question {
            parts.push(head(&section.title, PATH_PART_CHARS));
        }
        at = section.parent;
    }
    parts.reverse();
    parts.join(" > ")
}

/// Groups the items so that each group has at most `limit` tokens. A longer item
/// is cut by sentences, a longer sentence by words. A table that takes several
/// groups has its first row in each.
fn pack(items: &[&str], limit: usize) -> Vec<Vec<String>> {
    let mut groups: Vec<Vec<String>> = Vec::new();
    let mut group: Vec<String> = Vec::new();
    let mut size = 0;
    let mut table: Option<&str> = None;
    for item in items {
        let mut header = None;
        if !is_table_row(item) {
            table = None;
        } else if table.is_none() {
            table = Some(item);
        } else {
            header = table.filter(|row| tokens(row) <= limit / 4);
        }
        // A row of the header's length and a line break less.
        let room = limit - header.map_or(0, |row| tokens(row) + 1);

        let pieces = if tokens(item) <= room { vec![*item] } else { sentences(item) };
        for mut piece in pieces {
            while tokens(piece) > room {
                let part = head(piece, room * TOKEN_CHARS);
                let end = part.rfind(' ').filter(|end| *end > 0).unwrap_or(part.len());
                if !group.is_empty() {
                    groups.push(std::mem::take(&mut group));
                    size = 0;
                }
                groups.push(header.into_iter().chain([&piece[..end]]).map(str::to_string).collect());
                piece = piece[end..].trim();
            }
            if piece.is_empty() {
                continue;
            }
            // A table has many short lines: what rounding and line breaks leave out adds up.
            let line = |text: &str| tokens(text) + usize::from(is_table_row(item));
            if !group.is_empty() && size + line(piece) > limit {
                groups.push(std::mem::take(&mut group));
                size = 0;
            }
            if let Some(row) = header.filter(|_| group.is_empty()) {
                group.push(row.to_string());
                size += line(row);
            }
            group.push(piece.to_string());
            size += line(piece);
        }
    }
    if !group.is_empty() {
        groups.push(group);
    }
    groups
}

/// The end of a group of sentences, for the start of the next block: whole words, at most `most` characters.
fn overlap(group: &[String], most: usize) -> String {
    let end = group[group.len().saturating_sub(2)..].join(" ");
    let skip = chars(&end).saturating_sub(most);
    if skip == 0 {
        return end;
    }
    let cut = &end[head(&end, skip).len()..];
    cut.split_once(' ').map_or("", |(_, whole)| whole).to_string()
}

/// A text without sections: blocks by sentences, each with the end of the one before.
fn flat_blocks(items: &[String], limit: usize, overlap_tokens: usize) -> Vec<Block> {
    let sentences: Vec<&str> = items.iter().flat_map(|item| sentences(item)).collect();
    let groups = pack(&sentences, limit / 2);
    groups
        .iter()
        .enumerate()
        .map(|(i, group)| {
            let before = if i == 0 { String::new() } else { overlap(&groups[i - 1], overlap_tokens * TOKEN_CHARS) };
            let text = format!("{before} {}", group.join(" ")).trim().to_string();
            Block { section: 0, kind: BlockKind::Block, text }
        })
        .collect()
}

/// The titles under a section, as a nested list, until there is no `room` (tokens).
fn list_titles(nodes: &[Node], children: &[Vec<usize>], section: usize, depth: usize, room: &mut usize, out: &mut Vec<String>) {
    for &child in &children[section] {
        let line = format!("{}- {}", "  ".repeat(depth), nodes[child].section.title);
        let size = tokens(&line) + 1;
        if size > *room {
            *room = 0;
            return;
        }
        *room -= size;
        out.push(line);
        list_titles(nodes, children, child, depth + 1, room, out);
    }
}

fn lines_of<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n")
}

/// Splits `text` into sections and blocks of at most `limit` tokens (the path
/// comes on top). `overlap` (tokens) is repeated between the blocks of a text
/// without sections.
pub fn outline(text: &str, limit: usize, overlap: usize) -> Outline {
    let limit = limit.max(LEAST_LIMIT);
    let nodes = read_sections(text);
    let blocks = if nodes.len() == 1 {
        flat_blocks(&nodes[0].items, limit, overlap)
    } else {
        section_blocks(&nodes, limit)
    };
    Outline { sections: nodes.into_iter().map(|node| node.section).collect(), blocks }
}

fn section_blocks(nodes: &[Node], limit: usize) -> Vec<Block> {
    // Only headings are listed on a card.
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    for (i, node) in nodes.iter().enumerate() {
        if let Some(parent) = node.section.parent.filter(|_| node.section.kind == SectionKind::Heading) {
            children[parent].push(i);
        }
    }

    let mut blocks = Vec::new();
    for (i, node) in nodes.iter().enumerate() {
        let Section { kind, title, parent } = &node.section;
        let path = path(nodes, i);
        let mut items: Vec<&str> = node.items.iter().map(String::as_str).collect();

        if !children[i].is_empty() && !title.is_empty() {
            let intro = items.join("\n");
            let fits = tokens(&intro) <= limit / 2 && tokens(&path) + tokens(&intro) <= limit;
            let intro = if fits { intro } else { String::new() };
            let mut room = limit.saturating_sub(tokens(&path) + tokens(&intro));
            let mut titles = Vec::new();
            list_titles(nodes, &children, i, 0, &mut room, &mut titles);
            let text = lines_of([path.as_str(), &intro].into_iter().chain(titles.iter().map(String::as_str)));
            blocks.push(Block { section: i, kind: BlockKind::Card, text });
            if fits {
                continue;
            }
        }

        let mut question = "";
        if *kind == SectionKind::Question {
            // A "question" with no end to it is text like any other.
            if tokens(title) <= limit / 2 {
                question = title;
            } else {
                items.insert(0, title);
            }
        } else if items.is_empty() {
            // A title with nothing under it, on no card: the line itself is all there is to find.
            let on_a_card = *kind == SectionKind::Heading && parent.is_some_and(|parent| !nodes[parent].section.title.is_empty());
            let has_sections = nodes.iter().any(|node| node.section.parent == Some(i));
            if *kind != SectionKind::Root && !on_a_card && !has_sections {
                blocks.push(Block { section: i, kind: BlockKind::Block, text: path });
            }
            continue;
        }

        let mut groups = pack(&items, limit);
        if groups.is_empty() {
            groups.push(Vec::new());
        }
        for group in groups {
            let text = lines_of([path.as_str(), question].into_iter().chain(group.iter().map(String::as_str)));
            blocks.push(Block { section: i, kind: BlockKind::Block, text });
        }
    }
    blocks
}

#[cfg(test)]
#[path = "outline_tests.rs"]
mod tests;
