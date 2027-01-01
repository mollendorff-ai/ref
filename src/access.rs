//! Paywall, login-wall and bot-check detection, shared by `fetch`,
//! `verify-refs` and (bot checks only) `refresh-data`.
//!
//! A page is only flagged when there is a real signal of a wall:
//! structured data that says the article is not free, an overlay element
//! that walls use, a challenge a bot-check service serves, a password form, or
//! wall wording on a page that has
//! little readable text left.
//! Words such as "paywall" inside a normal article do not count.

use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use std::sync::LazyLock;

/// Pages with less visible text than this are treated as "walled" when they
/// also carry wall wording or a password field.
const SHORT_PAGE_CHARS: usize = 1500;

/// What stands between the reader and the content
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Open,
    Paywall,
    Login,
    /// The site asks for proof that a person is there, or refuses automated
    /// browsers, in place of the page (ADR-010)
    BotCheck,
}

/// What ref says about a page that is a bot check
pub const BOT_CHECK_ALERT: &str = "Bot check: the site showed a test for humans, or a block on \
     automated browsers, in place of the page. ref does not solve these; if you pass the check \
     yourself in `ref login <url>`, the saved profile may carry it over";

/// Wording of the checks themselves, on a page with little else.
/// The first three and "blocked by network security" are Google's,
/// `DuckDuckGo`'s, Cloudflare's and Reddit's, as served on 2026-12-28;
/// `PerimeterX` says "confirm you are a human". The last three are Expedia's,
/// `ResearchGate`'s and `ScienceDirect`'s (which has Cloudflare's refusal
/// behind it, in a hidden box), as served on 2027-01-01.
const BOT_CHECK_PHRASES: [&str; 12] = [
    "unusual traffic from your computer network",
    "confirm this search was made by a human",
    "verifies you are not a bot",
    "been blocked by network security",
    "confirm you are a human",
    "confirm you are human",
    "verify you are a human",
    "verify you are human",
    "verify you are not a bot",
    "can't tell if you're a human or a bot",
    "detected unusual activity from your network",
    "there was a problem providing the content you requested",
];

/// Akamai's refusal, in lower case: what it says, then its reference number,
/// which holds the time. Apache's "You don't have permission to access" has no
/// such number, and Akamai's other errors do not say it.
static AKAMAI_REFUSAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"you don't have permission to access .{0,500}reference #?[0-9a-f]+\.[0-9a-f]+\.\d{10}\.[0-9a-f]+",
    )
    .expect("constant regex")
});

/// Class or id names of the challenges `PerimeterX` and `DuckDuckGo` put in the
/// page (matched as whole name parts). They count on a page with little else:
/// Seeking Alpha puts one in a box over a page that is all there.
const BOT_CHECK_MARKERS: [&str; 2] = ["px-captcha", "anomaly-modal"];

/// Challenges known by the address they load from, Cloudflare's interstitial
/// and `DataDome`'s, and the form of Google's, the same in every language.
///
/// Cloudflare adds `/challenge-platform/scripts/` to ordinary pages, and only
/// its interstitial loads `/orchestrate/`; `DataDome`'s script on ordinary pages
/// comes from another host, `js.datadome.co`. A reCAPTCHA, hCaptcha or Turnstile
/// box is no sign: ordinary forms have them.
static CHALLENGE: LazyLock<Selector> = LazyLock::new(|| {
    Selector::parse(
        "script[src*='/cdn-cgi/challenge-platform/'][src*='/orchestrate/'], \
         script[src*='captcha-delivery.com/'], iframe[src*='captcha-delivery.com/'], \
         form#captcha-form[action='index']",
    )
    .expect("constant selector")
});

const PAYWALL_PHRASES: [&str; 9] = [
    "subscribe to continue",
    "subscription required",
    "subscribe to read",
    "unlock this article",
    "purchase to read",
    "buy now to read",
    "for paid subscribers",
    "this content is for members only",
    "become a member to read",
];

const LOGIN_PHRASES: [&str; 8] = [
    "sign in to continue",
    "log in to continue",
    "login to continue",
    "please sign in",
    "please log in",
    "sign up to view",
    "register to view",
    "authentication required",
];

/// Class or id names used by paywall overlays (matched as whole name parts)
const PAYWALL_MARKERS: [&str; 6] = [
    "paywall",
    "subscription-wall",
    "piano-offer",
    "premium-wall",
    "tp-modal",
    "regwall",
];

/// Class or id names used by login walls (matched as whole name parts)
const LOGIN_MARKERS: [&str; 5] = [
    "login-wall",
    "auth-wall",
    "signup-wall",
    "login-modal",
    "gate-content",
];

