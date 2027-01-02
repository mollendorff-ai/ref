//! Split PDF text into sections at its headings.

use super::headings::{detect_heading, HeadingConfig};
use super::layout::Line;
use super::tables::find_gaps;
use crate::fetch::Section;
use crate::text::{floor_char_boundary, truncate};
use std::collections::BTreeMap;
use std::iter::repeat;

/// Most bytes of text in a section; a longer one goes on in the next
const PDF_SECTION_CHARS: usize = 10_000;

/// Maximum sections per PDF
pub(super) const PDF_MAX_SECTIONS: usize = 100;

/// The font size that most of the text has
fn body_size(text: &str, places: &[Line]) -> f64 {
    // (in tenths of a point)
    let mut chars: BTreeMap<String, usize> = BTreeMap::new();
    for (line, place) in text.lines().zip(places) {
        *chars.entry(format!("{:.1}", place.size)).or_default() += line.len();
    }
    let most = chars.into_iter().max_by_key(|(_, count)| *count);
    most.and_then(|(size, _)| size.parse().ok()).unwrap_or(0.0)
}

/// Split the text at its headings, given where each line stands
pub(super) fn parse_sections(text: &str, places: &[Line]) -> Vec<Section> {
    let mut sections = Vec::new();
    let sizes = places.iter().map(|place| place.size).chain(repeat(0.0));
    let small = body_size(text, places) * 0.95;
    let config = HeadingConfig::default();

    let mut current_heading = "Content".to_string();
    let mut current_content = String::new();
    let mut current_level: u8 = 1;
    let mut first_heading_pending = true;

    for (line, size) in text.lines().zip(sizes) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !current_content.is_empty() {
                current_content.push_str("\n\n");
            }
            continue;
        }

        // gaps is a table row, not a heading ("2025   Total   300").
        let row = find_gaps(trimmed, 2).len() >= 2;
        // A number in front of smaller print is a footnote's
        let note = size > 0.0 && size < small && trimmed.starts_with(|c: char| c.is_ascii_digit());
        let heading_match = if row || note {
            None
        } else {
            detect_heading(trimmed, &config).map(|mut hm| {
                hm.text = hm.text.split_whitespace().collect::<Vec<_>>().join(" ");
                hm
            })
        };

        let is_heading = heading_match.as_ref().is_some_and(|h| h.confidence >= 0.5);

        // "Content" placeholder (so "1. Introduction" on the first line is a heading)
        if sections.is_empty() && first_heading_pending && current_content.is_empty() {
            if let Some(hm) = heading_match.as_ref().filter(|h| h.confidence >= 0.5) {
                current_heading.clone_from(&hm.text);
                current_level = hm.level;
                first_heading_pending = false;
                continue;
            }
        }
        first_heading_pending = false;

        // A confident heading (numbered, Roman numeral, keyword) starts a new
        // section after any text; a weak one (ALL CAPS, mostly uppercase) only
        // after enough text, so short runs of capitals do not split sections.
        let confident = heading_match.as_ref().is_some_and(|h| h.confidence >= 0.8);

        let splits = is_heading
            && !current_content.is_empty()
            && (confident || current_content.len() >= config.min_content_before_heading);

        if let (true, Some(hm)) = (splits, heading_match) {
            sections.extend(in_parts(&current_heading, current_level, &current_content));

            current_heading = hm.text;
            current_level = hm.level;
            current_content = String::new();
        } else {
            if !current_content.is_empty() && !current_content.ends_with('\n') {
                current_content.push(' ');
            }
            // Column gaps are kept for table detection; in section text one
            // space is enough (the `tables` field keeps the layout)
            let words: Vec<&str> = trimmed.split_whitespace().collect();
            current_content.push_str(&words.join(" "));
        }
    }

    if !current_content.is_empty() {
        sections.extend(in_parts(&current_heading, current_level, &current_content));
    }

    sections
}

