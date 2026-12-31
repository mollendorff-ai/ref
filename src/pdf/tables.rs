//! Table detection in PDF text: columns from whitespace, header rows, Markdown.

use super::headings::{detect_heading, HeadingConfig};
use serde::Serialize;

/// A detected table from PDF text
#[derive(Debug, Serialize, Clone)]
pub struct Table {
    /// Header row (if detected)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<Vec<String>>,
    /// Data rows
    pub rows: Vec<Vec<String>>,
    /// Table as markdown (for LLM consumption)
    pub markdown: String,
    /// True when a row has empty cells and does not line up with the columns,
    /// so which cells are the empty ones is a guess
    #[serde(skip)]
    pub guessed: bool,
}

/// Configuration for table detection
#[derive(Clone)]
struct TableConfig {
    /// Minimum gap (spaces) to be a column separator
    min_gap_chars: usize,
    /// Minimum rows to be considered a table
    min_rows: usize,
    /// Minimum columns to be considered a table
    min_columns: usize,
    /// Maximum variance in column positions across rows
    column_tolerance: usize,
}

impl Default for TableConfig {
    fn default() -> Self {
        Self {
            min_gap_chars: 2,
            min_rows: 2,
            min_columns: 2,
            column_tolerance: 3,
        }
    }
}

/// Detect tables in text using whitespace column analysis.
///
/// Blank lines inside a table do not end it: PDF text often has an empty line
/// between rows when the rows are spaced out on the page.
///
/// `indents` says where each line starts on the page (none: at the margin).
pub(super) fn detect_tables(text: &str, indents: &[usize]) -> Vec<Table> {
    let config = TableConfig::default();
    let lines: Vec<&str> = text.lines().collect();
    let mut tables = Vec::new();
    // (first table line, last table line, number of table lines)
    let mut region: Option<(usize, usize, usize)> = None;
    let mut blank_since_last = false;

    let close = |region: Option<(usize, usize, usize)>, tables: &mut Vec<Table>| {
        if let Some((start, last, count)) = region {
            if count >= config.min_rows {
                let indent = |i: usize| indents.get(i).copied().unwrap_or(0);
                let rows = (start..=last).map(|i| runs(lines[i], indent(i)));
                let rows: Vec<_> = rows.filter(|row| !row.is_empty()).collect();
                if let Some(table) = parse_table_region(&rows, &config) {
                    tables.push(table);
                }
            }
        }
    };

    for (i, line) in lines.iter().enumerate() {
        if line.trim().is_empty() {
            blank_since_last = true;
            continue;
        }
        if is_potential_table_line(line, &config) && !is_heading_line(line) {
            // After a blank line, only a row with as many cells continues the table
            if let Some((_, last, _)) = region {
                if blank_since_last && cell_runs(line).len() != cell_runs(lines[last]).len() {
                    close(region.take(), &mut tables);
                }
            }
            region = Some(match region {
                Some((start, _, count)) => (start, i, count + 1),
                None => (i, i, 1),
            });
        } else {
            close(region.take(), &mut tables);
        }
        blank_since_last = false;
    }
    close(region, &mut tables);

    tables.truncate(20);
    tables
}

/// A piece of a line between column gaps, and where it stands on the line
#[derive(Debug, Clone, PartialEq, Eq)]
struct Run {
    /// Character columns: the first one, and the one after the last
    start: usize,
    end: usize,
    text: String,
}

impl Run {
    /// How far the run is from a column: columns line up on the left, on the
    /// right (numbers) or in the middle
    fn distance(&self, column: (usize, usize)) -> usize {
        let (start, end) = column;
        let middle = (self.start + self.end).abs_diff(start + end) / 2;
        self.start
            .abs_diff(start)
            .min(self.end.abs_diff(end))
            .min(middle)
    }
}

