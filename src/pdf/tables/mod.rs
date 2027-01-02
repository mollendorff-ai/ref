//! Table detection in PDF text: columns from whitespace, header rows, Markdown.

mod header;
mod rows;

pub(super) use rows::find_gaps;

use super::layout::Line;
use header::{detect_header_row, two_line_header};
use rows::{join_cells, regions, Row, Run};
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
    /// How far from its column a cell may stand (in font sizes)
    column_tolerance: f64,
    /// How far apart two rows of one table stand at most (in font sizes)
    /// when a blank line and another number of cells say they may be two
    row_pitch: f64,
    /// How far up the page the text moves at most (in font sizes) from a label
    /// that stands beside several rows to the first of these
    label_rise: f64,
    /// Most parts of a region tried as one table
    max_joined: usize,
}

impl Default for TableConfig {
    fn default() -> Self {
        Self {
            min_gap_chars: 2,
            min_rows: 2,
            min_columns: 2,
            column_tolerance: 1.5,
            row_pitch: 2.2,
            label_rise: 12.0,
            max_joined: 40,
        }
    }
}

/// Detect tables in text from the gaps between its pieces, given where each
/// line stands on the page.
///
/// Blank lines inside a table do not end it: PDF text often has an empty line
/// between rows when the rows are spaced out on the page.
pub(super) fn detect_tables(text: &str, places: &[Line]) -> Vec<Table> {
    let config = TableConfig::default();
    let mut tables = Vec::new();
    for region in regions(text, places, &config) {
        tables.extend(tables_of(&region, &config));
    }
    tables.truncate(20);
    tables
}

/// The tables of a region: as many of its parts together as share their
/// columns, else each on its own
fn tables_of(region: &[Vec<Row>], config: &TableConfig) -> Vec<Table> {
    let mut tables = Vec::new();
    let mut rest = region;
    while !rest.is_empty() {
        let most = rest.len().min(config.max_joined);
        let joined = (2..=most).rev().find_map(|parts| {
            let table = parse_table_region(&rest[..parts].concat(), config);
            table.filter(|(_, fits)| *fits).map(|table| (parts, table))
        });
        let Some((parts, (table, _))) = joined else {
            tables.extend(alone(&rest[0], config));
            rest = &rest[1..];
            continue;
        };
        tables.push(table);
        rest = &rest[parts..];
    }
    tables
}

/// The table of these rows. When they share no columns because one row has
/// more cells than all others, the tables above and below that row, if their
/// rows are alike: three at least, with as many cells in each, more than two.
fn alone(rows: &[Row], config: &TableConfig) -> Vec<Table> {
    if let Some((table, _)) = parse_table_region(rows, config) {
        return vec![table];
    }
    let rows = &join_cells(rows)[..];
    let cells = |row: &Row| row.runs.len();
    let width = rows.iter().map(cells).max();
    let mut fullest = (0..rows.len()).filter(|&i| Some(cells(&rows[i])) == width);
    let (Some(odd), None) = (fullest.next(), fullest.next()) else {
        return Vec::new();
    };
    let sides = [&rows[..odd], &rows[odd + 1..]].into_iter();
    let alike = |side: &&[Row]| {
        let same = side
            .windows(2)
            .all(|pair| cells(&pair[0]) == cells(&pair[1]));
        same && side.len() > 2 && cells(&side[0]) > 2
    };
    let found = sides
        .filter(alike)
        .filter_map(|side| parse_table_region(side, config));
    found.map(|(table, _)| table).collect()
}

/// Parse the rows of a region into a table, and say whether all its cells
/// stand in the columns
fn parse_table_region(rows: &[Row], config: &TableConfig) -> Option<(Table, bool)> {
    let rows = &join_cells(rows)[..];
    let aligned = align(rows, config)?;
    let (headers, data_rows) = match two_line_header(rows, &aligned) {
        Some(headers) => (Some(headers), aligned.cells[2..].to_vec()),
        None => detect_header_row(&aligned.cells),
    };

    let markdown = generate_table_markdown(headers.as_ref(), &data_rows);
    let table = Table {
        headers,
        rows: data_rows,
        markdown,
        guessed: aligned.guessed,
    };
    Some((table, aligned.fits))
}

