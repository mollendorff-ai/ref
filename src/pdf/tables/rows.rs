//! The lines of a PDF's text that may be the rows of a table, and their cells.

use super::header::has_numeric_value;
use super::TableConfig;
use crate::pdf::headings::{detect_heading, ends_with_year, HeadingConfig};
use crate::pdf::layout::Line;

/// How near a run stands to the one before it, when the two are less than a
/// column gap apart
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Near {
    /// Both are numbers
    Numbers,
    /// Further than words stand apart
    Words,
    /// Hardly further than the words of its line
    Very,
}

/// A piece of a line between column gaps, and where it stands on the page
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Run {
    pub(super) start: f64,
    pub(super) end: f64,
    pub(super) text: String,
    /// Set when it may be one cell with the run before it, see [`join_cells`]
    pub(super) near: Option<Near>,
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

    /// Whether its text is a number, see [`is_value`]
    fn is_value(&self) -> bool {
        is_value(&self.text)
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

/// The pieces of a run that stand further apart than the words of its line,
/// though less than a column gap: cells of a table whose columns stand close
/// together ("86.0 91.7"), or the words of a line that is spaced out
fn split_near(text: &str, (start, end): (f64, f64), place: &Line) -> Vec<Run> {
    let within = |word: &&(f64, f64)| start <= word.0 && word.1 <= end;
    let places: Vec<(f64, f64)> = place.words.iter().filter(within).copied().collect();
    let words: Vec<&str> = text.split(' ').collect();
    let run = |text: &str, (start, end): (f64, f64), near| Run {
        start,
        end,
        text: text.to_string(),
        near,
    };
    if words.len() != places.len() {
        return vec![run(text, (start, end), None)];
    }
    let mut runs: Vec<Run> = vec![run(words[0], places[0], None)];
    for i in 1..words.len() {
        let last = runs.len() - 1;
        // (a subscript under a superscript may end further left)
        let gap = (places[i].0 - runs[last].end) / place.size;
        let (before, word) = (words[i - 1], words[i]);
        let space = word_space(place, places[i].0);
        let near = if is_value(before) && is_value(word) {
            Near::Numbers
        } else if gap > WORD_GAP_EM.max(space * 1.6) {
            Near::Words
        } else {
            Near::Very
        };
        let alike = near != Near::Numbers && gap < space * 1.35;
        let one_number = gap < WORD_GAP_EM && is_grouped(before, word);
        // (dots lead to a page number)
        let dots = before == "." || word == ".";
        if gap < NEAR_GAP_EM || alike || one_number || dots {
            runs[last].text = format!("{} {word}", runs[last].text);
            runs[last].end = runs[last].end.max(places[i].1);
        } else {
            runs.push(run(word, places[i], Some(near)));
        }
    }
    runs
}

/// The runs without the dots that lead the eye to a number at the end of the
/// line ("income . . . . 8a"), each of which may stand a column gap from the
/// next. A dot for a missing value stands further from its neighbours.
fn without_leaders(runs: Vec<Run>, size: f64) -> Vec<Run> {
    let mut kept: Vec<Run> = Vec::new();
    let mut last_dot = None;
    for run in runs {
        let words = without_dots(&run.text);
        let near = last_dot.is_some_and(|end: f64| run.start - end < size * LEADER_GAP_EM);
        last_dot = (words != run.text).then_some(run.end);
        match kept.last_mut() {
            Some(before) if near && words.is_empty() => {
                // (the first of the dots may stand in the run before)
                before.text = without_dots(&before.text).to_string();
            }
            _ => kept.push(run),
        }
    }
    kept.retain(|run| !run.text.is_empty());
    kept
}

/// The text without the dots set apart at its end: "income . ."
fn without_dots(text: &str) -> &str {
    let words = text.trim_end_matches(" .");
    if words == "." {
        ""
    } else {
        words
    }
}

/// Whether two words may be one number, its thousands set apart: "1 234"
fn is_grouped(before: &str, word: &str) -> bool {
    let digits = |text: &str| text.chars().take_while(char::is_ascii_digit).count();
    (1..=3).contains(&digits(before)) && digits(before) == before.len() && digits(word) == 3
}

/// Whether a word is a number, or the dash that stands for one
fn is_value(word: &str) -> bool {
    has_numeric_value(word) || ["-", "–", "—"].contains(&word)
}

/// The rows with each two runs that stand near to each other as one cell,
/// unless more of the other rows have a gap there than have text across it.
/// Where the gap is hardly wider than a word space, most of them must have it.
pub(super) fn join_cells(rows: &[Row]) -> Vec<Row> {
    let is_gap = |at: usize, start: f64, end: f64, near: Near| {
        let others = rows.iter().enumerate().filter(|(i, _)| *i != at);
        let (mut gaps, mut across) = (0, 0);
        for (_, row) in others {
            let mut pairs = row.runs.windows(2);
            let gap = pairs.find(|pair| pair[0].end < end && start < pair[1].start);
            // (numbers on both sides say more than words)
            gaps += gap.map_or(0, |pair| 1 + usize::from(pair.iter().all(Run::is_value)));
            let over = |run: &Run| run.start < start && end < run.end;
            across += usize::from(row.runs.iter().any(over));
        }
        match near {
            Near::Numbers => gaps > across,
            Near::Words => gaps > across.max(1),
            Near::Very => gaps > across.max(1) * 2 && gaps * 2 >= rows.len(),
        }
    };
    let join = |(at, row): (usize, &Row)| {
        let mut runs: Vec<Run> = Vec::new();
        for run in &row.runs {
            match (runs.last_mut(), run.near) {
                (Some(last), Some(near)) if !is_gap(at, last.end, run.start, near) => {
                    last.text = format!("{} {}", last.text, run.text);
                    last.end = last.end.max(run.end);
                }
                _ => runs.push(run.clone()),
            }
        }
        Row {
            runs,
            ..row.clone()
        }
    };
    rows.iter().enumerate().map(join).collect()
}

/// The smallest space between two words of this line (in font sizes) but for
/// the one before the word at `start`: they are all alike in justified text.
/// 0 when there is no other.
fn word_space(place: &Line, start: f64) -> f64 {
    let pairs = place
        .words
        .windows(2)
        .filter(|pair| (pair[1].0 - start).abs() > 0.01);
    let gaps = pairs.map(|pair| (pair[1].0 - pair[0].1) / place.size);
    let spaces = gaps.filter(|gap| (0.1..WORD_GAP_EM).contains(gap));
    Some(spaces.fold(WORD_GAP_EM, f64::min))
        .filter(|least| *least < WORD_GAP_EM)
        .unwrap_or(0.0)
}

/// A gap inside a run at least this wide (in font sizes) may be one between
/// two columns. A word space is about 0.25; the columns of a table in a narrow
/// page column stand 0.5 to 0.8 apart.
const NEAR_GAP_EM: f64 = 0.45;

/// The dots that lead to a number stand no further apart than this (in font
/// sizes); in IRS forms it is 1 to 2
const LEADER_GAP_EM: f64 = 2.5;

/// Words are seldom further apart than this (0.6 in a font for code)
const WORD_GAP_EM: f64 = 0.61;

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
            runs: without_leaders(
                runs.flat_map(|(text, span)| split_near(&text, *span, place))
                    .collect(),
                place.size,
            ),
        }
    }

    /// How many cells it has, the least it may be
    fn cells(&self) -> usize {
        let apart = self.runs.iter().filter(|run| run.near != Some(Near::Very));
        apart.count()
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
        let differs = above.is_some_and(|above| above.cells() != row.cells());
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
/// table row, even when a gap separates its number from its title. Nor is the
/// line of a reference that starts with its year ("2022.  Scaling laws").
pub(super) fn is_heading_line(line: &str) -> bool {
    let line = line.trim();
    let dated = line.split(' ').next().is_some_and(ends_with_year);
    let heading = detect_heading(line, &HeadingConfig::default());
    find_gaps(line, 2).len() < 2 && (dated || heading.is_some_and(|h| h.confidence >= 0.8))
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

    /// The cells of each row once those that stand near are joined or not, given
    /// the words of each line with the gap before them, in font sizes of 10
    fn near_cells(lines: &[&[(f64, &str)]]) -> Vec<Vec<String>> {
        let rows: Vec<Row> = lines
            .iter()
            .map(|words| {
                let mut line = Line {
                    size: 10.0,
                    ..Line::default()
                };
                let (mut text, mut x) = (String::new(), 0.0);
                for &(gap, word) in *words {
                    let start = x + gap * 10.0;
                    x = start + 5.0 * f64::from(u32::try_from(word.len()).unwrap());
                    line.words.push((start, x));
                    if gap < 1.0 && !text.is_empty() {
                        text.push(' ');
                        line.spans.last_mut().unwrap().1 = x;
                    } else {
                        text.push_str("   ");
                        line.spans.push((start, x));
                    }
                    text.push_str(word);
                }
                Row::new(&text, &line)
            })
            .collect();
        let cells = |row: Row| row.runs.into_iter().map(|run| run.text).collect();
        join_cells(&rows).into_iter().map(cells).collect()
    }

    #[test]
    fn columns_less_than_a_font_size_apart_are_told_apart() {
        // arXiv 1810.04805, Tables 2 and 5
        let rows = near_cells(&[
            &[(0.0, "#1"), (0.25, "Single"), (2.7, "-"), (1.5, "-")],
            &[(0.0, "BERT"), (0.25, "base"), (1.9, "84.1"), (0.73, "90.9")],
        ]);
        assert_eq!(rows[1], ["BERT base", "84.1", "90.9"]);
        assert_eq!(rows[0], ["#1 Single", "-", "-"]);
        let headings = near_cells(&[
            &[
                (0.0, "Tasks"),
                (4.0, "MNLI"),
                (0.73, "QNLI"),
                (0.73, "MRPC"),
            ],
            &[(0.0, "BERT"), (4.5, "84.4"), (0.8, "88.4"), (0.7, "86.7")],
        ]);
        assert_eq!(headings[0], ["Tasks", "MNLI", "QNLI", "MRPC"]);
    }

    #[test]
    fn a_gap_hardly_wider_than_a_space_needs_most_rows_to_have_it() {
        // arXiv 1704.04861, Table 13: 0.5 apart
        let header: &[(f64, &str)] = &[(0.0, "AP"), (2.0, "Mult-Adds"), (0.5, "Parameters")];
        let row: &[(f64, &str)] = &[(0.0, "21"), (3.0, "34.9"), (2.5, "33.1")];
        assert_eq!(near_cells(&[header, row])[0].len(), 2);
        assert_eq!(near_cells(&[header, row, row])[0].len(), 3);
        // Text across the gap in other rows says that it is none
        let across: &[(f64, &str)] = &[(0.0, "AP"), (2.0, "Mult-Adds-and-Parameters")];
        assert_eq!(near_cells(&[header, row, row, across])[0].len(), 3);
        assert_eq!(near_cells(&[header, row, row, across, across])[0].len(), 2);
    }

    #[test]
    fn words_spaced_out_evenly_are_one_cell() {
        // A line of justified text, as wide apart as some columns
        let text: &[(f64, &str)] = &[(0.0, "sian"), (0.55, "error"), (0.55, "units"), (1.2, "In")];
        assert_eq!(
            near_cells(&[text, text, text])[0],
            ["sian error units", "In"]
        );
        // Dots that lead to a page number
        let dots: &[(f64, &str)] = &[(0.0, "Data"), (0.7, "."), (0.7, "."), (1.2, "8")];
        assert_eq!(near_cells(&[dots, dots, dots])[0], ["Data . .", "8"]);
        // Code: a fixed width, 0.6 for a space
        let code: &[(f64, &str)] = &[(0.0, "int"), (0.6, "i"), (0.6, "="), (1.2, "0;")];
        assert_eq!(near_cells(&[code, code, code])[0], ["int i =", "0;"]);
    }

    #[test]
    fn dots_that_lead_to_a_number_are_no_cells() {
        // IRS Form W-4: the dots stand 1.5 to 2 font sizes apart
        let dot = (1.2, ".");
        let line: &[(f64, &str)] = &[(0.0, "income"), (0.3, "."), dot, dot, dot, (2.0, "8a")];
        assert_eq!(near_cells(&[line, line])[0], ["income", "8a"]);
        // A dot for a missing value stands in its column
        let row: &[(f64, &str)] = &[(0.0, "Tea"), (3.0, "."), (3.0, "."), (3.0, "7")];
        assert_eq!(near_cells(&[row, row])[0], ["Tea", ".", ".", "7"]);
    }

    #[test]
    fn a_subscript_under_a_superscript_opens_no_gap() {
        // "Emiss T ∈", with the T back under the "miss" (arXiv 1207.7214)
        let line = |text| {
            let mut place = placed(text, &[]).remove(0);
            place.words[1] = (10.0, 15.0);
            place.words[2].0 = 28.0;
            Row::new(text, &place)
        };
        let rows = ["Emiss T in   7", "Emiss T in   8", "Emiss T in   9"].map(line);
        assert_eq!(join_cells(&rows)[0].runs[0].text, "Emiss T in");
    }

    #[test]
    fn a_number_with_its_thousands_set_apart_is_one_cell() {
        let row: &[(f64, &str)] = &[(0.0, "Tea"), (2.0, "1"), (0.6, "234"), (0.6, "567")];
        assert_eq!(near_cells(&[row, row, row])[0], ["Tea", "1 234 567"]);
        // Further apart, and where the digits are no such group, they are two
        let row: &[(f64, &str)] = &[(0.0, "Tea"), (2.0, "12"), (0.73, "768"), (0.6, "1024")];
        assert_eq!(
            near_cells(&[row, row, row])[0],
            ["Tea", "12", "768", "1024"]
        );
        assert!(!is_grouped("1234", "567") && !is_grouped("x", "567") && !is_grouped("1", "56"));
    }

    #[test]
    fn a_line_whose_words_have_no_known_place_keeps_its_cells() {
        // A fraction was written out, with more words than were drawn
        let mut place = placed("a b   c", &[]).remove(0);
        place.words.pop();
        place.words.remove(0);
        let cells: Vec<String> = Row::new("a b   c", &place)
            .runs
            .iter()
            .map(|r| r.text.clone())
            .collect();
        assert_eq!(cells, ["a b", "c"]);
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
        let text = "[80]   Center for Education\n2022.   Scaling laws\n";
        assert!(tables_in(text).is_empty());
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