/// The text runs of a line that starts at column `indent`, separated by two or
/// more spaces
fn runs(line: &str, indent: usize) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    for (at, c) in (indent..).zip(line.chars()) {
        if c == ' ' || c == '\t' {
            continue;
        }
        match runs.last_mut() {
            Some(run) if at < run.end + 2 => {
                if at > run.end {
                    run.text.push(' ');
                }
                run.text.push(c);
                run.end = at + 1;
            }
            _ => runs.push(Run {
                start: at,
                end: at + 1,
                text: c.to_string(),
            }),
        }
    }
    runs
}

/// The cells of a line: text runs separated by two or more spaces
fn cell_runs(line: &str) -> Vec<String> {
    runs(line, 0).into_iter().map(|run| run.text).collect()
}

/// A line that is a confident heading ("2.1  Notes on the data") is never a
/// table row, even when a gap separates its number from its title
fn is_heading_line(line: &str) -> bool {
    find_gaps(line.trim(), 2).len() < 2
        && detect_heading(line.trim(), &HeadingConfig::default())
            .is_some_and(|h| h.confidence >= 0.8)
}

/// Check if a line looks like it could be part of a table
fn is_potential_table_line(line: &str, config: &TableConfig) -> bool {
    let trimmed = line.trim();

    if trimmed.len() < 5 {
        return false;
    }

    if is_prose_line(trimmed) {
        return false;
    }

    // Count significant whitespace gaps (2+ spaces)
    let gaps = find_gaps(line, config.min_gap_chars);

    gaps.len() >= config.min_columns - 1
}

/// Find positions of whitespace gaps in a line
pub(super) fn find_gaps(line: &str, min_gap: usize) -> Vec<usize> {
    let mut gaps = Vec::new();
    let mut gap_start: Option<usize> = None;
    let chars: Vec<char> = line.chars().collect();

    for (i, &c) in chars.iter().enumerate() {
        if c == ' ' || c == '\t' {
            if gap_start.is_none() {
                gap_start = Some(i);
            }
        } else if let Some(start) = gap_start {
            let gap_len = i - start;
            if gap_len >= min_gap {
                gaps.push(start + gap_len / 2); // Middle of gap
            }
            gap_start = None;
        }
    }

    gaps
}

/// Check if a line looks like prose (a sentence)
fn is_prose_line(line: &str) -> bool {
    let trimmed = line.trim();

    if trimmed.len() > 150 {
        return true;
    }

    if trimmed.ends_with('.') && !trimmed.ends_with("..") {
        let word_count = trimmed.split_whitespace().count();
        if word_count >= 6 {
            return true;
        }
    }

    let has_articles = trimmed.contains(" the ")
        || trimmed.contains(" a ")
        || trimmed.contains(" an ")
        || trimmed.starts_with("The ")
        || trimmed.starts_with("A ");

    has_articles && trimmed.split_whitespace().count() > 6
}

/// Parse the rows of a region into a table
fn parse_table_region(rows: &[Vec<Run>], config: &TableConfig) -> Option<Table> {
    let (rows, guessed) = align(rows, config)?;
    let (headers, data_rows) = detect_header_row(&rows);

    let markdown = generate_table_markdown(headers.as_ref(), &data_rows);

    Some(Table {
        headers,
        rows: data_rows,
        markdown,
        guessed,
    })
}

