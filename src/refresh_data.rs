//! refresh-data command: pull amounts and percentages from live pages
//!
//! LLM-optimized output - JSON compact only.
//! Numbers are taken from the page's main content (the same content `fetch`
//! returns), so ads and navigation do not leak in.

use crate::access::{self, Access};
use crate::browser::{page_failure, BrowserPage, BrowserPool, PageResult};
use crate::content;
use crate::extract::{
    extract_amounts, extract_percentages, extract_urls, AmountMatch, PercentMatch,
};
use crate::text::truncate;
use anyhow::{Context, Result};
use clap::Args;
use scraper::Html;
use serde::Serialize;
use std::sync::Arc;
use tokio::fs;

#[derive(Args)]
pub struct RefreshDataArgs {
    /// Extract data from a single URL
    #[arg(long)]
    url: Option<String>,

    /// Markdown file to process (extract URLs and refresh data)
    #[arg(value_name = "FILE")]
    file: Option<String>,

    /// Timeout per URL in milliseconds
    #[arg(long, default_value = "20000")]
    timeout: u64,

    #[command(flatten)]
    profile: crate::profile::ProfileArgs,

    #[command(flatten)]
    proxy: crate::proxy::ProxyArgs,
}

/// Configuration for refresh-data
pub struct RefreshConfig {
    pub timeout_ms: u64,
    /// `--profile` value, or `None` for the default
    pub profile: Option<crate::profile::ProfileChoice>,
    /// `--proxy` value, or `None` for none
    pub proxy: Option<crate::proxy::Proxy>,
}

