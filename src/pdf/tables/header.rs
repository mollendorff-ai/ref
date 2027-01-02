//! The headings of a table, on one line or on two, and what tells them from data.

use super::rows::{Row, Run};
use super::Aligned;

/// The header of a table whose first two rows are both headings: words over
/// words over numbers, and nothing in the second under the first column.
///
/// The second row goes on with the first ("Sequential" over "Operations") or
/// divides it ("BLEU" over "EN-DE" and "EN-FR"), so each of its cells is read
/// after the cell of the first row that it stands nearest to.
///
/// A row that only goes on stands nearer to the first than to the numbers:
/// one as far from both is a row of its own.
pub(super) fn two_line_header(rows: &[Row], table: &Aligned) -> Option<Vec<String>> {
    let [top, second, data, ..] = &table.cells[..] else {
        return None;
    };
    let numbers = |row: &[String]| row.iter().any(|cell| has_numeric_value(cell));
    let under_first = second.iter().filter(|cell| !cell.is_empty()).count();
    let digits = || data.concat().contains(|c: char| c.is_ascii_digit());
    let over_data = numbers(data) || under_first == 1 && digits();
    if !second[0].is_empty() || numbers(top) || numbers(second) || !over_data {
        return None;
    }
    let cells = &rows[0].runs[usize::from(!top[0].is_empty())..];
    let over = |column: (f64, f64)| {
        let nearest = |a: &usize, b: &usize| {
            let off = |i: usize| cells[i].off_middle(column);
            off(*a).total_cmp(&off(*b))
        };
        (0..cells.len()).min_by(nearest)
    };
    let mut header = top.clone();
    let mut shares = vec![0; cells.len()];
    for (i, below) in second.iter().enumerate().filter(|(_, c)| !c.is_empty()) {
        header[i].clone_from(below);
        if let Some(cell) = over(table.columns[i]) {
            header[i] = format!("{} {below}", cells[cell].text);
            shares[cell] += 1;
        }
    }
    // As many words as columns under them: the headings of these columns, too
    // close to each other to be told apart, and not one heading for all
    let glued = |(cell, &columns): (&Run, &usize)| {
        columns > 1 && cell.text.split_whitespace().count() == columns
    };
    if cells.iter().zip(&shares).any(glued) {
        return None;
    }
    let divides = shares.iter().any(|columns| *columns > 1);
    let nearer = rows[1].below(&rows[0]) + 0.05 < rows[2].below(&rows[1]);
    (divides || nearer).then_some(header)
}

/// Detect if the first row is a header
pub(super) fn detect_header_row(rows: &[Vec<String>]) -> (Option<Vec<String>>, Vec<Vec<String>>) {
    if rows.is_empty() {
        return (None, Vec::new());
    }

    if rows.len() == 1 {
        return (None, rows.to_vec());
    }

    let first_row = &rows[0];
    let second_row = &rows[1];

    // A heading may be a year or a count, and is no measured amount
    let amount = |cell: &String| cell.contains('.') && cell.parse::<f64>().is_ok();
    if first_row.iter().any(amount) {
        return (None, rows.to_vec());
    }

    let mut header_score = 0;

    let first_has_numbers = first_row.iter().any(|c| has_numeric_value(c));
    let second_has_numbers = second_row.iter().any(|c| has_numeric_value(c));

    if !first_has_numbers && second_has_numbers {
        header_score += 3;
    }

    // Compare averages using integer cross-multiplication to avoid float casts:
    // first_avg < second_avg * 0.8  =>  first_total * second_count * 10 < second_total * first_count * 8
    let first_total: usize = first_row.iter().map(String::len).sum();
    let second_total: usize = second_row.iter().map(String::len).sum();
    let first_count = first_row.len().max(1);
    let second_count = second_row.len().max(1);

    if first_total * second_count * 10 < second_total * first_count * 8 {
        header_score += 1;
    }

    // (ALL CAPS over Title Case over lower case); rows styled alike say nothing
    if caps_style(first_row) > caps_style(second_row) {
        header_score += 2;
    }

    if header_score >= 3 {
        (Some(first_row.clone()), rows[1..].to_vec())
    } else {
        (None, rows.to_vec())
    }
}