/// Rows with one cell for every column
struct Aligned {
    /// Where each column starts and ends
    columns: Vec<(f64, f64)>,
    cells: Vec<Vec<String>>,
    /// Whether the place of some cells is a guess
    guessed: bool,
    /// Whether every cell stands at, above or below its column
    fits: bool,
}

/// The cells of each row, one for every column; `None` when the rows do not
/// share columns.
///
/// The fullest rows say where the columns are. A row with fewer runs has empty
/// cells: each of its runs goes to the column it stands nearest to, in order.
/// A run is never cut, so no word and no number is split between two cells.
fn align(rows: &[Row], config: &TableConfig) -> Option<Aligned> {
    let width = rows.iter().map(|row| row.runs.len()).max()?;
    if width < config.min_columns || rows.len() < config.min_rows {
        return None;
    }
    let mut columns = vec![(0.0, 0.0); width];
    let mut full = 0.0;
    for row in rows.iter().filter(|row| row.runs.len() == width) {
        full += 1.0;
        for (column, run) in columns.iter_mut().zip(&row.runs) {
            // (the mean so far)
            column.0 += (run.start - column.0) / full;
            column.1 += (run.end - column.1) / full;
        }
    }

    let mut in_place = 0;
    let mut wide = false;
    let mut fits = true;
    let mut cells = Vec::new();
    for row in rows {
        let slack = row.size * config.column_tolerance;
        let places = nearest_columns(&row.runs, &columns);
        let mut lined_up = true;
        let mut line = vec![String::new(); width];
        for (run, &i) in row.runs.iter().zip(&places) {
            let near = run.distance(columns[i]) <= slack;
            lined_up &= near;
            fits &= near || run.overlaps(columns[i]);
            line[i].clone_from(&run.text);
            // Over the middle of two columns: it may be the cells of both
            let middles = columns.iter().filter(|(start, end)| {
                let middle = (start + end) / 2.0;
                run.start < middle && middle < run.end
            });
            wide |= !cells.is_empty() && middles.count() > 1;
        }
        in_place += usize::from(lined_up || row.runs.len() == width);
        cells.push(line);
    }
    (2 * in_place > rows.len()).then_some(Aligned {
        columns,
        cells,
        guessed: wide || in_place < rows.len(),
        fits,
    })
}