/// Name parts that turn a marker into its opposite (`no-paywall`, `paywall-free`)
const NEGATIONS: [&str; 8] = [
    "no", "not", "non", "free", "without", "hidden", "disabled", "off",
];

/// Decide whether a rendered page is open, paywalled, behind a login or a bot check.
#[must_use]
pub fn detect(html: &str) -> Access {
    let doc = Html::parse_document(html);
    // Text that waits behind a tab counts for the length of a page, but only
    // wording that is shown can be a wall
    let short = page_text(&doc, has_no_display).chars().count() < SHORT_PAGE_CHARS;
    let text = page_text(&doc, |el| has_no_display(el) || is_invisible(el)).to_lowercase();

    // First: a check stands in front of whatever else the page has
    let little_shown = text.chars().count() < SHORT_PAGE_CHARS;
    if doc.select(&CHALLENGE).next().is_some()
        || (little_shown && has_marker(&doc, &BOT_CHECK_MARKERS))
        || (short && (contains_any(&text, &BOT_CHECK_PHRASES) || AKAMAI_REFUSAL.is_match(&text)))
    {
        return Access::BotCheck;
    }
    if not_free_structured_data(&doc) || has_marker(&doc, &PAYWALL_MARKERS) {
        return Access::Paywall;
    }
    if short && contains_any(&text, &PAYWALL_PHRASES) {
        return Access::Paywall;
    }
    if has_marker(&doc, &LOGIN_MARKERS) {
        return Access::Login;
    }
    if short
        && (contains_any(&text, &LOGIN_PHRASES) || any_element(&doc, &["input[type='password']"]))
    {
        return Access::Login;
    }
    Access::Open
}

/// Schema.org `isAccessibleForFree: false`, the signal publishers give search engines.
///
/// It counts only where publishers put it: in a JSON-LD block or on a
/// microdata property. A page that only mentions it, in its text or in other
/// scripts (schema.org documentation, ref's own README on GitHub), is not walled.
fn not_free_structured_data(doc: &Html) -> bool {
    doc.select(&SCRIPTS).any(json_ld_says_not_free) || doc.select(&FREE_PROPERTY).any(says_false)
}

static SCRIPTS: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("script[type]").expect("constant selector"));

static FREE_PROPERTY: LazyLock<Selector> = LazyLock::new(|| {
    Selector::parse("[itemprop~='isAccessibleForFree']").expect("constant selector")
});

static NOT_FREE_JSON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)"isAccessibleForFree"\s*:\s*"?false"#).expect("constant regex")
});

/// A `<script type="application/ld+json">` whose data says the page is not free
fn json_ld_says_not_free(script: ElementRef<'_>) -> bool {
    let json_ld = script
        .attr("type")
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/ld+json"));
    json_ld && NOT_FREE_JSON.is_match(&script.text().collect::<String>())
}

/// A microdata property whose value (its `content`, else its text) is `false`
fn says_false(property: ElementRef<'_>) -> bool {
    let text: String = property.text().collect();
    let value = property.attr("content").unwrap_or(&text);
    value.trim().eq_ignore_ascii_case("false")
}

fn any_element(doc: &Html, selectors: &[&str]) -> bool {
    selectors
        .iter()
        .filter_map(|s| Selector::parse(s).ok())
        .any(|sel| doc.select(&sel).next().is_some())
}

/// True when an element's class or id carries a marker as a whole part of a name.
///
/// `paywall`, `paywall-overlay` and `article-paywall` match; `no-paywall`,
/// `paywall-free` and `paywalled-content-helper` do not.
fn has_marker(doc: &Html, markers: &[&str]) -> bool {
    doc.tree.nodes().any(|node| {
        let marked = node.value().as_element().is_some_and(|el| {
            el.classes()
                .chain(el.id())
                .any(|name| name_has_marker(&name.to_ascii_lowercase(), markers))
        });
        // A wall that is in the page but hidden (not shown to readers) does not count
        marked
            && !std::iter::once(node).chain(node.ancestors()).any(|n| {
                n.value()
                    .as_element()
                    .is_some_and(|el| is_hidden(el) || has_no_display(el))
            })
    })
}

/// Hidden from the eye ([`is_invisible`]) or from screen readers
fn is_hidden(el: &scraper::node::Element) -> bool {
    is_invisible(el) || el.attr("aria-hidden") == Some("true")
}

