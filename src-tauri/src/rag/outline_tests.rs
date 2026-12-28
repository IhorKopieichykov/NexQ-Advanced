use super::*;

fn split(text: &str) -> Outline {
    outline(text, 512, 64)
}

/// The sections as `kind title`, indented by their depth.
fn tree(outline: &Outline) -> Vec<String> {
    let mut depths: Vec<usize> = Vec::new();
    let mut lines = Vec::new();
    for section in &outline.sections {
        let depth = section.parent.map_or(0, |parent| depths[parent] + 1);
        depths.push(depth);
        if section.parent.is_some() {
            lines.push(format!("{}{} {}", "  ".repeat(depth - 1), section.kind.as_str(), section.title));
        }
    }
    lines
}

fn texts(outline: &Outline) -> Vec<&str> {
    outline.blocks.iter().map(|block| block.text.as_str()).collect()
}

/// Every word of `text` is in some block.
fn assert_nothing_lost(text: &str, outline: &Outline) {
    let all = texts(outline).join("\n");
    for word in clean(text).split_whitespace().filter(|word| word.chars().any(char::is_alphanumeric)) {
        assert!(all.contains(word), "{word:?} is lost");
    }
}

const RESUME: &str = "\
Ann Example

EXPERIENCE

Acme Ltd | Software company
Engineer | Jan 2023 - Jul 2025
Farm Platform
\u{2022} Rebuilt the old system with NestJS.
\u{2022} Wrote 170 migrations.

Chat Assistant
\u{2022} Built the search.

Beta GmbH | Consulting
Developer | 2020 - 2022
Website
\u{2022} Made the pages faster.

EDUCATION

Technical University, Example City. Diploma in computer science.
";

#[test]
fn a_resume_keeps_the_company_with_every_project() {
    let found = split(RESUME);
    assert_eq!(
        tree(&found),
        [
            "heading Ann Example",
            "heading EXPERIENCE",
            "  heading Acme Ltd | Software company",
            "    heading Engineer | Jan 2023 - Jul 2025",
            "      heading Farm Platform",
            "      heading Chat Assistant",
            "  heading Beta GmbH | Consulting",
            "    heading Developer | 2020 - 2022",
            "      heading Website",
            "heading EDUCATION",
        ]
    );
    let chat = found.blocks.iter().find(|block| block.text.contains("Built the search")).unwrap();
    assert!(chat.text.starts_with("EXPERIENCE > Acme Ltd | Software company > Engineer | Jan 2023 - Jul 2025 > Chat Assistant\n"));
    let card = found.blocks.iter().find(|block| block.kind == BlockKind::Card).unwrap();
    assert!(card.text.starts_with("EXPERIENCE\n- Acme Ltd | Software company\n  - Engineer"), "{}", card.text);
    assert!(card.text.contains("    - Chat Assistant"));
    assert_nothing_lost(RESUME, &found);
}

#[test]
fn numbered_questions_are_sections_with_their_answers() {
    let text = "Screening\n\nQuestion 1: Why do you want to leave? Is there a reason?\nAnswer: I moved.\n\n\
        Question 2: What is your salary? 80,000.\nIt is negotiable.\nQuestion 3: When can you start?\nSoon.";
    let found = split(text);
    assert_eq!(
        tree(&found),
        [
            "heading Screening",
            "  question Question 1: Why do you want to leave? Is there a reason?",
            "  question Question 2: What is your salary?",
            "  question Question 3: When can you start?",
        ]
    );
    assert_eq!(texts(&found)[1], "Screening\nQuestion 2: What is your salary?\n80,000.\nIt is negotiable.");
}

#[test]
fn questions_without_numbers_are_found_inside_a_plain_text() {
    let text = "Де ви живете? У Брно. Чому? Я переїхав. Яка у вас зарплата? Це обговорюється. Коли ви можете почати? Одразу.";
    let found = split(text);
    assert_eq!(found.blocks.len(), 4);
    assert_eq!(texts(&found)[2], "Яка у вас зарплата?\nЦе обговорюється.");
    // The full-width marks have no space after them.
    let found = split("你住在哪里？布尔诺。你的工资是多少？八万。你什么时候开始？马上。");
    assert_eq!(texts(&found), ["你住在哪里？\n布尔诺。", "你的工资是多少？\n八万。", "你什么时候开始？\n马上。"]);
}

