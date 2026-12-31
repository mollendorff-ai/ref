//! Table detection in PDF text: columns from whitespace, header rows, Markdown.

use super::headings::{detect_heading, HeadingConfig};
use super::layout::Line;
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

/// A piece of a line between column gaps, and where it stands on the page
#[derive(Debug, Clone, PartialEq)]
struct Run {
    start: f64,
    end: f64,
    text: String,
}

impl Run {
    /// How far the run is from a column: columns line up on the left, on the
    /// right (numbers) or in the middle
    fn distance(&self, column: (f64, f64)) -> f64 {
        let (start, end) = column;
        (self.start - start)
            .abs()
            .min((self.end - end).abs())
            .min(self.off_middle(column))
    }

    /// How far the middle of the run is from the middle of a column
    fn off_middle(&self, (start, end): (f64, f64)) -> f64 {
        (self.start + self.end - start - end).abs() / 2.0
    }

    /// Whether the run stands above or below some of a column
    fn overlaps(&self, (start, end): (f64, f64)) -> bool {
        self.start < end && start < self.end
    }
}

/// A line that may be the row of a table: its height on the page, its font
/// size and its cells
#[derive(Debug, Clone)]
struct Row {
    y: f64,
    size: f64,
    runs: Vec<Run>,
    /// Whether it was put together from lines, see [`Row::take_stacked`]
    stacked: bool,
}

impl Row {
    fn new(line: &str, place: &Line) -> Self {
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
    fn below(&self, other: &Self) -> f64 {
        (self.y - other.y) / self.size
    }

    /// Whether this row's only cell goes on with a cell of the row right
    /// above, which is not the first ("Sequential" over "Operations"). A row
    /// of two cells may be a bullet and its text, so it says nothing.
    fn continues(&self, above: &Self, config: &TableConfig) -> bool {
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
    fn has_numbers(&self) -> bool {
        self.runs.iter().any(|run| has_numeric_value(&run.text))
    }

    /// Take in the next line of a row that is drawn cell by cell, each cell of
    /// two lines: the line starts with the rest of this row's last cell, and
    /// goes on with the next cell, back at the height of the first lines.
    /// Gives the line back when it is not one.
    fn take_stacked(&mut self, line: Self) -> Option<Self> {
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
    fn labels(&self, next: &Self, config: &TableConfig) -> bool {
        let [run] = &self.runs[..] else { return false };
        let right = next.runs.first().is_some_and(|cell| cell.start > run.end);
        right && (0.2..config.label_rise).contains(&self.below(next))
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

/// The lines that may be tables. A region is made of parts, where a blank line
/// stands between two rows with different numbers of cells.
fn regions(text: &str, places: &[Line], config: &TableConfig) -> Vec<Vec<Vec<Row>>> {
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
fn is_caption(line: &str) -> bool {
    let mut words = line.split_whitespace();
    let named = matches!(words.next(), Some("Table" | "Figure" | "Fig."));
    named && words.next().is_some_and(has_numeric_value)
}

/// Whether some row of a region has numbers
fn has_data(region: &[Vec<Row>]) -> bool {
    region.iter().flatten().any(Row::has_numbers)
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
        let alone = || parse_table_region(&rest[0], config).map(|table| (1, table));
        let found = joined.or_else(alone);
        rest = &rest[found.as_ref().map_or(1, |(parts, _)| *parts)..];
        tables.extend(found.map(|(_, (table, _))| table));
    }
    tables
}

/// The cells of a line: text runs separated by two or more spaces
fn cell_runs(line: &str) -> Vec<String> {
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

/// Parse the rows of a region into a table, and say whether all its cells
/// stand in the columns
fn parse_table_region(rows: &[Row], config: &TableConfig) -> Option<(Table, bool)> {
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

/// The header of a table whose first two rows are both headings: words over
/// words over numbers, and nothing in the second under the first column.
///
/// The second row goes on with the first ("Sequential" over "Operations") or
/// divides it ("BLEU" over "EN-DE" and "EN-FR"), so each of its cells is read
/// after the cell of the first row that it stands nearest to.
///
/// A row that only goes on stands nearer to the first than to the numbers:
/// one as far from both is a row of its own.
fn two_line_header(rows: &[Row], table: &Aligned) -> Option<Vec<String>> {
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

    /// Text as it would come from a page: 5 points for each character, 12 for
    /// each line, from these columns
    fn placed(text: &str, indents: &[usize]) -> Vec<Line> {
        let mut lines = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let indent = indents.get(i).copied().unwrap_or(0);
            let mut place = Line {
                y: f64::from(u32::try_from(i).unwrap()) * 12.0,
                size: 10.0,
                spans: Vec::new(),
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
                    place.spans.last_mut().unwrap().1 = points(at + 1);
                    spaces = 0;
                }
            }
            lines.push(place);
        }
        lines
    }

    fn tables_in(text: &str) -> Vec<Table> {
        detect_tables(text, &placed(text, &[]))
    }

    fn row(line: &str, indent: usize) -> Row {
        Row::new(line, &placed(line, &[indent])[0])
    }

    fn rows(text: &str) -> Vec<Vec<String>> {
        tables_in(text).into_iter().flat_map(|t| t.rows).collect()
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
        let tables = detect_tables(text, &placed(text, &[0, 9]));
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
