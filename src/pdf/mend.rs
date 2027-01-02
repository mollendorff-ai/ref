//! What a PDF needs before pdf-extract can read it: valid files it panics on.

use pdf_extract::{Dictionary, Document, Object};

/// Mend what makes pdf-extract give up on a valid PDF. Nothing of the text is lost.
///
/// - It runs every picture a page draws as if it were drawing instructions, so a
///   pixel can be an instruction without its numbers (arXiv 2010.11929 and
///   1905.11946), or even words. Ref has no use for pictures: they are emptied.
/// - It knows no width for a character of a Type 3 font (one whose letters are
///   drawings) that the font's list of widths leaves out (arXiv 2103.00020).
///   Such a character has no drawing either, so its width is 0.
/// - It drops the widths that a font gives for a range of characters, and takes
///   each of these to be as wide as it is high, so there was no gap between two
///   numbers of a table (the BEA's GDP release). Ref lists them one by one.
pub(super) fn mend(doc: &mut Document) {
    let fonts: Vec<_> = doc
        .objects
        .iter()
        .filter_map(|(id, object)| Some((*id, mended(doc, object.as_dict().ok()?)?)))
        .collect();
    for (id, font) in fonts {
        doc.set_object(id, font);
    }
    let streams = doc.objects.values_mut().map(Object::as_stream_mut);
    for picture in streams.flatten().filter(|s| is(&s.dict, b"Image")) {
        picture.dict = Dictionary::new();
        picture.set_content(Vec::new());
    }
}

/// The same font with the widths that pdf-extract needs, if it is one that
/// needs them
fn mended(doc: &Document, font: &Dictionary) -> Option<Dictionary> {
    with_all_widths(doc, font).or_else(|| without_ranges(doc, font))
}

/// The same composite font, whose `W` lists the width of each character. It
/// has two forms: `first [width width ...]` and `first last width`. The font
/// that holds it stands inside the other, or is an object of its own.
fn without_ranges(doc: &Document, font: &Dictionary) -> Option<Dictionary> {
    let inner = font.get_deref(b"DescendantFonts", doc).ok()?;
    let inner = doc.dereference(inner.as_array().ok()?.first()?).ok()?.1;
    let inner = inner.as_dict().ok()?;
    let mut rest = &inner.get_deref(b"W", doc).ok()?.as_array().ok()?[..];
    let mut widths: Vec<Object> = Vec::new();
    loop {
        rest = match rest {
            [first, Object::Integer(last), width, rest @ ..] => {
                let first = first.as_i64().ok()?;
                // (a code has two bytes)
                let count = usize::try_from(last - first + 1).ok()?.min(0x1_0000);
                widths.extend([first.into(), vec![width.clone(); count].into()]);
                rest
            }
            [first, listed, rest @ ..] => {
                widths.extend([first.clone(), listed.clone()]);
                rest
            }
            _ => break,
        };
    }
    let mut inner = inner.clone();
    inner.set("W", widths);
    let mut font = font.clone();
    font.set("DescendantFonts", vec![Object::from(inner)]);
    Some(font)
}

/// The same Type 3 font, listing the widths of all 256 characters
fn with_all_widths(doc: &Document, font: &Dictionary) -> Option<Dictionary> {
    if !is(font, b"Type3") {
        return None;
    }
    let first = font.get_deref(b"FirstChar", doc).ok()?.as_i64().ok()?;
    let listed = font.get_deref(b"Widths", doc).ok()?.as_array().ok()?;
    let width = |code: i64| {
        let at = usize::try_from(code - first).ok();
        let width = at.and_then(|at| listed.get(at));
        width.cloned().unwrap_or_else(|| 0.into())
    };
    let widths: Vec<Object> = (0..256).map(width).collect();
    let mut font = font.clone();
    font.set("FirstChar", 0);
    font.set("LastChar", 255);
    font.set("Widths", widths);
    Some(font)
}

