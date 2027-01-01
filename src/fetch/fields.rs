//! What a page says about itself, its links and its code, read from the HTML.

use super::{CodeBlock, Link};
use crate::text::{cut_at_word, truncate};
use scraper::{Html, Selector};
use std::collections::HashSet;
use url::Url;

/// Maximum links returned per page
pub(super) const MAX_LINKS: usize = 50;

/// Page title from `<title>`, `og:title` or the first `<h1>`
pub(crate) fn page_title(doc: &Html) -> Option<String> {
    extract_title(doc)
}

pub(super) fn extract_title(doc: &Html) -> Option<String> {
    select_text(doc, "title")
        .or_else(|| select_attr(doc, "meta[property='og:title']", "content"))
        .or_else(|| select_text(doc, "h1"))
}

pub(super) fn extract_meta(doc: &Html, name: &str) -> Option<String> {
    select_attr(doc, &format!("meta[property='{name}']"), "content")
        .or_else(|| select_attr(doc, &format!("meta[name='{name}']"), "content"))
}

pub(super) fn extract_doi(doc: &Html) -> Option<String> {
    // Check meta tags
    if let Some(doi) = select_attr(doc, "meta[name='citation_doi']", "content") {
        return Some(doi);
    }
    if let Some(doi) = select_attr(doc, "meta[name='DC.identifier']", "content") {
        if doi.contains("doi.org") || doi.starts_with("10.") {
            return Some(doi);
        }
    }
    // A link is the page's own DOI only when it names no other: a page with
    // several cites them
    let name = |link: &str| link.rsplit("doi.org/").next().map(str::to_lowercase);
    let links = selector("a[href*='doi.org/']");
    let mut links = doc.select(&links).filter_map(|a| a.attr("href"));
    let first = links.next()?;
    links
        .all(|link| name(link) == name(first))
        .then(|| first.to_string())
}

/// A selector written in this file, which always parses
fn selector(css: &str) -> Selector {
    Selector::parse(css).expect("constant selector")
}

/// Content links, deduplicated; the flag is true when more than [`MAX_LINKS`] were found
pub(super) fn extract_content_links(doc: &Html, base_url: &str) -> (Vec<Link>, bool) {
    let mut links = Vec::new();
    let mut seen = HashSet::new();
    let base = Url::parse(base_url).ok();

    for el in doc.select(&selector("a[href]")) {
        let text: String = el.text().collect::<String>().trim().to_string();
        let href = el.value().attr("href").unwrap_or("");

        // Skip empty, anchor-only, or javascript links
        if href.is_empty() || href.starts_with('#') || href.starts_with("javascript:") {
            continue;
        }

        // Skip short link text (likely nav)
        if text.len() < 3 {
            continue;
        }

        // Resolve relative URLs
        let full_url = if let Some(ref base) = base {
            base.join(href)
                .map_or_else(|_| href.to_string(), |u| u.to_string())
        } else {
            href.to_string()
        };

        // Dedupe
        if seen.contains(&full_url) {
            continue;
        }
        seen.insert(full_url.clone());

        if links.len() == MAX_LINKS {
            return (links, true);
        }
        links.push(Link {
            text: truncate(&text, 100),
            url: full_url,
        });
    }

    (links, false)
}

/// Maximum code blocks returned per page
pub(super) const MAX_CODE_BLOCKS: usize = 20;
/// Maximum characters per code block
pub(super) const MAX_CODE_CHARS: usize = 5000;

/// Bytes a code block needs to be worth listing on a page
const MIN_CODE_LEN: usize = 10;

/// The code blocks of a page, or of an element the caller asked for
/// (`selected`), where short ones count too
pub(super) fn extract_code_blocks(doc: &Html, selected: bool) -> (Vec<CodeBlock>, bool) {
    let least = if selected { 1 } else { MIN_CODE_LEN };
    let mut blocks = Vec::new();
    let mut truncated = false;
    let mut seen_sources = HashSet::new();

    // Look for <pre><code> blocks first (more specific), then <pre>
    for selector_str in ["pre code", "pre"] {
        for el in doc.select(&selector(selector_str)) {
            let source: String = el.text().collect::<String>().trim().to_string();
            if source.len() < least {
                continue;
            }

            // Skip if we've already seen this source (dedup nested pre/code)
            if seen_sources.contains(&source) {
                continue;
            }
            seen_sources.insert(source.clone());

            // Try to detect language from class
            let lang = el.value().attr("class").and_then(|c| {
                c.split_whitespace()
                    .find(|cls| cls.starts_with("language-") || cls.starts_with("lang-"))
                    .map(|cls| {
                        cls.trim_start_matches("language-")
                            .trim_start_matches("lang-")
                            .to_string()
                    })
            });

            truncated |= source.len() > MAX_CODE_CHARS;
            if blocks.len() == MAX_CODE_BLOCKS {
                truncated = true;
                break;
            }
            blocks.push(CodeBlock {
                lang,
                source: cut_at_word(&source, MAX_CODE_CHARS),
            });
        }
    }

    (blocks, truncated)
}

fn select_text(doc: &Html, sel: &str) -> Option<String> {
    let selector = Selector::parse(sel).ok()?;
    doc.select(&selector)
        .next()
        .map(|el| el.text().collect::<String>().trim().to_string())
        .filter(|s| !s.is_empty())
}