/// The cells of each row, one for every column, and whether the place of some
/// is a guess; `None` when the rows do not share columns.
///
/// The fullest rows say where the columns are. A row with fewer runs has empty
/// cells: each of its runs goes to the column it stands nearest to, in order.
/// A run is never cut, so no word and no number is split between two cells.
fn align(rows: &[Vec<Run>], config: &TableConfig) -> Option<(Vec<Vec<String>>, bool)> {
    let width = rows.iter().map(Vec::len).max()?;
    if width < config.min_columns {
        return None;
    }
    let full: Vec<&Vec<Run>> = rows.iter().filter(|row| row.len() == width).collect();
    let mean = |at: &dyn Fn(&Run) -> usize, i: usize| {
        full.iter().map(|row| at(&row[i])).sum::<usize>() / full.len()
    };
    let columns: Vec<(usize, usize)> = (0..width)
        .map(|i| (mean(&|run| run.start, i), mean(&|run| run.end, i)))
        .collect();

    let mut in_place = full.len();
    let mut table = Vec::new();
    for row in rows {
        let places = nearest_columns(row, &columns);
        if row.len() < width {
            let off = |(run, &i): (&Run, &usize)| run.distance(columns[i]);
            let farthest = row.iter().zip(&places).map(off).max();
            in_place += usize::from(farthest <= Some(config.column_tolerance));
        }
        let mut cells = vec![String::new(); width];
        for (run, &i) in row.iter().zip(&places) {
            cells[i].clone_from(&run.text);
        }
        table.push(cells);
    }
    (2 * in_place > rows.len()).then_some((table, in_place < rows.len()))
}

/// The column of each run of a row, left to right, no two in the same one,
/// with the smallest total distance
fn nearest_columns(row: &[Run], columns: &[(usize, usize)]) -> Vec<usize> {
    // best[i][j]: the least distance for the first i runs in the first j columns
    let far = usize::MAX / 2;
    let mut best = vec![vec![0; columns.len() + 1]; row.len() + 1];
    for i in 1..=row.len() {
        best[i][0] = far;
        for j in 1..=columns.len() {
            let here = best[i - 1][j - 1] + row[i - 1].distance(columns[j - 1]);
            best[i][j] = here.min(best[i][j - 1]);
        }
    }
    let mut places = Vec::new();
    let mut j = columns.len();
    for i in (1..=row.len()).rev() {
        while j > i && best[i][j] == best[i][j - 1] {
            j -= 1;
        }
        j -= 1;
        places.push(j);
    }
    places.reverse();
    places
}