fn is(dict: &Dictionary, subtype: &[u8]) -> bool {
    let name = dict.get(b"Subtype").and_then(Object::as_name);
    name.is_ok_and(|name| name == subtype)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::layout::extract_layout_text;
    use crate::test_server::pdf_with_content;
    use pdf_extract::{dictionary, Stream};

    /// Where [`text_with`] puts a map from character codes to the same Unicode
    const MAP: pdf_extract::ObjectId = (6, 0);

    /// The text of a page that draws `content`, where /X is `object`, as a
    /// font and as a picture
    fn text_with(content: &str, object: impl Into<Object>) -> String {
        let mut doc = Document::load_mem(&pdf_with_content(content)).unwrap();
        let map = "1 beginbfrange\n<0000> <00ff> <0000>\nendbfrange";
        let map = doc.add_object(Stream::new(Dictionary::new(), map.into()));
        assert_eq!(map, MAP);
        let id = doc.add_object(object);
        let page = doc.get_dictionary_mut((3, 0)).unwrap();
        page.set(
            "Resources",
            dictionary! {
                "Font" => dictionary! { "F1" => (5, 0), "X" => id },
                "XObject" => dictionary! { "X" => id },
            },
        );
        let mut pdf = Vec::new();
        doc.save_to(&mut pdf).unwrap();
        extract_layout_text(&pdf).unwrap().text
    }

    #[test]
    fn the_pixels_of_a_picture_are_not_drawing_instructions() {
        let content =
            "BT /F1 12 Tf 72 700 Td (Before) Tj ET /X Do BT /F1 12 Tf 72 600 Td (After) Tj ET";
        // Before, `m` without its numbers was a panic and the words were text
        for pixels in ["m ", "BT /F1 12 Tf 72 650 Td (Pixels) Tj ET"] {
            let dict = dictionary! { "Subtype" => "Image", "Width" => 2, "Height" => 1 };
            let text = text_with(content, Stream::new(dict, pixels.into()));
            let words: Vec<&str> = text.split_whitespace().collect();
            assert_eq!(words, ["Before", "After"], "{pixels}");
        }
    }

    /// A Type 3 font that lists the widths of `A` and `B`
    fn type3() -> Dictionary {
        dictionary! {
            "Type" => "Font",
            "Subtype" => "Type3",
            "FontMatrix" => vec![0.001.into(), 0.into(), 0.into(), 0.001.into(), 0.into(), 0.into()],
            "Encoding" => "WinAnsiEncoding",
            "FirstChar" => 65,
            "LastChar" => 66,
            "Widths" => vec![600.into(), 700.into()],
        }
    }

    #[test]
    fn a_character_without_a_width_does_not_stop_the_reading() {
        // Before, `C` (after the listed ones) and `!` (before them) were a panic
        let text = text_with("BT /X 12 Tf 72 700 Td (AB!C) Tj ET", type3());
        assert_eq!(text.trim(), "AB!C");
    }

    /// A composite font with these widths and two digits, its inner font inside
    fn composite(widths: Vec<Object>) -> Dictionary {
        let inner = dictionary! {
            "Type" => "Font",
            "Subtype" => "CIDFontType2",
            "FontDescriptor" => dictionary! { "Type" => "FontDescriptor" },
            "W" => widths,
        };
        dictionary! {
            "Type" => "Font",
            "Subtype" => "Type0",
            "BaseFont" => "Calibri",
            "Encoding" => "Identity-H",
            "ToUnicode" => MAP,
            "DescendantFonts" => vec![inner.into()],
        }
    }

    #[test]
    fn numbers_whose_font_gives_widths_for_ranges_keep_their_gap() {
        // Two cells of a table: "57" from 72 to 84, "7" from 90 on. Before,
        // each digit was as wide as the font is high, and they read 577.
        let content = "BT /X 12 Tf 72 700 Td <00350037> Tj 18 0 Td <0037> Tj ET";
        let font = composite(vec![0x30.into(), 0x39.into(), 500.into()]);
        assert_eq!(text_with(content, font).trim(), "57 7");
    }

    #[test]
    fn widths_for_ranges_are_listed_one_by_one() {
        let doc = Document::new();
        let listed: Object = vec![600.into()].into();
        let font = composite(vec![
            3.into(),
            listed.clone(),
            5.into(),
            7.into(),
            250.into(),
        ]);
        let mended = mended(&doc, &font).unwrap();
        let inner = mended.get(b"DescendantFonts").unwrap().as_array().unwrap()[0].clone();
        let three: Object = vec![Object::from(250); 3].into();
        let all: Object = vec![3.into(), listed, 5.into(), three].into();
        assert_eq!(inner.as_dict().unwrap().get(b"W").unwrap(), &all);
    }

    #[test]
    fn the_widths_a_font_lists_are_kept() {
        let doc = Document::new();
        let font = with_all_widths(&doc, &type3()).unwrap();
        let widths = font.get(b"Widths").and_then(Object::as_array).unwrap();
        assert_eq!(widths.len(), 256);
        let some: Vec<i64> = widths[64..68].iter().map(|w| w.as_i64().unwrap()).collect();
        assert_eq!(some, [0, 600, 700, 0]);
        let other = dictionary! { "Subtype" => "Type1", "FirstChar" => 65 };
        assert!(with_all_widths(&doc, &other).is_none());
    }
}
