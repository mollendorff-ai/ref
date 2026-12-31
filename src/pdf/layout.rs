//! Text and metadata from a PDF, keeping the column gaps tables need.

/// Extract a PDF's text, keeping wide gaps between text runs as runs of spaces.
///
/// pdf-extract's own plain text output writes one space for any gap, so table
/// cells drawn at separate positions on the page ("Region  Q3  Q4") come out as
/// "Region Q3 Q4" and no column can be found. [`LayoutText`] writes the same
/// text but pads a wide gap to the column where the next run starts.
///
/// Also returns the PDF's metadata, see [`PdfInfo`].
pub(super) fn extract_layout_text(bytes: &[u8]) -> Result<Layout, pdf_extract::OutputError> {
    let mut doc = pdf_extract::Document::load_mem(bytes)?;
    // lopdf opens a PDF locked with the empty password while loading it. One
    // that needs a real password stays locked; trying the empty password here
    // makes the error say so, instead of the text just coming out empty.
    if doc.is_encrypted() {
        doc.decrypt("")?;
    }
    let mut out = LayoutText::default();
    pdf_extract::output_doc(&doc, &mut out)?;
    let info = PdfInfo {
        title: info_string(&doc, b"Title").filter(|t| usable_title(t)),
        author: info_string(&doc, b"Author").filter(|a| usable_author(a)),
    };
    out.lower();
    out.indents.push(out.indent);
    out.sizes.push(out.line_size);
    let text = render_raised(&out.text);
    let heading = largest_lines(&text, &out.sizes[..=out.first_page]);
    Ok(Layout {
        heading,
        text,
        indents: out.indents,
        info,
    })
}

/// What a PDF holds
pub(super) struct Layout {
    pub(super) text: String,
    /// For each line of the text, the character column of the page where it
    /// starts: the text itself has no margin, so a table row whose first cell
    /// is empty looks like any other
    pub(super) indents: Vec<usize>,
    pub(super) info: PdfInfo,
    /// The largest text of the first page, see [`largest_lines`]
    pub(super) heading: Option<String>,
}

/// The largest text among the first lines, given the font size of each: the
/// title of a paper stands under the smaller print of its publisher. `None`
/// when no text stands out, or too much of it does to be a title.
fn largest_lines(text: &str, sizes: &[f64]) -> Option<String> {
    let lines: Vec<(&str, f64)> = text
        .lines()
        .zip(sizes.iter().copied())
        .filter(|(line, _)| line.chars().filter(|c| c.is_alphabetic()).count() > 3)
        .collect();
    let largest = lines.iter().map(|(_, size)| *size).fold(0.0, f64::max);
    if lines.iter().all(|(_, size)| *size > largest * 0.9) {
        return None;
    }
    let title: Vec<&str> = lines
        .iter()
        .skip_while(|(_, size)| *size < largest * 0.98)
        .take_while(|(_, size)| *size >= largest * 0.98)
        .flat_map(|(line, _)| line.split_whitespace())
        .collect();
    Some(title.join(" ")).filter(|title| title.chars().count() <= 200)
}

/// Title and author from the PDF's metadata (the Info dictionary), when usable
#[derive(Debug, Default)]
pub(super) struct PdfInfo {
    pub(super) title: Option<String>,
    pub(super) author: Option<String>,
}

/// A text entry of the PDF's Info dictionary, with whitespace collapsed
fn info_string(doc: &pdf_extract::Document, key: &[u8]) -> Option<String> {
    let raw = doc
        .trailer
        .get_deref(b"Info", doc)
        .and_then(pdf_extract::Object::as_dict)
        .and_then(|info| info.get_deref(key, doc))
        .and_then(pdf_extract::Object::as_str)
        .ok()?;
    let text = decode_pdf_string(raw);
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then_some(text)
}

/// Decode a PDF text string: UTF-16BE with a byte order mark, else
/// `PDFDocEncoding`, which is close to Latin-1 for the characters titles use
fn decode_pdf_string(raw: &[u8]) -> String {
    match raw {
        [0xFE, 0xFF, rest @ ..] => {
            let units: Vec<u16> = rest
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| u16::from_be_bytes(*p))
                .collect();
            String::from_utf16_lossy(&units)
        }
        _ => raw.iter().map(|&b| char::from(b)).collect(),
    }
}