#[test]
fn one_or_two_questions_do_not_split_a_text() {
    let found = split("We asked why. Was it slow? It was. Did we fix it? We did, in a week.");
    assert_eq!(found.sections.len(), 1);
    assert_eq!(found.blocks.len(), 1);
}

#[test]
fn markdown_goes_by_its_levels() {
    let text = "# Work\n## Acme\nA **farm** company.\n### Shop\n**Tech Stack:**\n- `Rust`\n- C\\*\n### Site\nShort line\n\nText.\n# Skills\nRust";
    let found = split(text);
    assert_eq!(
        tree(&found),
        ["heading Work", "  heading Acme", "    heading Shop", "      label Tech Stack", "    heading Site", "heading Skills"]
    );
    assert_eq!(texts(&found)[0], "Work\n- Acme\n  - Shop\n  - Site");
    // The introduction is on the card and nowhere else.
    assert_eq!(texts(&found)[1], "Work > Acme\nA farm company.\n- Shop\n- Site");
    assert_eq!(texts(&found)[2], "Work > Acme > Shop > Tech Stack\n- Rust\n- C");
    assert_eq!(texts(&found).iter().filter(|text| text.contains("A farm company")).count(), 1);
}

/// The lines of a vacancy: long items without bullets, headings before a gap or right after a list.
#[test]
fn a_vacancy_is_split_by_its_short_lines() {
    let long = "a long line about the work of an engineer who owns the whole thing from the plan to the release of it, every day, with care";
    let text = format!(
        "Senior Engineer (Node/React) - Remote\n\nExample is {long}.\n\nWhat you\u{2019}ll build and own\n\nBuild {long}.\nDesign {long}.\n\
         Core Requirements\n\n5+ years of {long}.\nNice-to-Have\n\nHelps: {long}.\nAdditional\n\nTime zone: 6h\u{2013}7h daily\n\
         Why Join Example?\n\nThe icing:\n\n\u{1F4B0} Pay: {long}.\nReady? Apply now!"
    );
    let found = split(&text);
    let titles: Vec<&str> = found.sections.iter().map(|section| section.title.as_str()).collect();
    for title in ["What you\u{2019}ll build and own", "Core Requirements", "Nice-to-Have", "Additional", "Why Join Example?"] {
        assert!(titles.contains(&title), "{title} in {titles:?}");
    }
    assert_nothing_lost(&text, &found);
}

#[test]
fn lines_wrapped_by_width_are_joined() {
    let text = "The first sentence of this paragraph is long enough to be wrapped\nby the width of the page and goes on\n\nhere after a page break. The second one starts and is wrapped too\nand ends.\nRole: engineer of the platform and of everything that is around it\n- a point";
    let lines: Vec<String> = logical_lines(text).into_iter().map(|line| line.text).collect();
    assert_eq!(lines.len(), 4, "{lines:#?}");
    assert!(lines[0].ends_with("wrapped by the width of the page and goes on"));
    assert!(lines[1].ends_with("and ends."));
    assert!(lines[2].starts_with("Role: "));
}

#[test]
fn nothing_gives_no_blocks() {
    for text in ["", "  \n\t\r\n  ", "\u{a0}\n"] {
        assert!(split(text).blocks.is_empty(), "{text:?}");
    }
}

