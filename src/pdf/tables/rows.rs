//! The lines of a PDF's text that may be the rows of a table, and their cells.

use super::header::has_numeric_value;
use super::TableConfig;
use crate::pdf::headings::{detect_heading, HeadingConfig};
use crate::pdf::layout::Line;

/// A piece of a line between column gaps, and where it stands on the page
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Run {
    pub(super) start: f64,
    pub(super) end: f64,
    pub(super) text: String,
}

impl Run {
    /// How far the run is from a column: columns line up on the left, on the
    /// right (numbers) or in the middle
    pub(super) fn distance(&self, column: (f64, f64)) -> f64 {
        let (start, end) = column;
        (self.start - start)
            .abs()
            .min((self.end - end).abs())
            .min(self.off_middle(column))
    }

    /// How far the middle of the run is from the middle of a column
    pub(super) fn off_middle(&self, (start, end): (f64, f64)) -> f64 {
        (self.start + self.end - start - end).abs() / 2.0
    }

    /// Whether the run stands above or below some of a column
    pub(super) fn overlaps(&self, (start, end): (f64, f64)) -> bool {
        self.start < end && start < self.end
    }
}

/// A line that may be the row of a table: its height on the page, its font
/// size and its cells
#[derive(Debug, Clone)]
pub(super) struct Row {
    pub(super) y: f64,
    pub(super) size: f64,
    pub(super) runs: Vec<Run>,
    /// Whether it was put together from lines, see [`Row::take_stacked`]
    pub(super) stacked: bool,
}

impl Row {
    pub(super) fn new(line: &str, place: &Line) -> Self {
        let runs = cell_runs(line).into_iter().zip(&place.spans);
        Self {
            y: place.y,
            size: place.size,
            stacked: false,
            runs: runs
                .map(|(text, &(start, end))| Run { start, end, text })
                .collect(),
        }
    }

    /// How far down the page this row is from another, in font sizes
    pub(super) fn below(&self, other: &Self) -> f64 {
        (self.y - other.y) / self.size
    }

    /// Whether this row's only cell goes on with a cell of the row right
    /// above, which is not the first ("Sequential" over "Operations"). A row
    /// of two cells may be a bullet and its text, so it says nothing.
    pub(super) fn continues(&self, above: &Self, config: &TableConfig) -> bool {
        let slack = self.size * config.column_tolerance;
        let within = |run: &Run| {
            let cells = above.runs.iter().skip(1);
            let mut under = cells.filter(|cell| run.overlaps((cell.start, cell.end)));
            under.any(|cell| run.start > cell.start - slack && run.end < cell.end + slack)
        };
        let [run] = &self.runs[..] else { return false };
        above.runs.len() > 2 && (0.0..1.5).contains(&self.below(above)) && within(run)
    }

    /// Whether some cell is a number
    pub(super) fn has_numbers(&self) -> bool {
        self.runs.iter().any(|run| has_numeric_value(&run.text))
    }

    /// Take in the next line of a row that is drawn cell by cell, each cell of
    /// two lines: the line starts with the rest of this row's last cell, and
    /// goes on with the next cell, back at the height of the first lines.
    /// Gives the line back when it is not one.
    pub(super) fn take_stacked(&mut self, line: Self) -> Option<Self> {
        let [.., before, last] = &mut self.runs[..] else {
            return Some(line);
        };
        let [first, rest @ ..] = &line.runs[..] else {
            return Some(line);
        };
        let under = first.start > before.end && first.overlaps((last.start, last.end));
        let moved = (line.y - self.y).abs() / self.size;
        let goes_on = match rest {
            [cell, ..] => moved < 0.3 && cell.start > last.end,
            [] => moved < 1.5 && self.stacked,
        };
        if !(under && goes_on) {
            return Some(line);
        }
        last.text = format!("{} {}", last.text, first.text);
        last.start = last.start.min(first.start);
        last.end = last.end.max(first.end);
        self.runs.extend_from_slice(rest);
        self.stacked = true;
        None
    }

    /// Whether this row's only cell stands beside several rows, of which
    /// `next` is the first: the text goes on higher up and to the right
    pub(super) fn labels(&self, next: &Self, config: &TableConfig) -> bool {
        let [run] = &self.runs[..] else { return false };
        let right = next.runs.first().is_some_and(|cell| cell.start > run.end);
        right && (0.2..config.label_rise).contains(&self.below(next))
    }
}