/// A metadata author worth showing: not a placeholder some PDF writers put
/// there by default ("anonymous", "Administrator")
fn usable_author(author: &str) -> bool {
    let placeholders = [
        "anonymous",
        "unknown",
        "author",
        "user",
        "admin",
        "administrator",
        "owner",
    ];
    author.chars().count() > 1
        && author.chars().count() <= 200
        && !placeholders.contains(&author.to_lowercase().as_str())
}

/// A metadata title worth showing: not "Untitled", not a file name left
/// behind by the program that made the PDF (`report_v3.docx`)
fn usable_title(title: &str) -> bool {
    let lower = title.to_lowercase();
    let file_name = [
        ".pdf", ".doc", ".docx", ".tex", ".dvi", ".ppt", ".pptx", ".xls", ".xlsx", ".indd", ".odt",
        ".rtf", ".txt", ".html",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext));
    title.chars().count() > 3
        && title.chars().count() <= 200
        && !file_name
        && !lower.starts_with("untitled")
        && !lower.starts_with("microsoft word -")
}

/// A gap at least this wide (in font sizes) separates columns, not words.
/// Word spaces are about 0.25 em, and stay under 0.7 em even in justified text.
const COLUMN_GAP_EM: f64 = 1.0;

/// Estimated width of one character (in font sizes), to turn page positions
/// into character columns. Only alignment between rows matters, not accuracy.
const CHAR_WIDTH_EM: f64 = 0.5;

/// Plain text output that follows pdf-extract's `PlainTextOutput` (same line
/// breaks and word spaces) but keeps column gaps, see [`extract_layout_text`].
#[derive(Default)]
struct LayoutText {
    text: String,
    page_height: f64,
    /// x where the last character ended
    last_end: f64,
    last_y: f64,
    last_size: f64,
    /// true at the first character of a word, where spacing is decided
    first_char: bool,
    /// x where the current line's first character starts
    line_origin: Option<f64>,
    /// characters written on the current line
    line_chars: usize,
    /// Where the current line starts, see [`Layout::indents`]
    indent: usize,
    /// The same for the lines before it
    indents: Vec<usize>,
    /// The largest font size on the current line, 0 for turned text (the
    /// stamp arXiv prints up the margin)
    line_size: f64,
    /// The same for the lines before it
    sizes: Vec<f64>,
    /// The number of the last line of the first page, once it has ended
    first_page: usize,
    /// The last character at normal height: its y and its font size
    base: (f64, f64),
    /// true inside raised text
    raised: bool,
}

/// How much smaller than the text before it a raised character is, at most:
/// TeX sets a superscript at 70%, word processors at about 60%
const RAISED_SIZE: f64 = 0.85;

/// Around raised text while the page is read. Unicode keeps these two for a
/// program's own use, so no PDF text has them.
const RAISED: char = '\u{fdd0}';
const LOWERED: char = '\u{fdd1}';

/// Write raised text as a reader would: 10¹⁸, d^(-0.5), and as it is when it
/// holds no number ("1st", a footnote's †)
fn render_raised(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for piece in text.split(RAISED) {
        let Some((raised, after)) = piece.split_once(LOWERED) else {
            out.push_str(piece);
            continue;
        };
        let small: Option<String> = raised.chars().map(superscript).collect();
        match small {
            Some(small) => out.push_str(&small),
            None if raised.contains(|c: char| c.is_ascii_digit()) => {
                out.push_str("^(");
                out.push_str(raised);
                out.push(')');
            }
            None => out.push_str(raised),
        }
        out.push_str(after);
    }
    out
}

/// The superscript form of a digit or a sign; a comma and a space stand
/// between two of them ("Doe¹,²")
fn superscript(c: char) -> Option<char> {
    let small = match c {
        '0' => '⁰',
        '1' => '¹',
        '2' => '²',
        '3' => '³',
        '4' => '⁴',
        '5' => '⁵',
        '6' => '⁶',
        '7' => '⁷',
        '8' => '⁸',
        '9' => '⁹',
        '+' => '⁺',
        '-' | '−' => '⁻',
        ',' | ' ' => c,
        _ => return None,
    };
    Some(small)
}