/// A section, and the ones it goes on in when its text is long
fn in_parts(heading: &str, level: u8, content: &str) -> Vec<Section> {
    let heading = truncate(heading, 200);
    let mut parts = Vec::new();
    let mut rest = content.trim();
    while !rest.is_empty() {
        let (part, after) = rest.split_at(part_end(rest));
        let named = match parts.len() {
            0 => heading.clone(),
            _ => format!("{heading} (continued)"),
        };
        parts.push(Section {
            level,
            heading: named,
            content: part.trim_end().to_string(),
            truncated: false,
        });
        rest = after.trim_start();
    }
    parts
}

/// Where to part a long text: at the last paragraph that ends in the second
/// half of what one section holds, else at the last space there
fn part_end(text: &str) -> usize {
    if text.len() <= PDF_SECTION_CHARS {
        return text.len();
    }
    let most = floor_char_boundary(text, PDF_SECTION_CHARS);
    let late = |at: &usize| *at > most / 2;
    let space = || text[..most].rfind(' ').filter(late);
    let paragraph = text[..most].rfind("\n\n").filter(late);
    paragraph.or_else(space).unwrap_or(most)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_heading_with_no_text_after_it_makes_no_section() {
        let sections = parse_sections("1. Introduction\n\nShort text.\n\n2. Results\n", &[]);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].heading, "1. Introduction");
    }

    #[test]
    fn first_line_heading_names_the_first_section() {
        let sections = parse_sections("1. Introduction\n\nShort text.\n", &[]);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].heading, "1. Introduction");
        assert_eq!(sections[0].content, "Short text.");
    }

    #[test]
    fn confident_headings_split_short_sections_but_weak_ones_do_not() {
        // Numbered headings split even after a short title line
        let sections = parse_sections(
            "Quarterly Report\n1. Introduction\nText.\n2. Results\nMore.\n",
            &[],
        );
        let headings: Vec<&str> = sections.iter().map(|s| s.heading.as_str()).collect();
        assert_eq!(headings, ["Content", "1. Introduction", "2. Results"]);
        // An ALL CAPS line after a few words stays in the text
        let sections = parse_sections("Intro words.\nNOTE WELL\nmore text\n", &[]);
        assert_eq!(sections.len(), 1);
        assert!(sections[0].content.contains("NOTE WELL"));
    }

    #[test]
    fn table_rows_are_not_headings_and_heading_gaps_collapse() {
        let text = "Opening text that is long enough to stand on its own here.\n\
                    2025   Total   300\n\
                    2  Results\n\
                    Body.\n";
        let sections = parse_sections(text, &[]);
        let headings: Vec<&str> = sections.iter().map(|s| s.heading.as_str()).collect();
        assert_eq!(headings, ["Content", "2 Results"]);
        assert!(sections[0].content.contains("2025 Total 300"));
    }

    #[test]
    fn a_numbered_footnote_in_small_print_is_no_heading() {
        let text = "2 Results\nThe text of the section, in the size of the body.\n\
                    5 The estimate is based on a model\nwith five series.\n3 Outlook\nMore.\n";
        let size = |size| Line {
            size,
            ..Line::default()
        };
        let places = [12.0, 10.0, 8.0, 8.0, 10.0, 10.0].map(size);
        let sections = parse_sections(text, &places);
        let headings: Vec<&str> = sections.iter().map(|s| s.heading.as_str()).collect();
        assert_eq!(headings, ["2 Results", "3 Outlook"]);
        assert!(sections[0].content.contains("5 The estimate is"));
    }

    #[test]
    fn a_long_text_is_parted_at_a_paragraph_or_a_space() {
        let sizes = |text: &str| -> Vec<usize> {
            let parts = in_parts("Notes", 2, text);
            parts.iter().map(|part| part.content.len()).collect()
        };
        let paragraph = "word ".repeat(1400);
        let text = [paragraph.trim(), paragraph.trim()].join("\n\n");
        assert_eq!(sizes(&text), [6999, 6999]);
        // A paragraph that ends early leaves too short a part
        let text = ["Short.", &paragraph, &paragraph].join("\n\n");
        assert_eq!(sizes(&text)[0], 7007);
        // No space at all, and letters of more than one byte
        assert_eq!(sizes(&"é".repeat(5500)), [10_000, 1000]);
        assert_eq!(sizes(&["a", &"é".repeat(5500)].concat()), [9999, 1002]);
    }
}