/// The lines that may be tables. A region is made of parts, where a blank line
/// stands between two rows with different numbers of cells.
pub(super) fn regions(text: &str, places: &[Line], config: &TableConfig) -> Vec<Vec<Vec<Row>>> {
    let blank = |line: &str| line.trim().is_empty();
    // Turned text (the words of a picture) is no row
    let is_row = |line: &str, place: &Line| {
        place.size > 0.0 && is_potential_table_line(line, config) && !is_heading_line(line)
    };
    let lines: Vec<(&str, &Line)> = text.lines().zip(places).collect();
    let mut regions = Vec::new();
    let mut region: Vec<Vec<Row>> = Vec::new();
    let mut blank_since_last = false;
    let mut label: Vec<Run> = Vec::new();

    for (i, &(line, place)) in lines.iter().enumerate() {
        if blank(line) {
            blank_since_last = true;
            continue;
        }
        let mut row = Row::new(line, place);
        let above = region.last_mut().and_then(|part| part.last_mut());
        if let (Some(above), false) = (above, blank_since_last) {
            match above.take_stacked(row) {
                Some(line) => row = line,
                None => continue,
            }
        }
        let mut takes = is_row(line, place);
        let above = region.last().and_then(|part| part.last());
        let next = lines[i + 1..].iter().find(|(line, _)| !blank(line));
        let next = next.filter(|(line, place)| is_row(line, place));
        if let (Some(above), Some(&(line, place)), false) = (above, next, takes) {
            if row.labels(&Row::new(line, place), config) {
                label = row.runs;
                continue;
            }
            takes = !blank_since_last && row.continues(above, config);
        }
        row.runs.splice(0..0, label.drain(..));
        let differs = above.is_some_and(|above| above.runs.len() != row.runs.len());
        // Too far down for a row of the same table, or the first of another:
        // its caption, or headings after numbers
        let far = above.is_some_and(|above| !(0.0..config.row_pitch).contains(&row.below(above)));
        let far = far || is_caption(line) || !row.has_numbers() && has_data(&region);
        if !takes || blank_since_last && differs && far {
            regions.push(std::mem::take(&mut region));
        }
        if takes {
            match region.last_mut() {
                Some(part) if !(blank_since_last && differs) => part.push(row),
                _ => region.push(vec![row]),
            }
        }
        blank_since_last = false;
    }
    regions.push(region);
    regions
}

/// Whether a line is the caption of a table or a figure ("Table 2: Results")
pub(super) fn is_caption(line: &str) -> bool {
    let mut words = line.split_whitespace();
    let named = matches!(words.next(), Some("Table" | "Figure" | "Fig."));
    named && words.next().is_some_and(has_numeric_value)
}

/// Whether some row of a region has numbers
pub(super) fn has_data(region: &[Vec<Row>]) -> bool {
    region.iter().flatten().any(Row::has_numbers)
}

/// The cells of a line: text runs separated by two or more spaces
pub(super) fn cell_runs(line: &str) -> Vec<String> {
    let mut runs: Vec<String> = Vec::new();
    let mut spaces = 2;
    for c in line.chars() {
        if c == ' ' || c == '\t' {
            spaces += 1;
            continue;
        }
        match runs.last_mut() {
            Some(run) if spaces < 2 => {
                run.extend((spaces == 1).then_some(' '));
                run.push(c);
            }
            _ => runs.push(c.to_string()),
        }
        spaces = 0;
    }
    runs
}

/// A line that is a confident heading ("2.1  Notes on the data") is never a
/// table row, even when a gap separates its number from its title
pub(super) fn is_heading_line(line: &str) -> bool {
    find_gaps(line.trim(), 2).len() < 2
        && detect_heading(line.trim(), &HeadingConfig::default())
            .is_some_and(|h| h.confidence >= 0.8)
}