/// A distance on the page in characters of this font size
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped just before
fn char_column(distance: f64, font_size: f64) -> usize {
    // (a float cast gives 0 for a missing number)
    let column = (distance / (font_size * CHAR_WIDTH_EM)).round();
    column.clamp(0.0, 10_000.0) as usize
}

impl LayoutText {
    /// End raised text, if the text is raised
    fn lower(&mut self) {
        if std::mem::take(&mut self.raised) {
            self.text.push(LOWERED);
        }
    }

    fn new_line(&mut self) {
        self.lower();
        self.text.push('\n');
        self.indents.push(std::mem::take(&mut self.indent));
        self.sizes.push(std::mem::take(&mut self.line_size));
        self.line_origin = None;
        self.line_chars = 0;
    }

    fn push(&mut self, s: &str) {
        self.text.push_str(s);
        self.line_chars += s.chars().count();
    }

    /// Whether a character is a superscript of the text before it: smaller, and
    /// raised by less than a line
    fn is_raised(&self, y: f64, size: f64) -> bool {
        let (base_y, base_size) = self.base;
        let up = base_y - y;
        self.line_origin.is_some()
            && size < base_size * RAISED_SIZE
            && up > base_size * 0.2
            && up < base_size * 0.8
    }

    /// Spaces to write for a gap that starts a new text run at `x`
    fn gap_spaces(&self, x: f64, font_size: f64) -> usize {
        let gap = x - self.last_end;
        match self.line_origin {
            Some(origin) if gap >= font_size * COLUMN_GAP_EM && font_size > 0.0 => {
                // Pad to the column of `x`, so cells in the same column line
                // up across rows; at least two spaces mark a column gap.
                char_column(x - origin, font_size)
                    .saturating_sub(self.line_chars)
                    .max(2)
            }
            _ => 1,
        }
    }
}

impl pdf_extract::OutputDev for LayoutText {
    fn begin_page(
        &mut self,
        _page_num: u32,
        media_box: &pdf_extract::MediaBox,
        _art_box: Option<(f64, f64, f64, f64)>,
    ) -> Result<(), pdf_extract::OutputError> {
        self.page_height = media_box.ury - media_box.lly;
        Ok(())
    }

    fn end_page(&mut self) -> Result<(), pdf_extract::OutputError> {
        if self.first_page == 0 {
            self.first_page = self.sizes.len();
        }
        Ok(())
    }

    fn output_character(
        &mut self,
        trm: &pdf_extract::Transform,
        width: f64,
        _spacing: f64,
        font_size: f64,
        char: &str,
    ) -> Result<(), pdf_extract::OutputError> {
        // Same geometry as PlainTextOutput: flip y so it grows down the page,
        // and the font size as transformed by the text matrix.
        let (x, y) = (trm.m31, self.page_height - trm.m32);
        let size_x = font_size * (trm.m11 + trm.m21);
        let size_y = font_size * (trm.m12 + trm.m22);
        let size = (size_x * size_y).abs().sqrt();

        // "10¹⁸" is not "1018"
        let raised = self.is_raised(y, size);
        if !raised {
            self.lower();
        }
        if self.first_char {
            let mut broke = false;
            if (y - self.last_y).abs() > size * 1.5 {
                self.new_line();
                broke = true;
            }
            // moved left and down: a new line. A superscript, and the text
            // after it, move less than half the size of the larger of the two
            let larger = size.max(self.last_size);
            if x < self.last_end && (y - self.last_y).abs() > larger * 0.5 {
                self.new_line();
                broke = true;
            }
            if !broke && x > self.last_end + size * 0.1 {
                let spaces = self.gap_spaces(x, size);
                self.push(&" ".repeat(spaces));
            }
        }
        if self.line_origin.is_none() {
            self.line_origin = Some(x);
            self.indent = char_column(x, size);
        }
        if raised && !self.raised {
            self.text.push(RAISED);
        }
        self.raised = raised;
        if !raised {
            self.base = (y, size);
        }
        self.push(char);
        if trm.m12.abs() < trm.m11.abs() * 0.1 {
            self.line_size = self.line_size.max(size);
        }
        self.first_char = false;
        self.last_y = y;
        self.last_size = size;
        self.last_end = x + width * size;
        Ok(())
    }