/// Elements whose content a browser never shows
fn has_no_display(el: &scraper::node::Element) -> bool {
    matches!(
        el.name(),
        "head" | "script" | "style" | "noscript" | "template"
    )
}

/// Hidden through the `hidden` attribute or an inline `display: none` /
/// `visibility: hidden` style
fn is_invisible(el: &scraper::node::Element) -> bool {
    let style: String = el
        .attr("style")
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    el.attr("hidden").is_some()
        || style.contains("display:none")
        || style.contains("visibility:hidden")
}

fn name_has_marker(name: &str, markers: &[&str]) -> bool {
    let parts: Vec<&str> = name.split(['-', '_']).collect();
    if parts.iter().any(|p| NEGATIONS.contains(p)) {
        return false;
    }
    markers.iter().any(|marker| {
        let wanted: Vec<&str> = marker.split('-').collect();
        parts.windows(wanted.len()).any(|w| w == wanted.as_slice())
    })
}

fn contains_any(text: &str, phrases: &[&str]) -> bool {
    phrases.iter().any(|p| text.contains(p))
}

/// The text of a page outside the elements that `skip` names, with whitespace
/// collapsed.
fn page_text(doc: &Html, skip: fn(&scraper::node::Element) -> bool) -> String {
    let mut words: Vec<&str> = Vec::new();
    for node in doc.tree.nodes() {
        let Node::Text(text) = node.value() else {
            continue;
        };
        let skipped = node
            .ancestors()
            .any(|a| a.value().as_element().is_some_and(skip));
        if !skipped {
            words.extend(text.split_whitespace());
        }
    }
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn long_article(extra: &str) -> String {
        let body = "Readable article text that goes on for a while. ".repeat(60);
        format!("<html><body><article><h1>Title</h1><p>{body}</p>{extra}</article></body></html>")
    }

    #[test]
    fn plain_page_is_open() {
        assert_eq!(detect("<div>Normal content here</div>"), Access::Open);
    }

    #[test]
    fn article_about_paywalls_is_open() {
        let html = "<html><head><title>Why news sites love the paywall</title></head><body>\
                    <article><h1>The paywall economy</h1><p>Publishers rely on a paywall.</p></article>\
                    </body></html>";
        assert_eq!(detect(html), Access::Open);
    }

    #[test]
    fn short_page_with_wall_wording_is_paywall() {
        assert_eq!(
            detect("<div>Subscribe to continue reading</div>"),
            Access::Paywall
        );
    }

    #[test]
    fn long_article_with_footer_wording_is_open() {
        let html = long_article("<footer>Subscribe to continue reading our newsletter</footer>");
        assert_eq!(detect(&html), Access::Open);
        let html = long_article("<p>Please sign in to continue commenting.</p>");
        assert_eq!(detect(&html), Access::Open);
    }

    #[test]
    fn overlay_element_is_paywall_even_on_long_pages() {
        let html = long_article("<div class='paywall-overlay'>Subscribe</div>");
        assert_eq!(detect(&html), Access::Paywall);
    }

    #[test]
    fn marker_names_match_whole_parts_only() {
        let open = long_article("");
        for class in [
            "no-paywall",
            "paywall-free",
            "paywalled-helper",
            "has_no_paywall",
        ] {
            let html = open.replace("<article>", &format!("<article class='{class}'>"));
            assert_eq!(detect(&html), Access::Open, "{class}");
        }
        for class in ["paywall", "article-paywall", "PAYWALL_overlay", "tp-modal"] {
            let html = open.replace("<article>", &format!("<article class='{class}'>"));
            assert_eq!(detect(&html), Access::Paywall, "{class}");
        }
        let html = open.replace("<article>", "<article id='login-modal'>");
        assert_eq!(detect(&html), Access::Login);
    }

    #[test]
    fn hidden_wall_elements_do_not_count() {
        for wrapper in [
            "<div class='tp-modal' style='display: none'>Subscribe</div>",
            "<div class='paywall' hidden>Subscribe</div>",
            "<div aria-hidden='true'><div class='paywall'>Subscribe</div></div>",
            "<section style='VISIBILITY:hidden'><div class='login-wall'>Sign in</div></section>",
        ] {
            assert_eq!(detect(&long_article(wrapper)), Access::Open, "{wrapper}");
        }
        let shown = long_article("<div class='tp-modal' style='display:block'>Subscribe</div>");
        assert_eq!(detect(&shown), Access::Paywall);
    }

    #[test]
    fn structured_data_marks_paywall() {
        let json_ld = r#"<html><head><script type="application/ld+json">
            {"@type":"NewsArticle","isAccessibleForFree": false}</script></head>
            <body><p>Teaser</p></body></html>"#;
        assert_eq!(detect(json_ld), Access::Paywall);

        let quoted =
            r#"<script type="application/ld+json">{"isAccessibleForFree":"False"}</script>"#;
        assert_eq!(detect(quoted), Access::Paywall);

        let meta = r#"<meta itemprop="isAccessibleForFree" content="false">"#;
        assert_eq!(detect(meta), Access::Paywall);

        let span = r#"<span itemprop="isAccessibleForFree"> False </span>"#;
        assert_eq!(detect(span), Access::Paywall);

        let free = r#"<script type="application/ld+json">{"isAccessibleForFree": true}</script>"#;
        assert_eq!(detect(free), Access::Open);
        let free = r#"<meta itemprop="isAccessibleForFree" content="true">"#;
        assert_eq!(detect(free), Access::Open);
    }

    #[test]
    fn a_page_that_only_mentions_the_property_is_open() {
        // Its text quotes the property, as ref's own README does
        let prose = long_article(
            "<p>A page is a paywall with <code>isAccessibleForFree: false</code> data.</p>",
        );
        assert_eq!(detect(&prose), Access::Open);
        // So does a script that is not JSON-LD (GitHub embeds the README in one)
        let data = long_article(
            r#"<script type="application/json">{"md":"\"isAccessibleForFree\": false"}</script>"#,
        );
        assert_eq!(detect(&data), Access::Open);
        // And an attribute that is not microdata
        let attr = long_article(r#"<p data-x="isAccessibleForFree" content="false">x</p>"#);
        assert_eq!(detect(&attr), Access::Open);
    }

    #[test]
    fn login_wording_on_short_page_is_login() {
        assert_eq!(
            detect("<div>Please sign in to continue</div>"),
            Access::Login
        );
    }

    #[test]
    fn password_form_on_short_page_is_login() {
        let html = "<html><body><h1>Welcome</h1><form><input type='password'></form></body></html>";
        assert_eq!(detect(html), Access::Login);
    }

    #[test]
    fn password_form_on_long_page_is_open() {
        let html = long_article("<form><input type='password'></form>");
        assert_eq!(detect(&html), Access::Open);
    }

    #[test]
    fn login_wall_element_is_login() {
        let html = long_article("<div class='login-wall'>Members area</div>");
        assert_eq!(detect(&html), Access::Login);
    }

    #[test]
    fn the_wording_of_a_check_on_a_short_page_is_a_bot_check() {
        // As Google, DuckDuckGo, Zillow, Cloudflare and Reddit served it on 2026-12-28
        for wording in [
            "Our systems have detected unusual traffic from your computer network.",
            "Please complete the following challenge to confirm this search was made by a human.",
            "Press &amp; Hold to confirm you are a human (and not a bot).",
            "This page is displayed while the website verifies you are not a bot.",
            "You've been blocked by network security.",
        ] {
            let html = format!("<html><body><p>{wording}</p></body></html>");
            assert_eq!(detect(&html), Access::BotCheck, "{wording}");
            let quoted = long_article(&format!("<blockquote>{wording}</blockquote>"));
            assert_eq!(detect(&quoted), Access::Open, "{wording}");
        }
    }

    #[test]
    fn a_refusal_is_a_bot_check() {
        // As served on 2027-01-01 by Lowe's (with HTTP 200) and Delta (both
        // Akamai), Expedia, ResearchGate and ScienceDirect
        for refusal in [
            "<h1>Access Denied</h1>You don't have permission to access \"http://www.lowes.com/\" on \
             this server.<p>Reference #18.4ba4c017.1798804706.24d963ac</p>\
             <p>https://errors.edgesuite.net/18.4ba4c017.1798804706.24d963ac</p>",
            "<h1>Access Denied</h1>You don't have permission to access this server.\
             <p>Reference 0.d172117.1798804708.6df21dcc</p>",
            "<h2>Show us your human side...</h2><p>We can't tell if you're a human or a bot.</p>",
            "<p>We've detected unusual activity from your network.</p><p>Access to this page is \
             temporarily restricted.</p>",
            "<h1>There was a problem providing the content you requested</h1>\
             <div style='display:none'>::CLOUDFLARE_ERROR_1000S_BOX::</div>",
        ] {
            let html = format!("<html><body>{refusal}</body></html>");
            assert_eq!(detect(&html), Access::BotCheck, "{refusal}");
            assert_eq!(detect(&long_article(refusal)), Access::Open, "{refusal}");
        }
        for other in [
            // Apache's refusal of a private folder is not about robots
            "<h1>Forbidden</h1><p>You don't have permission to access this resource.</p>",
            // Akamai's page when the site behind it fails
            "<p>An error occurred while processing your request.</p>\
             <p>Reference #97.4ba4c017.1798804706.24d963ac</p>",
        ] {
            assert_eq!(detect(other), Access::Open, "{other}");
        }
    }

    #[test]
    fn a_challenge_over_a_page_that_is_there_does_not_hide_it() {
        // Seeking Alpha on 2027-01-01: its whole front page, and a box on top
        for challenge in [
            "<div id='px-captcha' style='display: block'></div>",
            "<div class='anomaly-modal__title'>Bots use DuckDuckGo too</div>",
        ] {
            let bare = format!("<html><body>{challenge}</body></html>");
            assert_eq!(detect(&bare), Access::BotCheck, "{challenge}");
            assert_eq!(
                detect(&long_article(challenge)),
                Access::Open,
                "{challenge}"
            );
            // Text that the page hides is not there
            let text = "Text behind the check. ".repeat(100);
            let hidden = format!("{challenge}<div style='display:none'>{text}</div>");
            assert_eq!(detect(&hidden), Access::BotCheck, "{challenge}");
        }
    }

    #[test]
    fn a_challenge_is_a_bot_check_whatever_the_text() {
        for challenge in [
            "<script src='/cdn-cgi/challenge-platform/h/g/orchestrate/chl_page/v1?ray=a7'></script>",
            // DataDome's page before and after its script adds the frame
            "<script src='https://ct.captcha-delivery.com/c.js'></script>",
            "<iframe src='https://geo.captcha-delivery.com/captcha/?initialCid=AH'></iframe>",
            // Google's, in every language
            "<form id='captcha-form' action='index' method='post'></form>",
        ] {
            let bare = format!("<html><body>{challenge}</body></html>");
            assert_eq!(detect(&bare), Access::BotCheck, "{challenge}");
            assert_eq!(detect(&long_article(challenge)), Access::BotCheck, "{challenge}");
        }
    }

    #[test]
    fn bot_protection_on_an_ordinary_page_is_not_a_bot_check() {
        for ordinary in [
            // Cloudflare's background script, on many ordinary pages
            "<script src='/cdn-cgi/challenge-platform/scripts/jsd/main.js'></script>",
            "<script src='https://js.datadome.co/tags.js'></script>",
            // A form with a captcha box
            "<form><textarea></textarea><div class='g-recaptcha'></div></form>",
            "<form><div class='h-captcha'></div><div class='cf-turnstile'></div></form>",
            "<div class='anomaly-modal' style='display:none'></div>",
        ] {
            let html = format!("<html><body><h1>Contact</h1>{ordinary}</body></html>");
            assert_eq!(detect(&html), Access::Open, "{ordinary}");
        }
    }

    #[test]
    fn a_check_that_is_not_shown_is_not_a_bot_check() {
        for unseen in [
            "<div style='display:none'><p>Please verify you are human.</p></div>",
            "<p hidden>Please verify you are human.</p>",
            "<style id='px-captcha'>p{}</style>",
            "<script id='px-captcha'>var x;</script>",
            "<template><div id='px-captcha'></div></template>",
        ] {
            let html = format!("<html><body><h1>Contact</h1>{unseen}</body></html>");
            assert_eq!(detect(&html), Access::Open, "{unseen}");
        }
        // Hidden from screen readers only, the wording is still on the screen
        let shown = "<p aria-hidden='true'>Please verify you are human.</p>";
        assert_eq!(detect(shown), Access::BotCheck);
    }

    #[test]
    fn hidden_wording_is_not_a_wall() {
        for unseen in ["Subscribe to continue", "Please sign in"] {
            let html = format!("<p>Our hours</p><p style='display:none'>{unseen}</p>");
            assert_eq!(detect(&html), Access::Open, "{unseen}");
        }
        // Hidden text still tells a long page from a short one
        let text = "Text behind a tab. ".repeat(100);
        let tabs = format!("<p>Please sign in to comment</p><div hidden>{text}</div>");
        assert_eq!(detect(&tabs), Access::Open);
    }

    #[test]
    fn scripts_and_styles_do_not_count_as_text() {
        let script = "var x = 1; ".repeat(500);
        let html = format!(
            "<html><head><style>body{{}}</style></head><body><script>{script}</script>\
             <p>Please log in</p></body></html>"
        );
        assert_eq!(detect(&html), Access::Login);
    }
}