/// Check if a line looks like it could be part of a table
pub(super) fn is_potential_table_line(line: &str, config: &TableConfig) -> bool {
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
pub(in crate::pdf) fn find_gaps(line: &str, min_gap: usize) -> Vec<usize> {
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
pub(super) fn is_prose_line(line: &str) -> bool {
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

#[cfg(test)]
mod tests {
    use super::super::tests::{placed, row, rows, tables_in};
    use super::*;
    use crate::pdf::tables::detect_tables;

    #[test]
    fn a_blank_line_between_rows_keeps_the_table_unless_the_next_row_differs() {
        let spaced = "Item    Price\nTea     3\n\nCoffee  4\n";
        assert_eq!(tables_in(spaced).len(), 1);
        // The header row is not one of the data rows
        assert_eq!(rows(spaced).len(), 2);
        // After a blank line a row with another number of cells starts anew
        let split = "Item    Price\nTea     3\n\nA    B    C\nD    E    F\n";
        assert_eq!(tables_in(split).len(), 2);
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
    fn a_label_beside_several_rows_goes_to_the_first() {
        // It is drawn before the rows, at the height of their middle
        let text = "base   6   512   4.92\n(A)\n1   5.29\n4   5.00\n16   4.91\n";
        let mut lines = placed(text, &[]);
        let spans = [(35.0, 40.0), (85.0, 105.0)];
        for (i, y) in [(1, 24.0), (2, 12.0), (3, 24.0), (4, 36.0)] {
            lines[i].y = y;
            lines[i].spans = spans.to_vec();
        }
        lines[1].spans = vec![(0.0, 15.0)];
        let tables = detect_tables(text, &lines);
        assert_eq!(tables.len(), 1, "{tables:?}");
        assert_eq!(tables[0].rows[1], ["(A)", "1", "", "5.29"]);
        assert_eq!(tables[0].rows[2], ["", "4", "", "5.00"]);
        // With no row to its right, it is a line like any other
        let config = TableConfig::default();
        assert!(!row("a   b", 0).labels(&row("c   d", 0), &config));
        lines[2].spans = vec![(0.0, 5.0), (85.0, 105.0)];
        assert_eq!(detect_tables(text, &lines)[0].rows.len(), 3);
    }

    #[test]
    fn headings_after_numbers_and_captions_start_a_new_table() {
        // Blocks under each other, with a blank line and other cells
        let text = "Model   CoLA   SST\nBase   51.1   95.2\n\nRTE   WNLI\n80.1   78.8\n";
        let mut lines = placed(text, &[]);
        lines[1].spans = lines[0].spans.clone();
        lines[3].spans = lines[0].spans[1..].to_vec();
        lines[4].spans = lines[3].spans.clone();
        lines[3].y = 24.0;
        lines[4].y = 36.0;
        assert_eq!(detect_tables(text, &lines).len(), 2);
        let numbers = text.replace("RTE   WNLI", "70.1   68.8");
        assert_eq!(detect_tables(&numbers, &lines).len(), 1);
        // The caption is no row
        let text = "Model   CoLA   SST\nBase   51.1   95.2\n\nTable 2:  Results\n";
        let mut lines = placed(text, &[]);
        lines[1].spans = lines[0].spans.clone();
        lines[3].y = 24.0;
        let tables = detect_tables(text, &lines);
        assert!(!tables[0].markdown.contains("Results"), "{tables:?}");
        for no in ["Table   Price", "Tables 2", ""] {
            assert!(!is_caption(no), "{no}");
        }
        assert!(is_caption("Figure 3: Loss") && is_caption("Fig. 3"));
    }

    #[test]
    fn a_row_drawn_cell_by_cell_is_one_row() {
        // Each cell of the second row has two lines, drawn one after the other
        let text = "SAT     7 %    700 / 800    690 / 800\nUSABO   3 %    87 / 150\n\
                    (99th)     43 / 150\n(31st)\nLSAT    39 %   161 / 170    167 / 170\n";
        let mut lines = placed(text, &[]);
        let spans = [(0.0, 25.0), (40.0, 55.0), (75.0, 120.0), (135.0, 180.0)];
        lines[0].spans = spans.to_vec();
        lines[1].spans = spans[..3].to_vec();
        lines[2].spans = vec![(80.0, 110.0), spans[3]];
        lines[3].spans = vec![(140.0, 170.0)];
        lines[4].spans = spans.to_vec();
        lines[2].y = 12.0;
        lines[3].y = 20.0;
        lines[4].y = 32.0;
        let tables = detect_tables(text, &lines);
        assert_eq!(tables.len(), 1, "{tables:?}");
        let whole = "|USABO|3 %|87 / 150 (99th)|43 / 150 (31st)|\n|LSAT|";
        assert!(tables[0].markdown.contains(whole), "{tables:?}");
        // Not under a row of one cell, and no line without cells
        assert!(row("a", 0).take_stacked(row("b", 0)).is_some());
        assert!(row("a   b", 0).take_stacked(row(" ", 0)).is_some());
    }

    #[test]
    fn turned_text_is_no_table() {
        // The words of a picture, printed up the page
        let text = "It   is   in\nthis   spirit   that\n";
        let mut lines = placed(text, &[]);
        assert_eq!(detect_tables(text, &lines).len(), 1);
        for line in &mut lines {
            line.size = 0.0;
        }
        assert_eq!(detect_tables(text, &lines).len(), 0);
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
        let tables = tables_in(text);
        assert_eq!(tables.len(), 1, "{tables:?}");
        assert_eq!(tables[0].rows.len(), 2);
        assert!(tables[0].headers.is_some());
    }

    #[test]
    fn a_row_with_other_cells_after_a_blank_line_starts_a_new_table() {
        let text = "Alpha   1   2\nBeta   3   4\n\nGamma   5\nDelta   6\n";
        let tables = tables_in(text);
        assert_eq!(tables.len(), 2, "{tables:?}");
        assert_eq!(tables[0].rows[0].len(), 3);
        assert_eq!(tables[1].rows[0].len(), 2);
    }

    #[test]
    fn a_heading_line_is_not_a_table_row() {
        let text = "North   140   150\nSouth   190   200\n\n2.1  Notes on the data\n";
        let tables = tables_in(text);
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
}