fn select_attr(doc: &Html, sel: &str, attr: &str) -> Option<String> {
    let selector = Selector::parse(sel).ok()?;
    doc.select(&selector)
        .next()
        .and_then(|el| el.value().attr(attr))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::super::{parse_page, FetchOptions, Page};
    use super::*;

    fn parsed(html: &str) -> Page {
        parse_page(
            html,
            "https://site.example/dir/page",
            &FetchOptions::default(),
        )
    }

    #[test]
    fn tiny_code_snippets_are_not_code_blocks() {
        let page = parsed(
            "<html><body><main><p>Text.</p><pre>x = 1</pre><pre>   </pre></main></body></html>",
        );
        assert!(page.code.is_empty(), "{:?}", page.code);
    }

    #[test]
    fn at_most_twenty_code_blocks_are_kept_and_the_page_says_so() {
        let mut blocks = String::new();
        for i in 0..25 {
            std::fmt::Write::write_fmt(
                &mut blocks,
                format_args!("<pre><code>let value_{i} = {i};</code></pre>"),
            )
            .unwrap();
        }
        let page = parsed(&format!(
            "<html><body><main><p>Text.</p>{blocks}</main></body></html>"
        ));
        assert_eq!(page.code.len(), MAX_CODE_BLOCKS);
        assert!(page.truncated);
    }

    #[test]
    fn links_are_resolved_deduplicated_and_the_noise_skipped() {
        let page = parsed(
            "<html><body><main><h1>T</h1><p>Text.</p>\
             <a href='/docs/a'>Docs page</a><a href='/docs/a'>Docs page again</a>\
             <a href='#top'>To the top</a><a href='javascript:x()'>Run script</a>\
             <a href=''>Nothing at all</a><a href='/b'>go</a>\
             <a href='http://[bad'>Broken address</a></main></body></html>",
        );
        let urls: Vec<_> = page.links.iter().map(|l| l.url.as_str()).collect();
        assert_eq!(urls, ["https://site.example/docs/a", "http://[bad"]);
    }

    #[test]
    fn links_without_a_usable_page_address_stay_as_written() {
        let page = parse_page(
            "<html><body><main><p>Text.</p><a href='/x'>Relative link</a></main></body></html>",
            "not an address",
            &FetchOptions::default(),
        );
        assert_eq!(page.links[0].url, "/x");
    }

    #[test]
    fn only_the_first_links_are_kept_and_the_page_says_so() {
        let mut many = String::new();
        for i in 0..60 {
            std::fmt::Write::write_fmt(
                &mut many,
                format_args!("<a href='/p{i}'>Page number {i}</a>"),
            )
            .unwrap();
        }
        let page = parsed(&format!(
            "<html><body><main><p>Text.</p>{many}</main></body></html>"
        ));
        assert_eq!(page.links.len(), MAX_LINKS);
        assert!(
            page.alerts.iter().any(|a| a.contains("Links limited")),
            "{:?}",
            page.alerts
        );
    }

    #[test]
    fn raw_keeps_the_links_of_the_whole_page() {
        let html = "<html><body><nav><a href='/menu'>Menu entry</a></nav><main><p>Text.</p></main></body></html>";
        let raw = FetchOptions {
            raw: true,
            ..FetchOptions::default()
        };
        let page = parse_page(html, "https://site.example/", &raw);
        assert!(page.links.iter().any(|l| l.url.ends_with("/menu")));
        assert!(parsed(html).links.is_empty());
    }

    #[test]
    fn the_doi_comes_from_the_best_place_it_is_given() {
        let doi = |head: &str, body: &str| {
            parsed(&format!(
                "<html><head>{head}</head><body>{body}</body></html>"
            ))
            .doi
        };
        assert_eq!(
            doi("<meta name='citation_doi' content='10.1/x'>", "").as_deref(),
            Some("10.1/x")
        );
        assert_eq!(
            doi("<meta name='DC.identifier' content='10.2/y'>", "").as_deref(),
            Some("10.2/y")
        );
        assert_eq!(
            doi(
                "<meta name='DC.identifier' content='https://doi.org/10.3/z'>",
                ""
            )
            .as_deref(),
            Some("https://doi.org/10.3/z")
        );
        // An identifier that is not a DOI is ignored
        assert_eq!(
            doi("<meta name='DC.identifier' content='isbn:123'>", ""),
            None
        );
        let link = doi("", "<a href='https://doi.org/10.4/w'>the paper</a>");
        assert_eq!(link.as_deref(), Some("https://doi.org/10.4/w"));
        assert_eq!(doi("", "<p>none</p>"), None);
        // Linked twice, it is still one DOI; a second one makes them citations
        let twice =
            "<a href='https://doi.org/10.4/w'>a</a><a href='http://dx.doi.org/10.4/W'>b</a>";
        assert_eq!(doi("", twice).as_deref(), Some("https://doi.org/10.4/w"));
        let cited = "<a href='https://doi.org/10.4/w'>a</a><a href='https://doi.org/10.5/v'>b</a>";
        assert_eq!(doi("", cited), None);
    }

    #[test]
    fn test_extract_code() {
        let html =
            r#"<pre><code class="language-rust">fn main() { println!("hello"); }</code></pre>"#;
        let doc = Html::parse_document(html);
        let (blocks, truncated) = extract_code_blocks(&doc, false);
        assert!(!truncated);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].lang, Some("rust".to_string()));
    }
}