    fn begin_word(&mut self) -> Result<(), pdf_extract::OutputError> {
        self.first_char = true;
        Ok(())
    }

    fn end_word(&mut self) -> Result<(), pdf_extract::OutputError> {
        Ok(())
    }

    fn end_line(&mut self) -> Result<(), pdf_extract::OutputError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_server::{pdf_with_lines, pdf_with_sizes, pdf_with_text};

    #[test]
    fn text_left_of_where_the_line_began_is_placed_at_the_start() {
        // The second text is drawn left of the first: no negative column
        let bytes = pdf_with_text(&[(100.0, 700.0, "Right"), (20.0, 700.0, "Left")]);
        let text = extract_layout_text(&bytes).unwrap().text;
        assert!(text.contains("Right") && text.contains("Left"), "{text:?}");
    }

    #[test]
    fn raised_numbers_read_as_exponents() {
        let text = |items: &[(f32, f32, f32, &str)]| {
            extract_layout_text(&pdf_with_sizes(items)).unwrap().text
        };
        // As TeX draws "O(n²·d) 10⁻⁹ x^(2i/d) 1st end": the raised text
        // starts a little left of where the text before it ends
        let formula = text(&[
            (20.0, 700.0, 10.0, "O(n"),
            (37.0, 703.6, 7.0, "2"),
            (41.0, 700.0, 10.0, "d)"),
            (70.0, 700.0, 10.0, "10"),
            (81.9, 703.6, 7.0, "-9"),
            (110.0, 700.0, 10.0, "x"),
            (115.9, 703.6, 7.0, "2i/d"),
            (150.0, 700.0, 10.0, "1"),
            (155.9, 703.6, 7.0, "st"),
        ]);
        let words: Vec<&str> = formula.split_whitespace().collect();
        assert_eq!(words, ["O(n²d)", "10⁻⁹", "x^(2i/d)", "1st"], "{formula:?}");
        // Raised at the end of a line, and of the text
        let ends = text(&[
            (20.0, 700.0, 10.0, "Tea"),
            (38.0, 703.6, 7.0, "1"),
            (20.0, 670.0, 10.0, "Ten"),
            (38.0, 673.6, 7.0, "+2"),
        ]);
        let lines: Vec<&str> = ends.split_whitespace().collect();
        assert_eq!(lines, ["Tea¹", "Ten⁺²"], "{ends:?}");
        // Smaller text that is not raised, and a subscript, stay as they are
        let low = text(&[(20.0, 700.0, 10.0, "d"), (26.0, 698.5, 7.0, "2")]);
        assert_eq!(low.trim(), "d2");
        let digits: Option<String> = "0123456789+-−, ".chars().map(superscript).collect();
        assert_eq!(digits.as_deref(), Some("⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁻, "));
    }

    #[test]
    fn the_largest_text_of_the_first_page_is_its_heading() {
        let heading = |items: &[(f32, f32, f32, &str)]| {
            let layout = extract_layout_text(&pdf_with_sizes(items)).unwrap();
            assert_eq!(layout.text.lines().count(), layout.indents.len());
            layout.heading
        };
        let paper = [
            (20.0, 760.0, 10.0, "Printed with permission"),
            (90.0, 700.0, 17.0, "A Study of"),
            (90.0, 680.0, 17.0, "Harbours"),
            (20.0, 640.0, 30.0, "7"),
            (20.0, 600.0, 10.0, "The body of the paper."),
        ];
        // The large "7" has no words
        assert_eq!(heading(&paper).as_deref(), Some("A Study of Harbours"));
        // All of one size: nothing stands out
        assert_eq!(heading(&paper[4..]), None);
        // Too long for a title
        let long = "Large words. ".repeat(20);
        let poster = [(20.0, 700.0, 17.0, long.as_str()), paper[4]];
        assert_eq!(heading(&poster), None);
    }