/// Extracted data from a URL (compact)
#[derive(Debug, Serialize)]
pub struct ExtractedData {
    pub url: String,
    pub success: bool,
    /// HTTP status of the page, when Chrome reported one
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub amounts: Option<Vec<AmountMatch>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub percentages: Option<Vec<PercentMatch>>,
    /// What a reader should know about a page that was read
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub alerts: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The alert on a page that was read and has no numbers ref looks for
const NOTHING_FOUND: &str = "No amounts or percentages found in the page's main content";

/// Most amounts, and most percentages, kept from one page
const MAX_VALUES: usize = 10;

/// Keep the first [`MAX_VALUES`], and say in `alerts` how many there were
fn keep_first<T>(values: &mut Vec<T>, what: &str, alerts: &mut Vec<String>) {
    let found = values.len();
    values.truncate(MAX_VALUES);
    if values.len() < found {
        alerts.push(format!(
            "Only the first {MAX_VALUES} of {found} {what} are given"
        ));
    }
}

/// Report containing all extractions (compact)
#[derive(Debug, Default, Serialize)]
pub struct RefreshReport {
    pub ok: usize,
    pub failed: usize,
    pub results: Vec<ExtractedData>,
}

/// Run the refresh-data command
///
/// Returns `Ok(false)` when any URL failed.
///
/// # Errors
/// Returns an error if URLs cannot be resolved, the browser fails to launch, or JSON serialization fails.
pub async fn run_refresh_data(args: RefreshDataArgs, out: &mut dyn std::io::Write) -> Result<bool> {
    let urls = get_urls(&args).await?;

    if urls.is_empty() {
        eprintln!("No URLs found.");
        return Ok(false);
    }

    eprintln!("Extracting data from {} URLs...", urls.len());

    let config = RefreshConfig {
        timeout_ms: args.timeout,
        profile: args.profile.choice()?,
        proxy: args.proxy.choice()?,
    };

    let report = refresh_data(&urls, &config).await?;

    // Output compact JSON to stdout
    writeln!(out, "{}", serde_json::to_string(&report)?)?;

    eprintln!("Done: {}/{} OK", report.ok, report.ok + report.failed);

    Ok(report.failed == 0)
}

/// Get URLs to extract from
async fn get_urls(args: &RefreshDataArgs) -> Result<Vec<String>> {
    if let Some(url) = &args.url {
        return Ok(vec![url.clone()]);
    }

    if let Some(file) = &args.file {
        let content = fs::read_to_string(file)
            .await
            .with_context(|| format!("Failed to read file: {file}"))?;
        return Ok(extract_urls(&content));
    }

    anyhow::bail!(
        "Usage:\n  ref refresh-data --url <URL>  Extract from single URL\n  \
         ref refresh-data <file.md>    Extract from all URLs in file"
    )
}

/// Extract data from multiple URLs in a browser of their own, one at a time
/// with a one-second pause
///
/// # Errors
/// Returns an error if the browser pool cannot be created, or
/// [`ChromeFailed`](crate::browser::ChromeFailed) when Chrome fails.
pub async fn refresh_data(urls: &[String], config: &RefreshConfig) -> Result<RefreshReport> {
    let pool = Arc::new(
        BrowserPool::new_with_proxy(1, config.profile.as_ref(), config.proxy.as_ref()).await?,
    );
    let report = refresh_data_with(&pool, urls, config.timeout_ms).await;
    pool.stop().await;
    report
}

/// Extract data from multiple URLs in a browser the caller already has, such
/// as the MCP server's shared one, one at a time with a one-second pause, each
/// on a task of its own so a panic on one URL becomes that URL's failure
///
/// # Errors
/// Returns [`ChromeFailed`](crate::browser::ChromeFailed) when Chrome fails,
/// and stops then.
pub async fn refresh_data_with(
    pool: &Arc<BrowserPool>,
    urls: &[String],
    timeout_ms: u64,
) -> Result<RefreshReport> {
    let mut results = Vec::with_capacity(urls.len());

    for (i, url) in urls.iter().enumerate() {
        eprintln!("  -> {}", truncate(url, 60));
        if i > 0 {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        let (pool, owned) = (Arc::clone(pool), url.clone());
        let result = crate::task::isolated(async move {
            match page_failure(pool.new_page().await)? {
                Ok(page) => extract_from_page(&page, &owned, timeout_ms).await,
                Err(e) => Ok(failure(&owned, None, format!("Browser error: {e}"))),
            }
        })
        .await;
        results.push(settled(result, url)?);
    }

    let ok = results.iter().filter(|r| r.success).count();
    Ok(RefreshReport {
        ok,
        failed: results.len() - ok,
        results,
    })
}

fn failure(url: &str, http: Option<u16>, error: String) -> ExtractedData {
    ExtractedData {
        url: url.to_string(),
        success: false,
        http,
        title: None,
        amounts: None,
        percentages: None,
        alerts: vec![],
        error: Some(error),
    }
}

/// Extract data from a single page; navigation errors and 4xx/5xx are
/// failures of the page, and `Err` is a Chrome failure
async fn extract_from_page(
    page: &BrowserPage,
    url: &str,
    timeout_ms: u64,
) -> Result<ExtractedData> {
    if let Err(e) = crate::guard::check_web_url(url) {
        return Ok(failure(url, None, e));
    }
    let nav = page_failure(page.goto(url, timeout_ms).await)?.unwrap_or_else(PageResult::failed);
    if let Some(error) = nav.error {
        return Ok(failure(url, nav.status, error));
    }
    if let Some(code) = nav.status.filter(|c| *c >= 400) {
        return Ok(failure(url, Some(code), format!("HTTP {code}")));
    }
    Ok(extracted(
        page_failure(page.content().await)?,
        url,
        nav.status,
    ))
}

/// The numbers of a page that was read, or that URL's failure when it could not be
fn extracted(
    content: std::result::Result<String, String>,
    url: &str,
    http: Option<u16>,
) -> ExtractedData {
    match content {
        // The numbers on a bot check are not the page's (ADR-010)
        Ok(html) if access::detect(&html) == Access::BotCheck => {
            failure(url, http, access::BOT_CHECK_ALERT.to_string())
        }
        Ok(html) => extract_numbers(url, http, &html),
        Err(e) => failure(url, http, e),
    }
}

/// The outcome of an extraction run on its own task; a panic in it is that
/// URL's failure and the run goes on
fn settled(
    result: std::result::Result<Result<ExtractedData>, String>,
    url: &str,
) -> Result<ExtractedData> {
    match result {
        Ok(outcome) => outcome,
        Err(panic) => Ok(failure(
            url,
            None,
            format!("Internal error in ref: {panic}"),
        )),
    }
}

/// Amounts and percentages from the main content of a rendered page
fn extract_numbers(url: &str, http: Option<u16>, html: &str) -> ExtractedData {
    let doc = Html::parse_document(html);
    let title = crate::fetch::page_title(&doc);
    let main = Html::parse_document(&content::main_content(&doc));
    let text = content::extract_sections(&main, 0, usize::MAX, false)
        .sections
        .iter()
        .map(|s| format!("{}\n{}", s.heading, s.content))
        .collect::<Vec<_>>()
        .join("\n");
    let mut amounts = extract_amounts(&text);
    let mut percentages = extract_percentages(&text);
    let mut alerts = Vec::new();
    keep_first(&mut amounts, "amounts", &mut alerts);
    keep_first(&mut percentages, "percentages", &mut alerts);
    if amounts.is_empty() && percentages.is_empty() {
        alerts.push(NOTHING_FOUND.to_string());
    }

    ExtractedData {
        url: url.to_string(),
        success: true,
        http,
        title,
        amounts: (!amounts.is_empty()).then_some(amounts),
        percentages: (!percentages.is_empty()).then_some(percentages),
        alerts,
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_server::{ref_cmd, serve};
    use std::process::ExitCode;

    #[test]
    fn values_past_the_limit_are_counted_in_an_alert() {
        let page = |prices: usize, shares: usize| {
            let text =
                "<p>It costs $5.</p>".repeat(prices) + &"<p>It is 5% of it.</p>".repeat(shares);
            extract_numbers(
                "https://site.example/",
                None,
                &format!("<main>{text}</main>"),
            )
        };
        let long = page(12, 11);
        assert_eq!(long.amounts.map(|a| a.len()), Some(10));
        assert_eq!(long.percentages.map(|p| p.len()), Some(10));
        assert_eq!(
            long.alerts,
            [
                "Only the first 10 of 12 amounts are given",
                "Only the first 10 of 11 percentages are given"
            ]
        );
        assert_eq!(page(10, 10).alerts, Vec::<String>::new());
    }

    #[tokio::test]
    async fn numbers_come_from_every_page_of_a_file_and_failures_stay_with_their_url() {
        // Needs Chrome (ADR-004)
        let base = serve();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("urls.md");
        std::fs::write(
            &file,
            format!("{base}/report\n{base}/missing\n{base}/late\n"),
        )
        .unwrap();
        let line = ["refresh-data", "--profile", "fresh", file.to_str().unwrap()];
        let (code, out, _) = ref_cmd(&line).await;
        assert_eq!(code, ExitCode::from(1), "{out}");
        let report: serde_json::Value = serde_json::from_str(&out).unwrap();
        let results = report["results"].as_array().unwrap();
        assert_eq!(results.len(), 3, "{out}");
        assert_eq!(results[0]["success"], true);
        assert!(
            results[0]["percentages"].to_string().contains("12%"),
            "{out}"
        );
        assert_eq!(results[1]["error"], "HTTP 404", "{out}");
        assert_eq!(results[2]["success"], true, "{out}");
        assert_eq!(report["ok"], 2);
        assert_eq!(report["failed"], 1);
    }

    #[tokio::test]
    async fn a_page_that_cannot_be_reached_is_that_urls_failure() {
        // Needs Chrome (ADR-004)
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let url = format!("http://127.0.0.1:{port}/");
        let line = ["refresh-data", "--profile", "fresh", "--url", &url];
        let (code, out, _) = ref_cmd(&line).await;
        assert_eq!(code, ExitCode::from(1));
        assert!(out.contains("CONNECTION_REFUSED"), "{out}");
    }

    #[tokio::test]
    async fn an_address_that_is_not_a_web_page_is_that_urls_failure() {
        let line = [
            "refresh-data",
            "--profile",
            "fresh",
            "--url",
            "file:///etc/hostname",
        ];
        let (code, out, _) = ref_cmd(&line).await;
        assert_eq!(code, ExitCode::from(1));
        assert!(out.contains("Only http and https"), "{out}");
    }

    #[tokio::test]
    async fn a_missing_file_is_an_error() {
        let (code, _, err) = ref_cmd(&["refresh-data", "/no/such/urls.md"]).await;
        assert_eq!(code, ExitCode::from(2));
        assert!(err.contains("Failed to read file"), "{err}");
    }

    #[test]
    fn a_page_that_could_not_be_read_and_a_panic_are_failures_of_their_url() {
        let read = extracted(Err("tab closed".into()), "https://a.example/", Some(200));
        assert_eq!((read.success, read.http), (false, Some(200)));
        assert_eq!(read.error.as_deref(), Some("tab closed"));
        let html = "<html><body><p>Revenue rose 12% to $5 million.</p></body></html>";
        assert!(extracted(Ok(html.into()), "https://a.example/", Some(200)).success);
        let check = "<html><body><p>Verify you are human. 100% free.</p></body></html>";
        let blocked = extracted(Ok(check.into()), "https://a.example/", Some(200));
        assert_eq!((blocked.success, blocked.http), (false, Some(200)));
        assert_eq!(blocked.error.as_deref(), Some(access::BOT_CHECK_ALERT));

        let ok = failure("https://b.example/", None, "x".into());
        assert_eq!(
            settled(Ok(Ok(ok)), "https://b.example/")
                .unwrap()
                .error
                .as_deref(),
            Some("x")
        );
        let panicked = settled(Err("boom".into()), "https://c.example/").unwrap();
        assert_eq!(
            panicked.error.as_deref(),
            Some("Internal error in ref: boom")
        );
        let chrome = anyhow::Error::new(crate::browser::ChromeFailed("gone".into()));
        assert!(settled(Ok(Err(chrome)), "https://d.example/").is_err());
    }

    #[tokio::test]
    async fn a_tab_chrome_refuses_is_that_urls_failure() {
        // Needs Chrome (ADR-004)
        let pool = crate::browser::tests::pool_that_cannot_set_up_tabs().await;
        let report = refresh_data_with(&pool, &["http://127.0.0.1:9/".to_string()], 5000).await;
        let error = report.unwrap().results[0].error.clone().unwrap_or_default();
        assert!(error.starts_with("Browser error"), "{error}");
        pool.stop().await;
    }

    #[tokio::test]
    async fn the_command_writes_its_report() {
        // Needs Chrome (ADR-004)
        let args = RefreshDataArgs {
            url: Some("http://127.0.0.1:9/".into()),
            file: None,
            timeout: 5000,
            profile: crate::profile::ProfileArgs {
                profile: Some(crate::profile::ProfileChoice::Fresh),
            },
            proxy: crate::proxy::ProxyArgs::default(),
        };
        let mut out = Vec::new();
        assert!(!run_refresh_data(args, &mut out).await.unwrap());
        let report: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(report["failed"], 1);
    }

    #[tokio::test]
    async fn a_chrome_failure_ends_the_run() {
        // Needs Chrome (ADR-004). Before, it was reported as that URL's failure.
        let pool = Arc::new(
            BrowserPool::new(1, Some(&crate::profile::ProfileChoice::Fresh))
                .await
                .unwrap(),
        );
        let trap = crate::browser::tests::serve_trap(&pool, "-KILL").await;
        let urls = [trap, "http://127.0.0.1:9/".to_string()];
        let err = refresh_data_with(&pool, &urls, 10_000).await.unwrap_err();
        assert!(err.is::<crate::browser::ChromeFailed>(), "{err:#}");
        pool.stop().await;
    }

    #[tokio::test]
    async fn refresh_starts_its_own_browser() {
        // Needs Chrome (ADR-004)
        let config = RefreshConfig {
            timeout_ms: 5000,
            profile: Some(crate::profile::ProfileChoice::Fresh),
            proxy: None,
        };
        let urls = ["http://127.0.0.1:9/".to_string()];
        let report = refresh_data(&urls, &config).await.unwrap();
        assert_eq!(report.failed, 1);
        assert!(!report.results[0].success);
    }

    #[test]
    fn test_numbers_come_from_main_content_only() {
        let html = "<html><head><title>Survey</title></head><body>\
                    <div class='ad'>BUY NOW 50% OFF</div>\
                    <article><h1>Survey</h1><p>About 41% use it at work; the Pro plan costs $12.</p></article>\
                    </body></html>";
        let data = extract_numbers("https://x.test", Some(200), html);
        assert!(data.success);
        assert_eq!(data.title.as_deref(), Some("Survey"));
        assert_eq!(data.alerts, Vec::<String>::new());
        let (percentages, amounts) = (data.percentages.unwrap(), data.amounts.unwrap());
        assert_eq!((percentages.len(), amounts.len()), (1, 1));
        assert_eq!(percentages[0].raw, "41%");
        assert!(percentages[0]
            .context
            .starts_with("About 41% use it at work"));
        assert_eq!(amounts[0].raw, "$12");
    }

    #[test]
    fn a_page_without_numbers_is_read_and_says_so() {
        let html = "<html><body><p>This domain is for use in examples.</p></body></html>";
        let data = extract_numbers("https://x.test", Some(200), html);
        assert!(data.success);
        assert_eq!(data.alerts, [NOTHING_FOUND]);
        assert!(data.amounts.is_none() && data.percentages.is_none());
    }

    #[test]
    fn test_failure_shape() {
        let f = failure("https://x.test", Some(404), "HTTP 404".into());
        assert!(!f.success);
        assert_eq!(f.http, Some(404));
        assert_eq!(f.error.as_deref(), Some("HTTP 404"));
    }
}