/// The column of each run of a row, left to right, no two in the same one,
/// with the smallest total distance
fn nearest_columns(row: &[Run], columns: &[(f64, f64)]) -> Vec<usize> {
    // best[i][j]: the least distance for the first i runs in the first j columns
    let mut best = vec![vec![0.0; columns.len() + 1]; row.len() + 1];
    for i in 1..=row.len() {
        best[i][0] = f64::INFINITY;
        for j in 1..=columns.len() {
            let here: f64 = best[i - 1][j - 1] + row[i - 1].distance(columns[j - 1]);
            best[i][j] = here.min(best[i][j - 1]);
        }
    }
    let mut places = Vec::new();
    let mut j = columns.len();
    for i in (1..=row.len()).rev() {
        while j > i && best[i][j] >= best[i][j - 1] {
            j -= 1;
        }
        j -= 1;
        places.push(j);
    }
    places.reverse();
    places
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
    use super::rows::cell_runs;
    use super::*;

    /// Text as it would come from a page: 5 points for each character, 12 for
    /// each line, from these columns
    pub(super) fn placed(text: &str, indents: &[usize]) -> Vec<Line> {
        let mut lines = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let indent = indents.get(i).copied().unwrap_or(0);
            let mut place = Line {
                y: f64::from(u32::try_from(i).unwrap()) * 12.0,
                size: 10.0,
                spans: Vec::new(),
                words: Vec::new(),
            };
            let points = |at: usize| f64::from(u32::try_from(at).unwrap()) * 5.0;
            let mut spaces = 2;
            for (at, c) in (indent..).zip(line.chars()) {
                if c == ' ' || c == '\t' {
                    spaces += 1;
                } else {
                    if spaces >= 2 {
                        place.spans.push((points(at), 0.0));
                    }
                    if spaces >= 1 {
                        place.words.push((points(at), 0.0));
                    }
                    place.spans.last_mut().unwrap().1 = points(at + 1);
                    place.words.last_mut().unwrap().1 = points(at + 1);
                    spaces = 0;
                }
            }
            lines.push(place);
        }
        lines
    }

    pub(super) fn tables_in(text: &str) -> Vec<Table> {
        detect_tables(text, &placed(text, &[]))
    }

    pub(super) fn row(line: &str, indent: usize) -> Row {
        Row::new(line, &placed(line, &[indent])[0])
    }

    pub(super) fn rows(text: &str) -> Vec<Vec<String>> {
        tables_in(text).into_iter().flat_map(|t| t.rows).collect()
    }

    #[test]
    fn a_row_with_more_cells_than_the_others_does_not_cost_the_table() {
        // IRS Form 1040, lines 7a to 11a: 7b asks for two boxes
        let line = |no, text, last| format!("{no:<4}{text:<56}{last}\n");
        let odd = "7b  Check if:  Not required      Includes it\n".to_string();
        let even = [
            line("8", "Additional income", "8"),
            line("9", "Total income", "9"),
            line("10", "Adjustments to it", "10"),
        ];
        let even = even.concat();
        let first = line("7a", "Capital gain", "7a");
        // Two such rows may be rows of another table
        let twice = [&first, &odd, &odd, &even].map(String::as_str);
        assert!(tables_in(&twice.concat()).is_empty());
        let tables = tables_in(&[first, odd, even].concat());
        assert_eq!(tables.len(), 1, "{tables:?}");
        assert_eq!(tables[0].rows.len(), 3);
        assert_eq!(tables[0].rows[0], ["8", "Additional income", "8"]);
        // Rows of two cells on its sides may be anything
        let even = "(a)   Yes\n(b)     In the U.S.\n(c)        No\n";
        let odd = format!("{:60}x  y  z  w\n", "");
        assert!(tables_in(&[even, &odd, even].concat()).is_empty());
    }

    #[test]
    fn rows_whose_gaps_never_line_up_are_no_table() {
        // Different numbers of cells, and no column position in common
        let text = "ab  cdefgh\nabcdefghijklmnopq  rstu  vw\n";
        assert_eq!(tables_in(text).len(), 0);
    }

    #[test]
    fn rows_with_empty_cells_are_split_on_the_columns_they_share() {
        let text =
            "Region    Q2    Q3\nNorth    140   150\nSouth          200\nEast     80    90\n";
        let tables = tables_in(text);
        assert_eq!(tables.len(), 1, "{tables:?}");
        let all: Vec<_> = tables[0].rows.iter().map(|r| r.join("|")).collect();
        assert!(all.iter().any(|r| r.contains("200")), "{all:?}");
        assert_eq!(tables[0].rows.iter().map(Vec::len).max(), Some(3));
    }

    #[test]
    fn a_single_line_or_columns_that_do_not_line_up_are_no_table() {
        assert!(tables_in("Tea     3\n").is_empty());
        let config = TableConfig::default();
        // Gaps in different places on every row: no shared column
        let scattered = [row("a   b   c", 0), row("abcdefghijkl   m", 0)];
        assert!(parse_table_region(&scattered, &config).is_none());
        // One column, and no rows at all
        assert!(parse_table_region(&[row("one two", 0), row("three", 0)], &config).is_none());
        assert!(parse_table_region(&[], &config).is_none());
    }

    #[test]
    fn at_most_twenty_tables_are_kept() {
        let one = "Item    Price\nTea     3\ntext line without gaps\n";
        assert_eq!(tables_in(&one.repeat(30)).len(), 20);
    }

    #[test]
    fn a_word_is_never_cut_between_two_columns() {
        // Before, "semi-supervised" and "majority" were split where the
        // other rows had a gap
        let text = "Parser              Training          F1\n\
                    Zhu et al. (2013)   semi-supervised   91.3\n\
                    Dyer                                  93.3\n\
                    Luong et al. (2015) [23]  multi-task  93.0\n";
        let tables = tables_in(text);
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
        let tables = detect_tables(text, &placed(text, &[12, 0, 0]));
        assert_eq!(
            tables[0].headers.as_deref(),
            Some(&["", "plain", "ResNet"].map(String::from)[..])
        );
    }

    #[test]
    fn a_table_says_when_the_place_of_a_cell_is_a_guess() {
        let text = "North   140   150\nSouth   190   200\nA note between columns  7\n";
        let tables = detect_tables(text, &placed(text, &[0, 0, 30]));
        assert_eq!(tables[0].rows.len(), 3);
        assert!(tables[0].guessed);
    }

    #[test]
    fn rows_spaced_out_on_the_page_stay_one_table() {
        // A blank line before every row, and rows with other cells
        let text = "Model        BLEU           Cost\n\n\
                    \u{20}           DE     FR      DE    FR\n\n\
                    ByteNet      23.75\n\n\
                    Deep-Att            39.2          1.0\n\n\
                    GNMT         24.6   39.92   2.3   1.4\n\n\
                    ConvS2S      25.16  40.46   9.6   1.5\n";
        let mut lines = placed(text, &[]);
        for (line, y) in lines.iter_mut().zip(0_u32..) {
            line.y = f64::from(y) * 8.0;
        }
        let tables = detect_tables(text, &lines);
        assert_eq!(tables.len(), 1, "{tables:?}");
        assert_eq!(
            tables[0].headers.as_deref(),
            Some(&["Model", "BLEU DE", "BLEU FR", "Cost DE", "Cost FR"].map(String::from)[..])
        );
        assert_eq!(tables[0].rows[0], ["ByteNet", "23.75", "", "", ""]);
        assert_eq!(tables[0].rows[1], ["Deep-Att", "", "39.2", "", "1.0"]);
        // Further apart, they are tables of their own
        assert_eq!(tables_in(&text.replace("\n\n", "\n\n\n")).len(), 1);
    }

    #[test]
    fn parts_that_share_no_columns_are_not_joined() {
        let text =
            "ab  cd\nab  cd\n\nabcdefghijkl  mnopqrstuvw  xy\nabcdefghijkl  mnopqrstuvw  xy\n";
        let mut lines = placed(text, &[]);
        lines[3].y = 24.0;
        lines[4].y = 36.0;
        lines[3].spans = vec![(200.0, 260.0), (270.0, 325.0), (335.0, 345.0)];
        lines[4].spans = lines[3].spans.clone();
        let widths =
            |tables: Vec<Table>| tables.iter().map(|t| t.rows[0].len()).collect::<Vec<_>>();
        assert_eq!(widths(detect_tables(text, &lines)), [2, 3]);
    }

    #[test]
    fn a_cell_across_two_columns_is_a_guess() {
        let text = "3   768  12   5.84\n6   768  3    5.24\n12  768 123   3.99\n";
        assert!(tables_in(text)[0].guessed);
        // The first row may be headings over several columns
        let heading = "Size   Accuracy\n12   768   81.9   84.8\n6    768   80.6   82.2\n";
        let lines = placed(heading, &[0, 0, 0]);
        assert!(!detect_tables(heading, &lines)
            .iter()
            .any(|table| table.guessed));
    }

    #[test]
    fn runs_go_to_the_columns_they_stand_nearest_to() {
        let columns = [(0.0, 20.0), (50.0, 70.0), (100.0, 120.0)];
        let nearest = |line| nearest_columns(&row(line, 0).runs, &columns);
        assert_eq!(nearest("ab        cd"), [0, 1]);
        assert_eq!(nearest("          ab        cd"), [1, 2]);
        // Two runs near one column still take two
        assert_eq!(nearest("                   a  b"), [1, 2]);
        assert_eq!(nearest_columns(&[], &columns), Vec::<usize>::new());
        // A tab separates words like a space
        assert_eq!(cell_runs("a\tb \tc"), ["a b", "c"]);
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
    fn test_detect_tables_simple() {
        let text = r"
Financial Summary

Item        2024      2025
Revenue     $10M      $15M
Costs       $5M       $7M
Profit      $5M       $8M

This is a paragraph of text that follows the table.
";

        let tables = tables_in(text);
        assert!(!tables.is_empty(), "Should detect at least one table");

        let table = &tables[0];
        assert!(
            table.rows.len() >= 3,
            "Table should have at least 3 rows of data"
        );
        assert!(!table.markdown.is_empty(), "Should generate markdown");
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