    #[test]
    fn text_printed_up_the_margin_is_no_heading() {
        use pdf_extract::{OutputDev, Transform};
        let mut out = LayoutText::default();
        let turned = Transform::row_major(0.0, 1.0, -1.0, 0.0, 10.0, 200.0);
        out.output_character(&turned, 0.5, 0.0, 20.0, "a").unwrap();
        assert!(out.line_size < 1.0);
        let upright = Transform::row_major(1.0, 0.0, 0.0, 1.0, 10.0, 200.0);
        out.output_character(&upright, 0.5, 0.0, 20.0, "a").unwrap();
        assert!(out.line_size > 19.0);
    }

    #[test]
    fn only_the_first_page_can_have_the_heading() {
        use pdf_extract::OutputDev;
        let mut out = LayoutText::default();
        out.new_line();
        out.end_page().unwrap();
        out.new_line();
        out.end_page().unwrap();
        assert_eq!((out.first_page, out.sizes.len()), (1, 2));
    }

    #[test]
    fn a_line_says_where_it_starts_on_the_page() {
        let bytes = pdf_with_text(&[(20.0, 700.0, "Region"), (120.0, 650.0, "Q3")]);
        let layout = extract_layout_text(&bytes).unwrap();
        // At 5 points for each character
        let starts = layout.text.lines().zip(&layout.indents);
        let starts: Vec<_> = starts.filter(|(line, _)| !line.is_empty()).collect();
        assert_eq!(starts, [("Region", &4), ("Q3", &24)]);
    }

    /// A PDF with one line of text, locked with these passwords
    fn locked_pdf(user_password: &str) -> Vec<u8> {
        use pdf_extract::{Document, EncryptionState, EncryptionVersion, Permissions};
        let plain = pdf_with_lines(&["Confidential report text"]);
        let mut doc = Document::load_mem(&plain).unwrap();
        let version = EncryptionVersion::V1 {
            document: &doc,
            owner_password: "owner",
            user_password,
            permissions: Permissions::all(),
        };
        let state = EncryptionState::try_from(version).unwrap();
        doc.encrypt(&state).unwrap();
        let mut locked = Vec::new();
        doc.save_to(&mut locked).unwrap();
        locked
    }

    #[test]
    fn a_pdf_locked_with_an_empty_user_password_is_still_read() {
        let text = extract_layout_text(&locked_pdf("")).unwrap().text;
        assert!(text.contains("Confidential report text"), "{text:?}");
    }

    #[test]
    fn a_pdf_locked_with_a_user_password_is_an_error_naming_the_password() {
        let err = extract_layout_text(&locked_pdf("secret")).err().unwrap();
        assert!(err.to_string().to_lowercase().contains("password"), "{err}");
    }

    #[test]
    fn layout_gap_spaces_line_up_columns() {
        let mut out = LayoutText {
            line_origin: Some(72.0),
            line_chars: 6, // "Region"
            last_end: 110.0,
            ..LayoutText::default()
        };
        // Next run starts 150 pt right of the line start at font size 10:
        // column 30 at 5 pt per character
        assert_eq!(out.gap_spaces(222.0, 10.0), 24);
        // A normal word space stays one space
        assert_eq!(out.gap_spaces(113.0, 10.0), 1);
        // Text already past the column still gets a two-space column gap
        out.line_chars = 40;
        assert_eq!(out.gap_spaces(222.0, 10.0), 2);
        // No line start known (first run of a line): one space
        out.line_origin = None;
        assert_eq!(out.gap_spaces(222.0, 10.0), 1);
    }

    #[test]
    fn pdf_strings_and_metadata_filters() {
        assert_eq!(
            decode_pdf_string(&[0xFE, 0xFF, 0x00, 0x52, 0x00, 0xE9]),
            "Ré"
        );
        assert_eq!(decode_pdf_string(b"Caf\xe9"), "Café");
        assert!(usable_title("Annual Report 2026"));
        assert!(!usable_title("report_v3.docx"));
        assert!(!usable_title("Microsoft Word - plan"));
        assert!(!usable_title("Untitled document"));
        assert!(!usable_title("abc"));
        assert!(usable_author("Jane Doe"));
        assert!(!usable_author("anonymous"));
        assert!(!usable_author("Administrator"));
    }
}
