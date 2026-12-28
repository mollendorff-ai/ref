//! URL extraction from markdown and text content

use regex::{Match, Regex};
use std::collections::HashSet;
use std::ops::Range;
use std::sync::LazyLock;

/// http(s) URLs in Markdown or plain text
static URL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"https?://[^\s\)>\]"'`]+"#).expect("constant regex"));

/// Money amounts, sign before or after the number (see [`extract_amounts`]).
///
/// After a sign and its number, a small letter is a unit only when it touches
/// the number (`£3m`, `$50k`); before a sign it can stand apart (`12 k€`).
static AMOUNT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x)
        (?P<pc>CA\$|US\$|C\$|A\$|[$€£]) \s? (?P<pv>\d(?:[\d,.]*\d)?)
            (?:(?:\s*(?P<pu>(?i:trillion|billion|million|thousand|tn|bn)|[TBMK])|(?P<pl>[bmk]))\b)?
        |
        \b(?P<sv>\d(?:[\d,.]*\d)?)
            (?:\s*(?P<su>(?i:trillion|billion|million|thousand|tn|bn)|[TBMKmk]))?
            \s? (?P<sc>CA\$|US\$|C\$|A\$|[$€£])
        ",
    )
    .expect("constant regex")
});

/// Percentages: a number, then `%`
static PERCENT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\d(?:[\d,.]*\d)?\s*%").expect("constant regex"));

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
/// (`4,5 M$`, `150 €`, common in French).
/// A number is needed on the sign's number side, so `M$. Les` gives nothing.
#[must_use]
pub fn extract_amounts(text: &str) -> Vec<AmountMatch> {
    AMOUNT_RE
        .captures_iter(text)
        .take(10)
        .map(|cap| {
            let group = |names: &[&str]| names.iter().find_map(|name| cap.name(name));
            let written = |m: Option<Match>| m.map(|m| m.as_str().to_string());
            let mut span = cap.get_match().range();
            let mut unit = group(&["pu", "pl", "su"]);
            if let Some(word) = unit.filter(|u| starts_a_word(text, *u)) {
                span.end = text[..word.start()].trim_end().len();
                unit = None;
            }
            AmountMatch {
                value: written(group(&["pv", "sv"])).unwrap_or_default(),
                unit: written(unit),
                currency: written(group(&["pc", "sc"])).unwrap_or_default(),
                context: context(text, &span),
                raw: text[span].to_string(),
            }
        })
        .collect()
}

/// Whether a letter taken for a unit begins a word of its own: the `T` of
/// `$5 T-shirts`. In `$5M-a-year` it touches the number, so it is the unit.
fn starts_a_word(text: &str, unit: Match<'_>) -> bool {
    let mut after = text[unit.end()..].chars();
    unit.len() == 1
        && text[..unit.start()].ends_with(char::is_whitespace)
        && after.next() == Some('-')
        && after.next().is_some_and(char::is_alphabetic)
}

/// Extract percentages from text.
///
/// A digit is needed, so a lone `.` or `,` before a `%` is not a percentage.
#[must_use]
pub fn extract_percentages(text: &str) -> Vec<PercentMatch> {
    PERCENT_RE
        .find_iter(text)
        .take(10)
        .map(|m| PercentMatch {
            raw: m.as_str().to_string(),
            context: context(text, &m.range()),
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
    pub value: String,
    pub unit: Option<String>,
    /// Currency sign as written: `$`, `€`, `£`, `CA$`, `US$`, `C$` or `A$`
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

    #[test]
    fn a_word_after_the_number_is_not_its_scale() {
        for text in ["$5 T-shirts", "$5 Tuesday", "$5 m of rope", "$5 thousands"] {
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