#[test]
fn a_text_without_structure_is_cut_by_sentences_with_an_overlap() {
    let text = (0..200).map(|i| format!("Sentence number{i} is about something else.")).collect::<Vec<_>>().join(" ");
    let found = outline(&text, 128, 16);
    assert_eq!(found.sections.len(), 1);
    assert!(found.blocks.len() > 10);
    for pair in found.blocks.windows(2) {
        let start: String = pair[1].text.chars().take(20).collect();
        assert!(pair[0].text.contains(&start), "each block starts with the end of the one before");
        assert!(tokens(&pair[1].text) <= 64 + 16 + 1);
    }
    assert_nothing_lost(&text, &found);
    let plain = outline(&text, 128, 0);
    assert!(!plain.blocks[0].text.contains(plain.blocks[1].text.split(". ").next().unwrap()));
}

#[test]
fn a_long_word_and_a_text_without_marks_are_cut_between_characters() {
    for text in ["я".repeat(9000), "🎂é漢".repeat(3000), format!("# T\n{}", "ж".repeat(9000)), "слово без точки ".repeat(900)] {
        for limit in [0, 1, 64, 512] {
            let found = outline(&text, limit, 64);
            assert!(found.blocks.len() > 1);
            let most = limit.max(LEAST_LIMIT) + 64 + PATH_PART_CHARS;
            assert!(found.blocks.iter().all(|block| tokens(&block.text) <= most));
        }
    }
}

#[test]
fn a_numbered_label_with_an_endless_text_is_still_cut() {
    let text = (1..4).map(|i| format!("Item {i}: {}", "word ".repeat(3000))).collect::<Vec<_>>().join("\n");
    assert!(split(&text).blocks.iter().all(|block| tokens(&block.text) <= 512));
}

#[test]
fn a_text_in_capitals_has_no_headings_by_capitals() {
    let text = "PLEASE READ THIS FIRST\nTHE OFFICE IS CLOSED\nCALL US LATER\nWE ARE SORRY.\nTHE TEAM.";
    let found = split(text);
    assert_eq!(found.sections.len(), 1, "{:?}", tree(&found));
    assert_nothing_lost(text, &found);
}

#[test]
fn a_list_of_short_lines_is_not_a_chain_of_headings() {
    let words: Vec<String> = (0..300).map(|i| format!("Item{i} name")).collect();
    let text = format!("{}\n\nThe end.", words.join("\n"));
    let found = split(&text);
    assert_eq!(found.sections.len(), 1);
    assert_nothing_lost(&text, &found);
}

#[test]
fn a_title_with_nothing_under_it_is_not_lost() {
    for text in ["# One\n# Two", "# Work\n**I led the team.**\n**We won.**"] {
        assert_nothing_lost(text, &split(text));
    }
}

#[test]
fn a_sheet_is_a_section_and_its_header_is_in_every_block() {
    let rows: Vec<String> = (0..200).map(|i| format!("person{i} | Engineer | {i}000")).collect();
    let text = format!("## Sheet: People\nName | Role | Salary\n{}\n\n## Sheet: Empty\n\n## Sheet: Notes\none | two", rows.join("\n"));
    let found = outline(&text, 256, 64);
    assert_eq!(tree(&found), ["heading Sheet: People", "heading Sheet: Empty", "heading Sheet: Notes"]);
    let people: Vec<&str> = texts(&found).into_iter().filter(|text| text.starts_with("Sheet: People")).collect();
    assert!(people.len() > 3);
    for text in &people {
        assert!(text.starts_with("Sheet: People\nName | Role | Salary\nperson"), "{text}");
        assert_eq!(text.matches("Name | Role").count(), 1);
        assert!(tokens(text) <= 256 + 5);
    }
    for i in 0..200 {
        assert!(people.iter().any(|text| text.lines().any(|line| line == rows[i])), "row {i} is whole");
    }
}

#[test]
fn windows_line_ends_change_nothing() {
    assert_eq!(split(&RESUME.replace('\n', "\r\n")), split(RESUME));
}

#[test]
fn the_same_text_gives_the_same_outline() {
    let text = "Alpha 1: a? b.\nBeta 1: c.\nAlpha 2: d.\nBeta 2: e.\nAlpha 3: f.\nBeta 3: g.\n".repeat(20);
    assert_eq!(split(&text), split(&text));
}