/// Detect if the first row is a header
fn detect_header_row(rows: &[Vec<String>]) -> (Option<Vec<String>>, Vec<Vec<String>>) {
    if rows.is_empty() {
        return (None, Vec::new());
    }

    if rows.len() == 1 {
        return (None, rows.to_vec());
    }

    let first_row = &rows[0];
    let second_row = &rows[1];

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
fn has_numeric_value(s: &str) -> bool {
    let mut cleaned = s
        .chars()
        .filter(|c| !['$', '€', '£', ',', '%', '(', ')', '-', '+', ' '].contains(c))
        .skip_while(|c| *c == '.')
        .peekable();
    cleaned.peek().is_some_and(char::is_ascii_digit)
}

/// How header-like a row's capitals are: 2 = every word ALL CAPS,
/// 1 = some word Title Case, 0 = neither
fn caps_style(row: &[String]) -> u8 {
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
fn is_title_case_word(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return false;
    }

    let first_char = trimmed.chars().next();
    first_char.is_some_and(char::is_uppercase) && trimmed.chars().skip(1).any(char::is_lowercase)
}

/// Generate markdown table
fn generate_table_markdown(headers: Option<&Vec<String>>, rows: &[Vec<String>]) -> String {
    if rows.is_empty() {
        return String::new();
    }

    let col_count = headers.map_or_else(
        || rows.iter().map(std::vec::Vec::len).max().unwrap_or(0),
        std::vec::Vec::len,
    );

    if col_count == 0 {
        return String::new();
    }

    let mut md = String::new();

    // Header row: Markdown requires one, so a table without detected
    // headers gets an empty header row instead of promoting a data row.
    let blank = vec![String::new(); col_count];
    let hdrs = headers.unwrap_or(&blank);
    md.push('|');
    for i in 0..col_count {
        let h = hdrs.get(i).map_or("", String::as_str);
        md.push_str(if h.is_empty() { " " } else { h });
        if i < col_count - 1 {
            md.push('|');
        }
    }
    md.push_str("|\n");

    md.push('|');
    for i in 0..col_count {
        md.push_str("---");
        if i < col_count - 1 {
            md.push('|');
        }
    }
    md.push_str("|\n");

    for row in rows {
        md.push('|');
        for i in 0..col_count {
            let cell = row.get(i).map_or("", std::string::String::as_str);
            md.push_str(if cell.is_empty() { " " } else { cell });
            if i < col_count - 1 {
                md.push('|');
            }
        }
        md.push_str("|\n");
    }

    md
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(text: &str) -> Vec<Vec<String>> {
        detect_tables(text, &[])
            .into_iter()
            .flat_map(|t| t.rows)
            .collect()
    }

    #[test]
    fn rows_whose_gaps_never_line_up_are_no_table() {
        // Different numbers of cells, and no column position in common
        let text = "ab  cdefgh\nabcdefghijklmnopq  rstu  vw\n";
        assert_eq!(detect_tables(text, &[]).len(), 0);
    }

    #[test]
    fn rows_with_empty_cells_are_split_on_the_columns_they_share() {
        let text =
            "Region    Q2    Q3\nNorth    140   150\nSouth          200\nEast     80    90\n";
        let tables = detect_tables(text, &[]);
        assert_eq!(tables.len(), 1, "{tables:?}");
        let all: Vec<_> = tables[0].rows.iter().map(|r| r.join("|")).collect();
        assert!(all.iter().any(|r| r.contains("200")), "{all:?}");
        assert_eq!(tables[0].rows.iter().map(Vec::len).max(), Some(3));
    }

    #[test]
    fn a_blank_line_between_rows_keeps_the_table_unless_the_next_row_differs() {
        let spaced = "Item    Price\nTea     3\n\nCoffee  4\n";
        assert_eq!(detect_tables(spaced, &[]).len(), 1);
        // The header row is not one of the data rows
        assert_eq!(rows(spaced).len(), 2);
        // After a blank line a row with another number of cells starts anew
        let split = "Item    Price\nTea     3\n\nA    B    C\nD    E    F\n";
        assert_eq!(detect_tables(split, &[]).len(), 2);
    }

    #[test]
    fn headings_and_prose_are_never_table_rows() {
        let text = "2.1  Notes on the data\nFigures are unaudited and the East includes two new stores opened in August.\nTea     3\nCoffee  4\n";
        let all = rows(text);
        assert_eq!(all.len(), 2, "{all:?}");
        assert!(!is_potential_table_line("a  b", &TableConfig::default()));
        assert!(is_prose_line(&"word ".repeat(40)));
        assert!(is_prose_line("This sentence has six words and ends."));
        assert!(!is_prose_line("Tea    3    4."));
        assert!(is_prose_line("Sales of the north rose strongly again"));
        assert!(!is_prose_line("North   Sales   Rise"));
    }

    #[test]
    fn a_single_line_or_columns_that_do_not_line_up_are_no_table() {
        assert!(detect_tables("Tea     3\n", &[]).is_empty());
        let config = TableConfig::default();
        // Gaps in different places on every row: no shared column
        let scattered = [runs("a   b   c", 0), runs("abcdefghijkl   m", 0)];
        assert!(parse_table_region(&scattered, &config).is_none());
        // One column, and no rows at all
        assert!(parse_table_region(&[runs("one two", 0)], &config).is_none());
        assert!(parse_table_region(&[], &config).is_none());
    }

    #[test]
    fn at_most_twenty_tables_are_kept() {
        let one = "Item    Price\nTea     3\ntext line without gaps\n";
        assert_eq!(detect_tables(&one.repeat(30), &[]).len(), 20);
    }

    #[test]
    fn a_word_is_never_cut_between_two_columns() {
        // Before, "semi-supervised" and "majority" were split where the
        // other rows had a gap
        let text = "Parser              Training          F1\n\
                    Zhu et al. (2013)   semi-supervised   91.3\n\
                    Dyer                                  93.3\n\
                    Luong et al. (2015) [23]  multi-task  93.0\n";
        let tables = detect_tables(text, &[]);
        assert_eq!(tables.len(), 1, "{tables:?}");
        assert_eq!(
            tables[0].rows,
            [
                ["Zhu et al. (2013)", "semi-supervised", "91.3"],
                ["Dyer", "", "93.3"],
                ["Luong et al. (2015) [23]", "multi-task", "93.0"],
            ]
        );
        assert!(!tables[0].guessed);
    }

    #[test]
    fn a_row_whose_first_cell_is_empty_starts_further_right() {
        // The text of a line has no margin: the indent says where it starts
        let text = "plain   ResNet\n18 layers   27.94   27.88\n34 layers   28.54   25.03\n";
        let tables = detect_tables(text, &[12, 0, 0]);
        assert_eq!(
            tables[0].headers.as_deref(),
            Some(&["", "plain", "ResNet"].map(String::from)[..])
        );
    }

    #[test]
    fn a_table_says_when_the_place_of_a_cell_is_a_guess() {
        let text = "North   140   150\nSouth   190   200\nA note between columns  7\n";
        let tables = detect_tables(text, &[0, 0, 30]);
        assert_eq!(tables[0].rows.len(), 3);
        assert!(tables[0].guessed);
    }

    #[test]
    fn runs_go_to_the_columns_they_stand_nearest_to() {
        let row = |line| runs(line, 0);
        let columns = [(0, 4), (10, 14), (20, 24)];
        let nearest = |line| nearest_columns(&row(line), &columns);
        assert_eq!(nearest("ab        cd"), [0, 1]);
        assert_eq!(nearest("          ab        cd"), [1, 2]);
        // Two runs near one column still take two
        assert_eq!(nearest("                   a  b"), [1, 2]);
        assert_eq!(nearest(""), Vec::<usize>::new());
        // A tab separates words like a space
        assert_eq!(cell_runs("a\tb \tc"), ["a b", "c"]);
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
    fn markdown_has_a_header_row_even_when_none_was_detected() {
        let row = |cells: &[&str]| cells.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(generate_table_markdown(None, &[]), "");
        assert_eq!(
            generate_table_markdown(Some(&Vec::new()), &[row(&["a"])]),
            ""
        );
        let md = generate_table_markdown(None, &[row(&["a", "b"]), row(&["c"])]);
        assert_eq!(md, "| | |\n|---|---|\n|a|b|\n|c| |\n");
        let with = generate_table_markdown(Some(&row(&["H1", ""])), &[row(&["x", "y"])]);
        assert_eq!(with, "|H1| |\n|---|---|\n|x|y|\n");
    }

    #[test]
    fn test_find_gaps() {
        let line = "Name      Age    City";
        let gaps = find_gaps(line, 2);
        assert_ne!(gaps, Vec::<usize>::new());
        assert!(gaps.len() >= 2);
    }

    #[test]
    fn test_is_potential_table_line() {
        let config = TableConfig::default();

        // Table-like lines
        assert!(is_potential_table_line("Name      Age    City", &config));
        assert!(is_potential_table_line("Revenue   2024   2025", &config));
        assert!(is_potential_table_line("$10M      $15M   $20M", &config));

        // Not table lines
        assert!(!is_potential_table_line(
            "This is a regular sentence.",
            &config
        ));
        assert!(!is_potential_table_line("Short", &config));
        assert!(!is_potential_table_line(
            "The quick brown fox jumps over the lazy dog.",
            &config
        ));
    }

    #[test]
    fn test_is_prose_line() {
        assert!(is_prose_line(
            "The company reported strong earnings this quarter."
        ));
        assert!(is_prose_line(
            "This is a longer sentence with articles and typical prose patterns."
        ));

        assert!(!is_prose_line("Revenue   2024   2025"));
        assert!(!is_prose_line("$10M"));
    }

    #[test]
    fn test_detect_tables_simple() {
        let text = r"
Financial Summary

Item        2024      2025
Revenue     $10M      $15M
Costs       $5M       $7M
Profit      $5M       $8M

This is a paragraph of text that follows the table.
";

        let tables = detect_tables(text, &[]);
        assert!(!tables.is_empty(), "Should detect at least one table");

        let table = &tables[0];
        assert!(
            table.rows.len() >= 3,
            "Table should have at least 3 rows of data"
        );
        assert!(!table.markdown.is_empty(), "Should generate markdown");
    }

    #[test]
    fn test_detect_tables_with_header() {
        let text = r"
Name          Age    City
John          25     NYC
Jane          30     LA
Bob           35     Chicago
";

        let tables = detect_tables(text, &[]);
        assert!(!tables.is_empty());

        let table = &tables[0];
        assert!(
            table.headers.is_some(),
            "Should detect header row (Name, Age, City)"
        );
    }

    #[test]
    fn cell_runs_split_on_two_or_more_spaces() {
        assert_eq!(
            cell_runs("  Warm Sand    150   7 %  "),
            ["Warm Sand", "150", "7 %"]
        );
        assert_eq!(cell_runs("one cell"), ["one cell"]);
        assert_eq!(cell_runs("   "), Vec::<String>::new());
    }

    #[test]
    fn blank_lines_between_rows_do_not_end_a_table() {
        let text = "Region   Q3   Q4\n\nNorth   150   175\n\nSouth   200   210\n";
        let tables = detect_tables(text, &[]);
        assert_eq!(tables.len(), 1, "{tables:?}");
        assert_eq!(tables[0].rows.len(), 2);
        assert!(tables[0].headers.is_some());
    }

    #[test]
    fn a_row_with_other_cells_after_a_blank_line_starts_a_new_table() {
        let text = "Alpha   1   2\nBeta   3   4\n\nGamma   5\nDelta   6\n";
        let tables = detect_tables(text, &[]);
        assert_eq!(tables.len(), 2, "{tables:?}");
        assert_eq!(tables[0].rows[0].len(), 3);
        assert_eq!(tables[1].rows[0].len(), 2);
    }

    #[test]
    fn a_heading_line_is_not_a_table_row() {
        let text = "North   140   150\nSouth   190   200\n\n2.1  Notes on the data\n";
        let tables = detect_tables(text, &[]);
        assert_eq!(tables.len(), 1);
        assert!(
            tables[0]
                .rows
                .iter()
                .flatten()
                .all(|c| !c.contains("Notes")),
            "{tables:?}"
        );
    }

    #[test]
    fn rows_styled_alike_have_no_header() {
        // Colour codes and names: the first row is data like the rest
        let text = "#1a2332   Teal\n#2d8b8b   Seafoam\n#a8dadc   Cream\n";
        let tables = detect_tables(text, &[]);
        assert_eq!(tables.len(), 1);
        assert!(tables[0].headers.is_none(), "{tables:?}");
        assert_eq!(tables[0].rows.len(), 3);
        // ALL CAPS over Title Case is a header
        let caps = detect_tables("NAME   ROLE\nAlice   Engineer\nBruno   Designer\n", &[]);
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

    #[test]
    fn test_generate_table_markdown() {
        let headers = Some(vec![
            "Name".to_string(),
            "Age".to_string(),
            "City".to_string(),
        ]);
        let rows = vec![
            vec!["John".to_string(), "25".to_string(), "NYC".to_string()],
            vec!["Jane".to_string(), "30".to_string(), "LA".to_string()],
        ];

        let md = generate_table_markdown(headers.as_ref(), &rows);

        assert!(md.contains("|Name|Age|City|"));
        assert!(md.contains("|---|---|---|"));
        assert!(md.contains("|John|25|NYC|"));
    }

    #[test]
    fn test_generate_table_markdown_without_headers_is_valid() {
        let rows = vec![
            vec!["North".to_string(), "120".to_string()],
            vec!["South".to_string(), "90".to_string()],
        ];
        let md = generate_table_markdown(None, &rows);
        assert!(md.starts_with("| | |\n|---|---|\n|North|120|"), "{md}");
    }
}