/// Check if a cell is a number (amounts, percentages, counts): it starts with
/// a digit once signs, currency and brackets are removed.
/// Labels with a digit inside ("Q3", "FY2026") are not numbers.
pub(super) fn has_numeric_value(s: &str) -> bool {
    let mut cleaned = s
        .chars()
        .filter(|c| !['$', '€', '£', ',', '%', '(', ')', '-', '+', ' '].contains(c))
        .skip_while(|c| *c == '.')
        .peekable();
    cleaned.peek().is_some_and(char::is_ascii_digit)
}

/// How header-like a row's capitals are: 2 = every word ALL CAPS,
/// 1 = some word Title Case, 0 = neither
pub(super) fn caps_style(row: &[String]) -> u8 {
    let words: Vec<&String> = row
        .iter()
        .filter(|c| c.chars().any(char::is_alphabetic))
        .collect();
    if words.is_empty() {
        0
    } else if words
        .iter()
        .all(|c| c.chars().all(|ch| !ch.is_alphabetic() || ch.is_uppercase()))
    {
        2
    } else {
        u8::from(words.iter().any(|c| is_title_case_word(c)))
    }
}

/// Check if a word is title case
pub(super) fn is_title_case_word(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return false;
    }

    let first_char = trimmed.chars().next();
    first_char.is_some_and(char::is_uppercase) && trimmed.chars().skip(1).any(char::is_lowercase)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{placed, row, tables_in};
    use super::*;
    use crate::pdf::tables::{detect_tables, TableConfig};

    #[test]
    fn a_heading_over_two_lines_is_one_header() {
        let text = "Layer     Complexity   Sequential   Path\nOperations\n\
                    Attention   O(1)   O(n)   O(1)\nRecurrent   O(n)   O(n)   O(n)\n";
        let mut lines = placed(text, &[0, 23, 0, 0]);
        for i in [2, 3] {
            lines[i].y += 2.0;
            lines[i].spans = vec![(0.0, 45.0), (70.0, 90.0), (140.0, 145.0), (190.0, 210.0)];
        }
        let tables = detect_tables(text, &lines);
        assert_eq!(tables.len(), 1, "{tables:?}");
        assert_eq!(
            tables[0].headers.as_deref(),
            Some(&["Layer", "Complexity", "Sequential Operations", "Path"].map(String::from)[..])
        );
        assert_eq!(tables[0].rows.len(), 2);
        // As far from the numbers as from the first line, it is a row
        lines[1].y += 1.0;
        lines[2].y -= 1.0;
        assert_eq!(detect_tables(text, &lines)[0].rows.len(), 4);
        // A line that stands under no cell but the first ends the table
        let config = TableConfig::default();
        let above = row("Layer     Complexity   Path", 0);
        let mut below = row("Type", 0);
        below.y = 12.0;
        assert!(!below.continues(&above, &config));
        below.runs = row("Type", 12).runs;
        assert!(below.continues(&above, &config));
        let bullet = row("Layer     Complexity", 0);
        assert!(!below.continues(&bullet, &config));
        below.y = 40.0;
        assert!(!below.continues(&above, &config));
        assert!(!above.continues(&above, &config));
    }

    #[test]
    fn a_second_heading_with_nothing_over_it_stands_alone() {
        let table = Aligned {
            columns: vec![(0.0, 20.0), (50.0, 70.0)],
            cells: [["Model", ""], ["", "EN"], ["GNMT", "24.6"]]
                .map(|cells| cells.map(String::from).to_vec())
                .to_vec(),
            guessed: false,
            fits: true,
        };
        let mut rows = [row("Model", 0), row("EN", 10), row("GNMT   24.6", 0)];
        rows[1].y = 10.0;
        rows[2].y = 24.0;
        let header = two_line_header(&rows, &table);
        assert_eq!(header, Some(vec!["Model".into(), "EN".into()]));
    }

    #[test]
    fn headings_too_close_to_be_told_apart_are_not_repeated() {
        // "MNLI QNLI" is the two headings, not one over both columns
        let text = "Tasks    MNLI QNLI\n(Acc)  (F1)\nBERT     84.4   88.4\nLTR      82.1   84.3\n";
        let mut lines = placed(text, &[0, 9]);
        // (no further apart than words)
        lines[0].words[1].1 += 2.0;
        let tables = detect_tables(text, &lines);
        let table = &tables[0];
        assert_eq!((tables.len(), table.rows.len()), (1, 4));
        assert_eq!(table.headers, None);
        // One heading of one word over two columns
        let text = text.replace("MNLI QNLI", "Accuracy");
        let tables = detect_tables(&text, &placed(&text, &[0, 9]));
        assert_eq!(
            tables[0].headers.as_deref(),
            Some(&["Tasks", "Accuracy (Acc)", "Accuracy (F1)"].map(String::from)[..])
        );
    }

    #[test]
    fn the_first_row_is_a_header_when_it_reads_like_one() {
        let row = |cells: &[&str]| cells.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(detect_header_row(&[]).0, None);
        let single = detect_header_row(&[row(&["a", "b"])]);
        assert_eq!((single.0, single.1.len()), (None, 1));

        // Words over numbers
        let words_over_numbers = [row(&["Region", "Q3"]), row(&["North", "150"])];
        assert_eq!(
            detect_header_row(&words_over_numbers).0,
            Some(row(&["Region", "Q3"]))
        );
        // ALL CAPS over Title Case
        let caps = [
            row(&["REGION", "TOTAL"]),
            row(&["North Region", "East Total"]),
            row(&["South Region", "West Total"]),
        ];
        assert!(detect_header_row(&caps).0.is_some());
        // Rows styled alike say nothing
        let alike = [row(&["north", "east"]), row(&["south", "west"])];
        assert_eq!(detect_header_row(&alike).0, None);
        // A row of amounts is data, however it is written ("Human" over "#1")
        let human = [
            row(&["Human", "-", "82.3"]),
            row(&["#1 Ensemble - nlnet", "-", "86.0"]),
        ];
        assert_eq!(detect_header_row(&human).0, None);
        // Numbers over words are not a header
        let numbers_first = [row(&["150", "140"]), row(&["North", "East"])];
        assert_eq!(detect_header_row(&numbers_first).0, None);
    }

    #[test]
    fn numbers_and_capitals_are_told_apart() {
        for yes in ["150", "$1,200", "(45)", "12%", "-3", ".5", "+7"] {
            assert!(has_numeric_value(yes), "{yes}");
        }
        for no in ["Q3", "FY2026", "north", "", "."] {
            assert!(!has_numeric_value(no), "{no}");
        }
        let row = |cells: &[&str]| cells.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(caps_style(&row(&["ABC", "DEF"])), 2);
        assert_eq!(caps_style(&row(&["Abc", "def"])), 1);
        assert_eq!(caps_style(&row(&["abc", "def"])), 0);
        assert_eq!(caps_style(&row(&["123", "45"])), 0);
        assert!(!is_title_case_word("  "));
        assert!(!is_title_case_word("ABC"));
        assert!(is_title_case_word("Abc"));
    }

    #[test]
    fn test_detect_tables_with_header() {
        let text = r"
Name          Age    City
John          25     NYC
Jane          30     LA
Bob           35     Chicago
";

        let tables = tables_in(text);
        assert!(!tables.is_empty());

        let table = &tables[0];
        assert!(
            table.headers.is_some(),
            "Should detect header row (Name, Age, City)"
        );
    }

    #[test]
    fn rows_styled_alike_have_no_header() {
        // Colour codes and names: the first row is data like the rest
        let text = "#1a2332   Teal\n#2d8b8b   Seafoam\n#a8dadc   Cream\n";
        let tables = tables_in(text);
        assert_eq!(tables.len(), 1);
        assert!(tables[0].headers.is_none(), "{tables:?}");
        assert_eq!(tables[0].rows.len(), 3);
        // ALL CAPS over Title Case is a header
        let caps = tables_in("NAME   ROLE\nAlice   Engineer\nBruno   Designer\n");
        assert_eq!(
            caps[0].headers.as_deref(),
            Some(&["NAME", "ROLE"].map(String::from)[..])
        );
    }

    #[test]
    fn test_has_numeric_value() {
        assert!(has_numeric_value("$10M"));
        assert!(has_numeric_value("50%"));
        assert!(has_numeric_value("123"));
        assert!(has_numeric_value("(100)"));

        assert!(has_numeric_value("1,234.5"));
        assert!(has_numeric_value(".5"));
        assert!(has_numeric_value("-12%"));

        assert!(!has_numeric_value("Name"));
        assert!(!has_numeric_value("Revenue"));
        assert!(!has_numeric_value("Q3"));
        assert!(!has_numeric_value("FY2026"));
        assert!(!has_numeric_value(""));
    }
}
