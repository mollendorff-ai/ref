//! URL extraction from markdown and text content

use regex::{Captures, Match, Regex};
use std::collections::HashSet;
use std::ops::Range;
use std::sync::LazyLock;

/// http(s) URLs in Markdown or plain text
static URL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"https?://[^\s\)>\]"'`]+"#).expect("constant regex"));

/// A space on the same line: a number and what follows it on the next line, or
/// in the next paragraph, are two things
const SPACE: &str = r"[\s&&[^\n\r]]";

/// A number as written: `1234`, `1,234.5`, `1.234,5`
const NUMBER: &str = r"\d(?:[\d,.]*\d)?";

/// A number before its sign, whose thousands can be set apart by any space
/// (`12 500 $`)
static SPACED: LazyLock<String> = LazyLock::new(|| {
    format!(r"(?:\b\d{{1,3}}(?:[\x20\u00a0\u2009\u202f'’]\d{{3}})+(?:[.,]\d+)?|{NUMBER})")
});

/// Money amounts, sign before or after the number (see [`extract_amounts`]).
///
/// After a sign and its number, a small letter is a unit only when it touches
/// the number (`£3m`, `$50k`); before a sign it can stand apart (`12 k€`).
///
/// After a sign, one plain space can part two numbers (`Butter $5 454 g`), so
/// it makes thousands only when there are two or more groups of them. A scale
/// that a sentence wrapped onto the next line (`$8.9`, then `billion`) is small
/// letters right at its start; `Billion Dollar Club` there is a title.
static AMOUNT_RE: LazyLock<Regex> = LazyLock::new(|| {
    let words = "(?i:trillion|billion|millions?|milliards?|thousand|tn|bn)|Mds?";
    let sign = r"CA\$|US\$|C\$|A\$|[$€£]";
    let after = format!(
        r"(?:\d{{1,3}}(?:(?:[\u00a0\u2009\u202f'’]\d{{3}})+|(?:\x20\d{{3}}){{2,}})(?:[.,]\d+)?\b|{NUMBER})"
    );
    let (wrap, wrapped) = (
        format!(r"{SPACE}*\r?\n{SPACE}*"),
        "trillion|billion|millions?|milliards?|thousand",
    );
    let spaced = &*SPACED;
    Regex::new(&format!(
        r"(?x)
        (?P<pc>{sign}) {SPACE}? (?P<pv>{after}) (?:[-–] (?:{sign})? (?P<pw>{after}))?
            (?:(?:{SPACE}*(?P<pu>{words}|[TBMK])|(?P<pl>[bmk])|{wrap}(?P<pn>{wrapped}))\b)?
        |
        \b(?P<sv>{spaced}) (?:[-–](?P<sw>{spaced}))?
            (?:{SPACE}*(?P<su>{words}|[TBMKmk]))?
            (?:
                {SPACE}? (?P<sc>{sign})
                |
                {SPACE}+ (?:de{SPACE}+|d['’])? (?i:(?P<dollars>dollars)|(?P<euros>euros))\b
            )
        "
    ))
    .expect("constant regex")
});

/// Percentages: a number, or a range of them, then `%`
static PERCENT_RE: LazyLock<Regex> = LazyLock::new(|| {
    let spaced = &*SPACED;
    Regex::new(&format!(r"{spaced}(?:[-–]{spaced})?{SPACE}*%")).expect("constant regex")
});

/// Extract unique URLs from text content.
#[must_use]
pub fn extract_urls(content: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut urls = Vec::new();

    for mat in URL_RE.find_iter(content) {
        let url = mat.as_str();
        // Clean trailing punctuation
        let url = url.trim_end_matches([',', '.', ')', ']', ';', ':']);

        if !seen.contains(url) {
            seen.insert(url.to_string());
            urls.push(url.to_string());
        }
    }

    urls
}

/// Extract money amounts from text.
///
/// Two spellings are recognised, with `$`, `€`, `£`, `CA$`, `US$`, `C$` or `A$`:
/// the sign before the number (`$33 billion`, `€1.2M`) and the sign after it
/// (`4,5 M$`, `12 500 €`, common in French); the words `dollars` and `euros`
/// after it count as `$` and `€`.
/// A number is needed on the sign's number side, so `M$. Les` gives nothing.
/// A range (`$5-10 million`) is one amount, and a minus stays with its number.
#[must_use]
pub fn extract_amounts(text: &str) -> Vec<AmountMatch> {
    let mut amounts = Vec::new();
    let mut from = 0;
    while let Some(cap) = AMOUNT_RE.captures_at(text, from) {
        let whole = cap.get_match();
        let touches_a_number = text[whole.end()..].starts_with(|c: char| c.is_ascii_digit());
        // In `2025 $3 million` the sign is that of the next number
        if let Some(sign) = cap.name("sc").filter(|_| touches_a_number) {
            from = sign.start();
            continue;
        }
        from = whole.end();
        amounts.extend(amount(text, &cap));
    }
    amounts
}

/// The amount that [`AMOUNT_RE`] found, unless it is the dollars of a year
/// (`in constant 2012 dollars`)
fn amount(text: &str, cap: &Captures<'_>) -> Option<AmountMatch> {
    let group = |names: &[&str]| names.iter().find_map(|name| cap.name(name));
    let written = |m: Match<'_>| m.as_str().to_string();
    let mut span = cap.get_match().range();
    let mut unit = group(&["pu", "pl", "pn", "su"]);
    if let Some(word) = unit.filter(|u| starts_a_word(text, *u)) {
        span.end = text[..word.start()].trim_end().len();
        unit = None;
    }
    let mut value = written(group(&["pv", "sv"])?);
    let sign = group(&["pc", "sc"]);
    if sign.is_none() && unit.is_none() && is_year(&value) {
        return None;
    }
    if let Some(last) = group(&["pw", "sw"]) {
        value = format!("{value}-{}", last.as_str());
    }
    if let Some(start) = minus_before(text, span.start) {
        span.start = start;
        value.insert(0, '-');
    }
    let word = if cap.name("euros").is_some() {
        "€"
    } else {
        "$"
    };
    Some(AmountMatch {
        value,
        unit: unit.map(written),
        currency: sign.map_or_else(|| word.to_string(), written),
        context: context(text, &span),
        raw: text[span].to_string(),
    })
}

fn is_year(value: &str) -> bool {
    value.len() == 4 && (value.starts_with("19") || value.starts_with("20"))
}

/// Where the minus sign of the number at `start` stands, if it has one: a dash
/// that touches it and nothing else, so neither `top-5%` nor `$10-$20`
fn minus_before(text: &str, start: usize) -> Option<usize> {
    let before = text[..start].strip_suffix(['-', '−', '–'])?;
    let apart = |c: char| c.is_whitespace() || "(|[".contains(c);
    (before.is_empty() || before.ends_with(apart)).then_some(before.len())
}

/// Whether a letter taken for a unit begins a word of its own: the `T` of
/// `$5 T-shirts`, the `M` of `$2 M&Ms`. In `$5M-a-year` it touches the number,
/// so it is the unit.
fn starts_a_word(text: &str, unit: Match<'_>) -> bool {
    let mut after = text[unit.end()..].chars();
    unit.len() == 1
        && text[..unit.start()].ends_with(char::is_whitespace)
        && matches!(after.next(), Some('-' | '&'))
        && after.next().is_some_and(char::is_alphabetic)
}

/// Extract percentages from text.
///
/// A digit is needed, so a lone `.` or `,` before a `%` is not a percentage.
#[must_use]
pub fn extract_percentages(text: &str) -> Vec<PercentMatch> {
    PERCENT_RE
        .find_iter(text)
        .map(|m| {
            let start = minus_before(text, m.start()).unwrap_or(m.start());
            let span = start..m.end();
            PercentMatch {
                context: context(text, &span),
                raw: text[span].to_string(),
            }
        })
        .collect()
}

/// Most characters of context kept on each side of a value
const CONTEXT_CHARS: usize = 60;

/// The words around a value, to say what it measures: its own line, or, when
/// that line has no words (a big number above its label), the lines next to it
/// that are not blank as well. Only whole words are kept.
fn context(text: &str, value: &Range<usize>) -> String {
    let (before, after) = (&text[..value.start], &text[value.end..]);
    let own_before = before.rsplit('\n').next().unwrap_or_default();
    let own_after = after.split('\n').next().unwrap_or_default();
    let (left, right) = if [own_before, own_after]
        .iter()
        .any(|side| side.contains(char::is_alphabetic))
    {
        (own_before.to_string(), own_after.to_string())
    } else {
        let is_text = |line: &&str| !line.trim().is_empty();
        let above = before.lines().rev().skip(1).find(is_text);
        let below = after.lines().skip(1).find(is_text);
        (
            format!("{} {own_before}", above.unwrap_or_default()),
            format!("{own_after} {}", below.unwrap_or_default()),
        )
    };
    let mut kept = last_words(&left).to_string();
    kept.push_str(&text[value.clone()]);
    kept.push_str(first_words(&right));
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The end of `side`, at most [`CONTEXT_CHARS`] long, from the start of a word
fn last_words(side: &str) -> &str {
    let Some((cut, _)) = side.char_indices().rev().nth(CONTEXT_CHARS) else {
        return side;
    };
    let tail = &side[cut..];
    tail.find(char::is_whitespace).map_or("", |i| &tail[i..])
}

/// The start of `side`, at most [`CONTEXT_CHARS`] long, to the end of a word
fn first_words(side: &str) -> &str {
    let Some((cut, last)) = side.char_indices().nth(CONTEXT_CHARS) else {
        return side;
    };
    let head = &side[..cut + last.len_utf8()];
    head.rfind(char::is_whitespace).map_or("", |i| &head[..i])
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct AmountMatch {
    /// The number as written, `-` first when it is below zero; `5-10` for a range
    pub value: String,
    pub unit: Option<String>,
    /// Currency sign as written: `$`, `€`, `£`, `CA$`, `US$`, `C$` or `A$`;
    /// `$` or `€` for the words `dollars` and `euros`
    pub currency: String,
    pub raw: String,
    /// The words around it on the page
    pub context: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PercentMatch {
    pub raw: String,
    /// The words around it on the page
    pub context: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_urls() {
        let content = r"
            Check out https://example.com and
            [link](https://foo.bar/path?q=1) for more.
            Also http://old.site.org.
        ";

        let urls = extract_urls(content);
        assert_eq!(urls.len(), 3);
        assert!(urls.contains(&"https://example.com".to_string()));
        assert!(urls.contains(&"https://foo.bar/path?q=1".to_string()));
        assert!(urls.contains(&"http://old.site.org".to_string()));
    }

    #[test]
    fn test_extract_urls_dedup() {
        let content = "https://dup.com https://dup.com https://dup.com";
        let urls = extract_urls(content);
        assert_eq!(urls.len(), 1);
    }

    #[test]
    fn test_extract_amounts() {
        let text = "The market is worth $33 billion and growing to $48.2M";
        let amounts = extract_amounts(text);
        assert_eq!(amounts.len(), 2);
        assert_eq!(amounts[0].value, "33");
        assert_eq!(amounts[0].unit, Some("billion".to_string()));
        assert_eq!(amounts[1].value, "48.2");
        assert_eq!(amounts[1].unit, Some("M".to_string()));
        assert_eq!(amounts[0].currency, "$");
        assert_eq!(amounts[0].raw, "$33 billion");
    }

    #[test]
    fn test_extract_amounts_sign_after_the_number() {
        let amounts = extract_amounts("revenus de 4,5 M$ et des frais de 150 € ou 12\u{a0}K$.");
        assert_eq!(amounts.len(), 3);
        assert_eq!(amounts[0].value, "4,5");
        assert_eq!(amounts[0].unit, Some("M".to_string()));
        assert_eq!(amounts[0].currency, "$");
        assert_eq!(amounts[0].raw, "4,5 M$");
        assert_eq!(amounts[1].value, "150");
        assert_eq!(amounts[1].unit, None);
        assert_eq!(amounts[1].currency, "€");
        assert_eq!(amounts[2].value, "12");
        assert_eq!(amounts[2].unit, Some("K".to_string()));
    }

    #[test]
    fn test_extract_amounts_other_currencies() {
        let amounts = extract_amounts("€1.2M, £300, CA$50 and US$7 billion");
        let got: Vec<_> = amounts
            .iter()
            .map(|a| (a.currency.as_str(), a.value.as_str(), a.unit.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("€", "1.2", Some("M")),
                ("£", "300", None),
                ("CA$", "50", None),
                ("US$", "7", Some("billion")),
            ]
        );
    }

    #[test]
    fn test_extract_amounts_needs_a_digit() {
        // A sign with no number beside it is not an amount (it used to give ".")
        assert!(extract_amounts("coûts en M$. Les revenus").is_empty());
        assert!(extract_amounts("price: $ or $. and $,").is_empty());
        // Trailing punctuation is not part of the number, and no stray space in `raw`
        let amounts = extract_amounts("It costs $5. Then $6, then $7 Mondays.");
        let raw: Vec<_> = amounts.iter().map(|a| a.raw.as_str()).collect();
        assert_eq!(raw, ["$5", "$6", "$7"]);
        assert!(amounts.iter().all(|a| a.unit.is_none()));
    }

    #[test]
    fn the_scale_is_kept_however_it_is_written() {
        for (text, raw, unit) in [
            (
                "GDP of $2.916 trillion (2026)",
                "$2.916 trillion",
                "trillion",
            ),
            ("worth $2.9T now", "$2.9T", "T"),
            ("US$1.4 Trillion", "US$1.4 Trillion", "Trillion"),
            ("a £3bn plan", "£3bn", "bn"),
            ("a £1.2tn debt", "£1.2tn", "tn"),
            ("$40 thousand a year", "$40 thousand", "thousand"),
            ("£3m and more", "£3m", "m"),
            ("$50k", "$50k", "k"),
            ("un salaire de 12 k€", "12 k€", "k"),
            ("3 trillion $", "3 trillion $", "trillion"),
            ("a $5M-a-year deal", "$5M", "M"),
        ] {
            let amounts = extract_amounts(text);
            assert_eq!(amounts.len(), 1, "{text}");
            assert_eq!(amounts[0].raw, raw);
            assert_eq!(amounts[0].unit.as_deref(), Some(unit), "{text}");
        }
    }

    /// The value, unit and currency of each amount, and it as written
    fn read(text: &str) -> Vec<(String, Option<String>, String, String)> {
        extract_amounts(text)
            .into_iter()
            .map(|a| (a.value, a.unit, a.currency, a.raw))
            .collect()
    }

    fn one(
        value: &str,
        unit: &str,
        currency: &str,
        raw: &str,
    ) -> Vec<(String, Option<String>, String, String)> {
        let unit = (!unit.is_empty()).then(|| unit.to_string());
        vec![(value.into(), unit, currency.into(), raw.into())]
    }

    #[test]
    fn thousands_set_apart_by_spaces_are_one_number() {
        for (text, value, raw) in [
            ("soit 1 234 567 €", "1 234 567", "1 234 567 €"),
            ("12 500 $ par an", "12 500", "12 500 $"),
            (
                "12\u{202f}500\u{a0}$ par an",
                "12\u{202f}500",
                "12\u{202f}500\u{a0}$",
            ),
            ("1 234,50 €", "1 234,50", "1 234,50 €"),
            ("En 2025, 12 500 $", "12 500", "12 500 $"),
            // A year is no group of three
            ("En 2025 500 $", "500", "500 $"),
            ("Q4 12 500 $", "12 500", "12 500 $"),
            // With the sign first, one plain space may part two numbers
            ("$12\u{a0}500 a year", "12\u{a0}500", "$12\u{a0}500"),
            ("$1 234 567 in all", "1 234 567", "$1 234 567"),
            ("Butter $5 454 g", "5", "$5"),
        ] {
            let currency = if raw.contains('€') { "€" } else { "$" };
            assert_eq!(read(text), one(value, "", currency, raw), "{text}");
        }
        let found = extract_percentages("une hausse de 1 200 %, ou 12\u{a0}500 %");
        let raw: Vec<_> = found.iter().map(|p| p.raw.as_str()).collect();
        assert_eq!(raw, ["1 200 %", "12\u{a0}500 %"]);
    }

    #[test]
    fn a_sign_belongs_to_the_number_it_touches() {
        assert_eq!(
            read("In 2025 $3 million was raised"),
            one("3", "million", "$", "$3 million")
        );
        assert_eq!(read("Q4 2025 $12.5M"), one("12.5", "M", "$", "$12.5M"));
        assert_eq!(read("In 2024-25 CA$3 was"), one("3", "", "CA$", "CA$3"));
        let two: Vec<_> = read("150 € 200 €").into_iter().map(|a| a.3).collect();
        assert_eq!(two, ["150 €", "200 €"]);
    }

    #[test]
    fn an_amount_ends_with_its_line() {
        assert_eq!(
            read("Plan: $5\n\nBillion Dollar Club"),
            one("5", "", "$", "$5")
        );
        assert_eq!(read("$5\nMillion"), one("5", "", "$", "$5"));
        assert_eq!(read("5\n$ and $\n5"), vec![]);
        // Unless its sentence goes on there
        let wrapped = "$8.9\n  billion";
        assert_eq!(read(wrapped), one("8.9", "billion", "$", wrapped));
        assert!(extract_percentages("5\n% of it").is_empty());
    }

    #[test]
    fn french_scales_and_currencies_in_words_are_read() {
        assert_eq!(
            read("2 milliards €"),
            one("2", "milliards", "€", "2 milliards €")
        );
        assert_eq!(read("2,5 Md€ de dette"), one("2,5", "Md", "€", "2,5 Md€"));
        for (text, value, unit, sign) in [
            ("3,5 millions de dollars", "3,5", "millions", "$"),
            ("1 milliard d'euros", "1", "milliard", "€"),
            ("2 milliards d\u{2019}euros", "2", "milliards", "€"),
            ("3.5 million dollars", "3.5", "million", "$"),
            ("12 500 euros", "12 500", "", "€"),
            ("50 Dollars", "50", "", "$"),
        ] {
            assert_eq!(read(text), one(value, unit, sign, text), "{text}");
        }
        // The dollars of a year, and a kind of shop
        for text in [
            "in constant 2012 dollars",
            "in 2012-2013 dollars",
            "the top 10 dollar stores",
        ] {
            assert_eq!(read(text), vec![], "{text}");
        }
    }

    #[test]
    fn a_range_is_one_amount_with_its_scale() {
        for (text, value, unit) in [
            ("$5-10 million", "5-10", "million"),
            ("$1.5-2 billion", "1.5-2", "billion"),
            ("$1.5\u{2013}$2 billion", "1.5-2", "billion"),
            ("3-5 M$", "3-5", "M"),
        ] {
            assert_eq!(read(text), one(value, unit, "$", text), "{text}");
        }
        assert_eq!(extract_percentages("5-10% of it")[0].raw, "5-10%");
    }

    #[test]
    fn a_minus_is_kept_and_a_hyphen_is_not_one() {
        assert_eq!(extract_percentages("fell -3.5%")[0].raw, "-3.5%");
        assert_eq!(extract_percentages("\u{2212}3.5%")[0].raw, "\u{2212}3.5%");
        assert_eq!(extract_percentages("top-5% of them")[0].raw, "5%");
        assert_eq!(
            read("a loss of -$5 million"),
            one("-5", "million", "$", "-$5 million")
        );
        assert_eq!(
            read("(\u{2212}1 234 €)"),
            one("-1 234", "", "€", "\u{2212}1 234 €")
        );
    }

    #[test]
    fn a_word_after_the_number_is_not_its_scale() {
        for text in [
            "$5 T-shirts",
            "$5 Tuesday",
            "$5 m of rope",
            "$5 thousands",
            "$5 M&Ms",
        ] {
            let amounts = extract_amounts(text);
            assert_eq!((amounts[0].raw.as_str(), &amounts[0].unit), ("$5", &None));
        }
    }

    #[test]
    fn the_context_is_the_values_own_line_cut_at_words() {
        let context = |text: &str| extract_percentages(text)[0].context.clone();
        // A table row and a list item, without their neighbours
        let table = "| Region | Share |\n| North | 12% |\n| South | 9% |";
        assert_eq!(context(table), "| North | 12% |");
        // A long line keeps the nearest whole words on each side
        let (left, right) = ("é word ".repeat(30), " après word".repeat(30));
        let long = context(&format!("{left}adoption 81.1%{right}"));
        assert!(long.contains("word adoption 81.1% après word"), "{long}");
        assert!(long.chars().count() <= 2 * CONTEXT_CHARS + 5, "{long}");
        assert!(long
            .split(' ')
            .all(|w| ["é", "word", "adoption", "81.1%", "après"].contains(&w)));
        // One endless word on each side is left out whole
        let glued = "x".repeat(80);
        assert_eq!(context(&format!("{glued}81.1%{glued}")), "81.1%");
    }

    #[test]
    fn a_number_alone_on_its_line_takes_the_lines_next_to_it() {
        let context = |text: &str| extract_percentages(text)[0].context.clone();
        assert_eq!(
            context("Survey\n\n81.1%\n\nof developers use Git\nMore"),
            "Survey 81.1% of developers use Git"
        );
        assert_eq!(context("81.1%"), "81.1%");
    }

    #[test]
    fn test_extract_percentages() {
        let text = "Growth of 71% with 53% adoption rate";
        let pcts = extract_percentages(text);
        assert_eq!(pcts.len(), 2);
        assert_eq!(pcts[0].raw, "71%");
        assert_eq!(pcts[1].raw, "53%");
        assert_eq!(pcts[1].context, text);
    }

    #[test]
    fn test_extract_percentages_needs_a_digit() {
        let found = extract_percentages("up 12 %, down 3,5% and 0.5%");
        let raw: Vec<_> = found.iter().map(|p| p.raw.as_str()).collect();
        assert_eq!(raw, ["12 %", "3,5%", "0.5%"]);
        assert!(extract_percentages("a . % or , % sign").is_empty());
    }
}
