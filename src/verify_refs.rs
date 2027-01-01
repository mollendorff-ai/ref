//! verify-refs command: Verify references.yaml entries
//!
//! Fetches each URL and updates status:
//! - ok: 200 response, content accessible
//! - dead: 404, 5xx, DNS failure, connection error
//! - redirect: ended up on different domain (link rot indicator)
//! - paywall: 200 but content blocked by paywall
//! - login: 200 but login required
//! - blocked: a bot check in place of the page
//! - timeout: no answer in time, twice (the page may be slow, or gone)
//!
//! When the proxy failed, the page was never asked: the entry stays as it was.

use crate::access::{self, Access};
use crate::browser::{page_failure, BrowserPool};
use crate::schema::{Reference, ReferencesFile, Status};
use crate::text::truncate;
use anyhow::{Context, Result};
use chrono::Utc;
use clap::Args;
use futures::{StreamExt, TryStreamExt};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Args)]
pub struct VerifyRefsArgs {
    /// Path to references.yaml file
    pub file: PathBuf,

    /// Number of parallel browser tabs (1-20)
    #[arg(long, short, default_value = "4", value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..=20))]
    pub parallel: usize,

    /// Filter by category (can be used multiple times)
    #[arg(long, short)]
    pub category: Option<Vec<String>>,

    /// Timeout per URL in milliseconds
    #[arg(long, default_value = "30000")]
    pub timeout: u64,

    /// Dry run - don't write changes back to file
    #[arg(long)]
    pub dry_run: bool,

    #[command(flatten)]
    pub profile: crate::profile::ProfileArgs,

    #[command(flatten)]
    pub proxy: crate::proxy::ProxyArgs,
}

/// Summary of verification results
#[derive(Debug, Serialize)]
pub struct VerifySummary {
    pub total: usize,
    pub verified: usize,
    pub ok: usize,
    pub dead: usize,
    pub redirect: usize,
    pub paywall: usize,
    pub login: usize,
    pub blocked: usize,
    pub timeout: usize,
    /// Those whose check could not be made because the proxy failed
    pub unchecked: usize,
    pub skipped: usize,
}

/// One reference that was checked
#[derive(Debug, Serialize)]
pub struct CheckedReference {
    pub url: String,
    pub status: Status,
    /// The status before this run, when it was another one
    #[serde(skip_serializing_if = "Option::is_none")]
    pub was: Option<Status>,
    /// The title the entry got, when it had only its URL
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_title: Option<String>,
    /// True when the check could not be made: the entry is as it was, and the
    /// notes here say why
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unchecked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

/// Output for JSON
#[derive(Debug, Serialize)]
pub struct VerifyOutput {
    pub summary: VerifySummary,
    /// The references checked, in the file's order
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<CheckedReference>,
    pub file: String,
    pub timestamp: String,
}

/// Run the verify-refs command.
///
/// # Errors
///
/// Returns error if the references file can't be read, parsed, or written
/// back, or Chrome fails (then the file is left as it was).
/// Returns `Ok(false)` when any reference is dead, or could not be checked.
pub async fn run_verify_refs(args: VerifyRefsArgs, out: &mut dyn std::io::Write) -> Result<bool> {
    let output = verify_refs_core(&args).await?;
    writeln!(out, "{}", serde_json::to_string(&output)?)?;
    Ok(output.summary.dead + output.summary.unchecked == 0)
}

/// Verify in a browser of its own, started only when there is something to verify.
///
/// # Errors
///
/// Returns error if the references file can't be read, parsed, or written
/// back, or Chrome fails (then the file is left as it was).
pub(crate) async fn verify_refs_core(args: &VerifyRefsArgs) -> Result<VerifyOutput> {
    let plan = Plan::load(&args.file, args.category.as_deref()).await?;
    if plan.is_empty() {
        return Ok(plan.nothing_to_verify());
    }
    let profile = args.profile.choice()?;
    let proxy = args.proxy.choice()?;
    let pool = Arc::new(
        BrowserPool::new_with_proxy(args.parallel, profile.as_ref(), proxy.as_ref()).await?,
    );
    let output = plan
        .run(&pool, args.parallel, args.timeout, args.dry_run)
        .await;
    // Stopping never fails, so the run's own error is the one reported
    pool.stop().await;
    output
}

/// The references file and the entries chosen to verify
pub(crate) struct Plan {
    file: PathBuf,
    refs: ReferencesFile,
    chosen: Vec<usize>,
}

impl Plan {
    /// Read and parse the file and choose the entries (all, or those in `categories`)
    ///
    /// # Errors
    /// Returns error if the file can't be read or parsed.
    pub(crate) async fn load(
        file: &std::path::Path,
        categories: Option<&[String]>,
    ) -> Result<Self> {
        let content = tokio::fs::read_to_string(file)
            .await
            .with_context(|| format!("Failed to read {}", file.display()))?;
        let refs: ReferencesFile =
            serde_saphyr::from_str(&content).context("Failed to parse references.yaml")?;
        eprintln!(
            "Loaded {} references from {}",
            refs.references.len(),
            file.display()
        );

        let chosen = refs
            .references
            .iter()
            .enumerate()
            // A stale entry is cited nowhere, so it is not checked
            .filter(|(_, r)| {
                r.status != Status::Stale
                    && categories.is_none_or(|cats| r.categories.iter().any(|c| cats.contains(c)))
            })
            .map(|(i, _)| i)
            .collect();
        Ok(Self {
            file: file.to_path_buf(),
            refs,
            chosen,
        })
    }

    /// True when no entry is chosen, so no browser is needed
    pub(crate) fn is_empty(&self) -> bool {
        self.chosen.is_empty()
    }

    fn output(&self, references: Vec<CheckedReference>) -> VerifyOutput {
        let total = self.refs.references.len();
        let checked = references.iter().filter(|r| !r.unchecked);
        let statuses: Vec<Status> = checked.map(|r| r.status).collect();
        let unchecked = references.len() - statuses.len();
        VerifyOutput {
            summary: VerifySummary {
                unchecked,
                ..compute_summary(total, total - self.chosen.len(), &statuses)
            },
            references,
            file: self.file.display().to_string(),
            timestamp: Utc::now().to_rfc3339(),
        }
    }

    /// The summary when nothing is chosen; the file is not touched
    pub(crate) fn nothing_to_verify(&self) -> VerifyOutput {
        eprintln!("No references to verify (all filtered out)");
        self.output(Vec::new())
    }

    /// Check one entry, on a task of its own so a panic is an error that ends the run
    async fn check(
        &self,
        pool: &Arc<BrowserPool>,
        idx: usize,
        timeout: u64,
    ) -> Result<VerifyResult> {
        let url = self.refs.references[idx].url.clone();
        eprintln!("  -> {}", truncate(&url, 60));
        let checked = crate::task::isolated({
            let (pool, url) = (Arc::clone(pool), url.clone());
            async move { verify_url(&pool, &url, timeout).await }
        })
        .await;
        // Context keeps a ChromeFailed recognisable to the caller
        settled(checked).with_context(|| format!("{url}: {} was not changed", self.file.display()))
    }

    /// Check again, one at a time, the entries that got no answer in time: the
    /// other tabs may have slowed them down. The second result is the one kept.
    async fn retry_slow(
        &self,
        pool: &Arc<BrowserPool>,
        checks: &mut [VerifyResult],
        timeout: u64,
    ) -> Result<()> {
        let slow = checks
            .iter()
            .filter(|c| c.status == Some(Status::Timeout))
            .count();
        if slow > 0 {
            eprintln!("Trying {slow} without an answer again, one at a time...");
        }
        for (result, &idx) in checks.iter_mut().zip(&self.chosen) {
            if result.status == Some(Status::Timeout) {
                *result = self.check(pool, idx, timeout).await?;
            }
        }
        Ok(())
    }

    /// Verify the chosen entries in `pool`, at most `parallel` at once, then
    /// those that got no answer in time once more, and write the file (unless
    /// `dry_run`).
    ///
    /// # Errors
    /// When Chrome fails or a check panics, returns the error with its URL and
    /// leaves the file as it was; also when the file can't be written.
    pub(crate) async fn run(
        mut self,
        pool: &Arc<BrowserPool>,
        parallel: usize,
        timeout: u64,
        dry_run: bool,
    ) -> Result<VerifyOutput> {
        eprintln!(
            "Verifying {} references ({parallel} parallel)...",
            self.chosen.len()
        );
        // Stops at the first failure: nothing will be written, so checking the
        // rest would only take time (up to the request timeout each on a hung Chrome)
        let mut checks: Vec<VerifyResult> = futures::stream::iter(self.chosen.clone())
            .map(|idx| self.check(pool, idx, timeout))
            .buffered(parallel.max(1))
            .try_collect()
            .await?;
        self.retry_slow(pool, &mut checks, timeout).await?;

        let mut checked = Vec::with_capacity(checks.len());
        for (result, &idx) in checks.into_iter().zip(&self.chosen) {
            checked.push(record(&mut self.refs.references[idx], result));
        }
        if checked.iter().any(|c| !c.unchecked) {
            self.refs.meta.last_verified = Some(Utc::now().to_rfc3339());
        }
        self.refs.meta.total_links = self.refs.references.len();

        if dry_run {
            eprintln!("Dry run - file not modified");
        } else {
            let yaml = serde_saphyr::to_string(&self.refs)?;
            crate::guard::write_atomic(&self.file, yaml.as_bytes())
                .with_context(|| format!("Failed to write {}", self.file.display()))?;
            eprintln!("Updated {}", self.file.display());
        }
        Ok(self.output(checked))
    }
}

/// Write a check's result into its entry, and say what it changed. A check that
/// could not be made changes nothing.
fn record(entry: &mut Reference, result: VerifyResult) -> CheckedReference {
    let Some(status) = result.status else {
        return CheckedReference {
            url: entry.url.clone(),
            status: entry.status,
            was: None,
            new_title: None,
            unchecked: true,
            notes: result.notes,
        };
    };
    let was = (entry.status != status).then_some(entry.status);
    // A title someone wrote is kept; only a bare URL gives way
    let new_title = result.title.filter(|_| entry.title == entry.url);
    if let Some(title) = &new_title {
        entry.title.clone_from(title);
    }
    entry.status = status;
    entry.verified = Some(Utc::now().to_rfc3339());
    entry.notes.clone_from(&result.notes);
    CheckedReference {
        url: entry.url.clone(),
        status,
        was,
        new_title,
        unchecked: false,
        notes: result.notes,
    }
}

/// Compute a summary from the list of verification statuses.
fn compute_summary(total: usize, skipped: usize, statuses: &[Status]) -> VerifySummary {
    let mut summary = VerifySummary {
        total,
        verified: statuses.len(),
        ok: 0,
        dead: 0,
        redirect: 0,
        paywall: 0,
        login: 0,
        blocked: 0,
        timeout: 0,
        unchecked: 0,
        skipped,
    };

    for status in statuses {
        match status {
            Status::Ok => summary.ok += 1,
            Status::Dead => summary.dead += 1,
            Status::Redirect => summary.redirect += 1,
            Status::Paywall => summary.paywall += 1,
            Status::Login => summary.login += 1,
            Status::Blocked => summary.blocked += 1,
            Status::Timeout => summary.timeout += 1,
            Status::Pending | Status::Stale => {}
        }
    }

    summary
}

/// Result of verifying a single URL
struct VerifyResult {
    /// `None` when the check could not be made, so nothing is known of the URL
    status: Option<Status>,
    notes: Option<String>,
    /// The page's own title, when the page itself was read
    title: Option<String>,
}

impl VerifyResult {
    fn new(status: Status, notes: Option<String>) -> Self {
        Self {
            status: Some(status),
            notes,
            title: None,
        }
    }
}

/// The outcome of a check run on its own task; a panic in it is an error that
/// ends the run (nothing may be recorded for that URL)
fn settled(checked: std::result::Result<Result<VerifyResult>, String>) -> Result<VerifyResult> {
    checked.unwrap_or_else(|panic| Err(anyhow::anyhow!("Internal error in ref: {panic}")))
}

/// Verify one URL. `Err` means nothing may be recorded for it (ADR-005 rule 3):
/// Chrome itself failed ([`ChromeFailed`](crate::browser::ChromeFailed)), or a
/// tab could not be opened or set up, which says nothing about the URL either.
/// A navigation that fails is the URL's (in `PageResult::error`).
async fn verify_url(pool: &BrowserPool, url: &str, timeout: u64) -> Result<VerifyResult> {
    if let Err(e) = crate::guard::check_web_url(url) {
        return Ok(VerifyResult::new(Status::Dead, Some(e)));
    }
    let page = pool.new_page().await.context("Could not open a tab")?;
    verify_on(&page, url, timeout).await
}

/// [`verify_url`] on a tab already open. A tab that cannot load anything any
/// more (it closed) says nothing about the URL, so it is an error, never a
/// dead reference; a Chrome failure stays a [`ChromeFailed`](crate::browser::ChromeFailed).
async fn verify_on(
    page: &crate::browser::BrowserPage,
    url: &str,
    timeout: u64,
) -> Result<VerifyResult> {
    let loaded = page.goto(url, timeout).await;
    let nav = loaded.context("The tab was gone before it could load the page")?;
    if nav.timed_out() {
        let note = format!("No answer within {timeout} ms");
        return Ok(VerifyResult::new(Status::Timeout, Some(note)));
    }
    if nav.proxy_failed() {
        return Ok(VerifyResult {
            status: None,
            notes: nav.error,
            title: None,
        });
    }
    judge(page, url, nav).await
}

/// The status of a page Chrome loaded
async fn judge(
    page: &crate::browser::BrowserPage,
    url: &str,
    nav: crate::browser::PageResult,
) -> Result<VerifyResult> {
    // Check for navigation errors (DNS, connection, etc.)
    if nav.error.is_some() {
        return Ok(VerifyResult::new(Status::Dead, nav.error));
    }

    let failed = nav.status.filter(|c| *c >= 400);

    // Get page content to detect walls and bot checks; a page that cannot be
    // read has neither
    let html = page_failure(page.content().await)?.unwrap_or_default();
    let access = access::detect(&html);

    // A redirect to another host (www. does not count) is a redirect, unless
    // it ends in a bot check
    if failed.is_none() && access != Access::BotCheck {
        if let Some(moved_to) = crate::fetch::redirect_target(url, page.current_url().await?) {
            return Ok(VerifyResult::new(Status::Redirect, Some(moved_to)));
        }
    }

    // A bot check often answers 403, and does not mean the reference is gone;
    // any other 4xx or 5xx response means it is dead
    let (status, notes) = match (access, failed) {
        (Access::BotCheck, _) => (Status::Blocked, Some("Bot check".to_string())),
        (_, Some(code)) => (Status::Dead, Some(format!("HTTP {code}"))),
        (Access::Paywall, None) => (Status::Paywall, Some("Paywall detected".to_string())),
        (Access::Login, None) => (Status::Login, Some("Login required".to_string())),
        (Access::Open, None) => (Status::Ok, None),
    };
    // The title of a sign-in page or a bot check is not the page's
    let title = nav.title.filter(|t| status == Status::Ok && !t.is_empty());
    Ok(VerifyResult {
        status: Some(status),
        notes,
        title,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::test_server::{ref_cmd, serve};
    use std::process::ExitCode;

    /// A references file with one entry per path on the test server
    fn references_for(base: &str, paths: &[&str]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("references.yaml");
        let mut yaml = format!(
            "meta:\n  created: '2026-01-01'\n  last_verified: null\n  tool: ref\n  total_links: {}\nreferences:\n",
            paths.len()
        );
        for (i, path) in paths.iter().enumerate() {
            let category = if i == 0 { "first" } else { "rest" };
            let entry = format!(
                "- id: r{i}\n  url: {base}{path}\n  title: R{i}\n  categories: [{category}]\n  cited_in: []\n  status: pending\n"
            );
            yaml.push_str(&entry);
        }
        std::fs::write(&file, yaml).unwrap();
        (dir, file)
    }

    #[tokio::test]
    async fn every_kind_of_page_gets_its_status() {
        // Needs Chrome (ADR-004)
        let base = serve();
        let paths = [
            "/report",
            "/missing",
            "/moved",
            "/cross-host",
            "/walled",
            "/login",
            "/bot-check",
            "/bot-check-403",
        ];
        let (_dir, file) = references_for(&base, &paths);
        let line = ["verify-refs", "--profile", "fresh", file.to_str().unwrap()];
        let (code, out, _) = ref_cmd(&line).await;
        // A dead reference makes the run fail
        assert_eq!(code, ExitCode::from(1), "{out}");
        let json: serde_json::Value = serde_json::from_str(&out).unwrap();
        let s = &json["summary"];
        assert_eq!(
            (s["ok"].as_u64(), s["dead"].as_u64(), s["redirect"].as_u64()),
            (Some(2), Some(1), Some(1)),
            "{out}"
        );
        assert_eq!(
            (
                s["paywall"].as_u64(),
                s["login"].as_u64(),
                s["blocked"].as_u64()
            ),
            (Some(1), Some(1), Some(2)),
            "{out}"
        );

        let written = std::fs::read_to_string(&file).unwrap();
        assert!(written.contains("HTTP 404"), "{written}");
        assert!(written.contains("http://localhost:"), "{written}");
        assert!(written.contains("Paywall detected"), "{written}");
        assert!(written.contains("Login required"), "{written}");
        assert!(written.contains("Bot check"), "{written}");
    }

    #[tokio::test]
    async fn a_category_limits_what_is_verified_and_a_dry_run_writes_nothing() {
        // Needs Chrome (ADR-004)
        let base = serve();
        let (_dir, file) = references_for(&base, &["/report", "/missing"]);
        let before = std::fs::read_to_string(&file).unwrap();
        let path = file.to_str().unwrap();
        let line = [
            "verify-refs",
            "--profile",
            "fresh",
            "--dry-run",
            "--category",
            "first",
            path,
        ];
        let (code, out, _) = ref_cmd(&line).await;
        assert_eq!(code, ExitCode::SUCCESS, "{out}");
        let json: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(json["summary"]["verified"], 1, "{out}");
        assert_eq!(json["summary"]["skipped"], 1);
        // It says what would change
        let url = format!("{base}/report");
        let checked = serde_json::json!([{"url": url, "status": "ok", "was": "pending"}]);
        assert_eq!(json["references"], checked, "{out}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
    }

    #[tokio::test]
    async fn a_page_without_an_answer_is_tried_again_and_is_not_dead() {
        // Needs Chrome (ADR-004). Before, a slow page was dead.
        use wiremock::matchers::path;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        let answer = || ResponseTemplate::new(200).set_body_raw("<p>Here.</p>", "text/html");
        let late = || answer().set_delay(std::time::Duration::from_secs(60));
        // Slow the first time only, and slow every time
        let once = Mock::given(path("/once")).respond_with(late());
        once.up_to_n_times(1).mount(&server).await;
        let then = Mock::given(path("/once")).respond_with(answer());
        then.mount(&server).await;
        let always = Mock::given(path("/always")).respond_with(late());
        always.expect(2).mount(&server).await;

        let (_dir, file) = references_for(&server.uri(), &["/once", "/always"]);
        let path = file.to_str().unwrap();
        let line = [
            "verify-refs",
            "--profile",
            "fresh",
            "--timeout",
            "3000",
            path,
        ];
        let (code, out, _) = ref_cmd(&line).await;
        assert_eq!(code, ExitCode::SUCCESS, "slow is not dead: {out}");
        let json: serde_json::Value = serde_json::from_str(&out).unwrap();
        let s = &json["summary"];
        assert_eq!(
            (&s["ok"], &s["timeout"], &s["dead"]),
            (&1.into(), &1.into(), &0.into()),
            "{out}"
        );
        assert_eq!(json["references"][0]["status"], "ok", "{out}");
        assert_eq!(json["references"][1]["status"], "timeout", "{out}");
        assert_eq!(json["references"][1]["notes"], "No answer within 3000 ms");
        let written = std::fs::read_to_string(&file).unwrap();
        assert!(written.contains("status: timeout"), "{written}");
        server.verify().await;
    }

    #[tokio::test]
    async fn a_proxy_that_failed_says_nothing_about_a_reference() {
        // Needs Chrome (ADR-004). Before, the reference was dead.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("references.yaml");
        // Chrome goes to an address of this machine without the proxy
        write_reference(&file, "http://ref-test.invalid/");
        let good = std::fs::read_to_string(&file)
            .unwrap()
            .replace("status: pending", "status: ok\n  notes: kept");
        std::fs::write(&file, good).unwrap();
        let path = file.to_str().unwrap();
        // Nothing listens at the proxy's address
        let proxy = ["--proxy", "http://127.0.0.1:9"];
        let line = [
            "verify-refs",
            "--profile",
            "fresh",
            proxy[0],
            proxy[1],
            path,
        ];
        let (code, out, _) = ref_cmd(&line).await;
        assert_eq!(code, ExitCode::from(1), "the check was not made: {out}");
        let json: serde_json::Value = serde_json::from_str(&out).unwrap();
        let s = &json["summary"];
        assert_eq!(
            (&s["unchecked"], &s["verified"], &s["dead"]),
            (&1.into(), &0.into(), &0.into()),
            "{out}"
        );
        let entry = &json["references"][0];
        assert_eq!(
            (&entry["status"], &entry["unchecked"]),
            (&"ok".into(), &true.into())
        );
        let why = entry["notes"].as_str().unwrap();
        assert!(why.starts_with("PROXY_FAILED: "), "{why}");

        let written = std::fs::read_to_string(&file).unwrap();
        let refs: ReferencesFile = serde_saphyr::from_str(&written).unwrap();
        let entry = &refs.references[0];
        assert_eq!(
            (entry.status, entry.notes.as_deref()),
            (Status::Ok, Some("kept"))
        );
        assert_eq!((&entry.verified, &refs.meta.last_verified), (&None, &None));
    }

    #[tokio::test]
    async fn a_redirect_that_ends_in_a_bot_check_is_a_bot_check() {
        // Needs Chrome (ADR-004)
        let base = serve();
        let (_dir, file) = references_for(&base, &["/cross-host", "/cross-host-check"]);
        let output = verify_refs_core(&args_for(&file, None)).await.unwrap();
        let statuses: Vec<_> = output.references.iter().map(|r| r.status).collect();
        assert_eq!(statuses, [Status::Redirect, Status::Blocked]);
    }

    #[tokio::test]
    async fn a_title_that_is_only_the_url_becomes_the_pages_title() {
        // Needs Chrome (ADR-004). A sign-in page's title is not the page's.
        let base = serve();
        let (_dir, file) = references_for(&base, &["/report", "/fortune", "/login"]);
        let edited = std::fs::read_to_string(&file)
            .unwrap()
            .replace("title: R0", &format!("title: {base}/report"))
            .replace("title: R2", &format!("title: {base}/login"));
        std::fs::write(&file, edited).unwrap();
        let output = verify_refs_core(&args_for(&file, None)).await.unwrap();
        let new: Vec<_> = output
            .references
            .iter()
            .map(|r| r.new_title.as_deref())
            .collect();
        assert_eq!(new, [Some("Quarterly report"), None, None]);
        let text = std::fs::read_to_string(&file).unwrap();
        let refs: ReferencesFile = serde_saphyr::from_str(&text).unwrap();
        let titles: Vec<_> = refs.references.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(titles, ["Quarterly report", "R1", &format!("{base}/login")]);
    }

    #[tokio::test]
    async fn a_file_that_cannot_be_written_back_is_an_error() {
        // Needs Chrome (ADR-004): a folder sits where the temporary file goes
        let base = serve();
        let (dir, file) = references_for(&base, &["/report"]);
        let blocker = format!(".references.yaml.ref-tmp-{}", std::process::id());
        std::fs::create_dir(dir.path().join(blocker)).unwrap();
        let line = ["verify-refs", "--profile", "fresh", file.to_str().unwrap()];
        let (code, _, err) = ref_cmd(&line).await;
        assert_eq!(code, ExitCode::from(2));
        assert!(err.contains("Failed to write"), "{err}");
    }

    #[test]
    fn a_panicked_check_ends_the_run_with_an_error() {
        let ok = VerifyResult::new(Status::Ok, None);
        assert_eq!(settled(Ok(Ok(ok))).unwrap().status, Some(Status::Ok));
        let err = settled(Err("boom".into())).err().unwrap();
        assert_eq!(err.to_string(), "Internal error in ref: boom");
    }

    #[test]
    fn a_pending_reference_counts_as_neither_good_nor_bad() {
        let summary = compute_summary(2, 0, &[Status::Pending, Status::Ok]);
        assert_eq!((summary.ok, summary.dead, summary.verified), (1, 0, 2));
    }

    #[tokio::test]
    async fn a_tab_chrome_refuses_ends_the_run_and_changes_nothing() {
        // Needs Chrome (ADR-004). Chrome is fine, but the tab says nothing
        // about the URL, so nothing is written (ADR-005 rule 3).
        let (_dir, file) = one_reference();
        let before = std::fs::read_to_string(&file).unwrap();
        let pool = crate::browser::tests::pool_that_cannot_set_up_tabs().await;
        let plan = Plan::load(&file, None).await.unwrap();
        let err = plan.run(&pool, 1, 5000, false).await.unwrap_err();
        assert!(!err.is::<crate::browser::ChromeFailed>(), "{err:#}");
        let err = format!("{err:#}");
        assert!(err.contains("Could not open a tab"), "{err}");
        assert!(err.contains("was not changed"), "{err}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
        pool.stop().await;
    }

    #[tokio::test]
    async fn a_tab_gone_before_navigation_is_an_error_that_says_so() {
        // Needs Chrome (ADR-004). Chrome is fine; the closed tab says nothing
        // about the URL, so the reference must not become dead (ADR-005 rule 3).
        let pool = BrowserPool::new(1, Some(&crate::profile::ProfileChoice::Fresh))
            .await
            .unwrap();
        let page = pool.new_page().await.unwrap();
        page.close_tab().await;
        let err = verify_on(&page, "http://127.0.0.1:9/", 5000).await;
        let err = err.err().expect("a closed tab is an error, not a status");
        assert!(!err.is::<crate::browser::ChromeFailed>(), "{err:#}");
        let err = format!("{err:#}");
        assert!(
            err.starts_with("The tab was gone before it could load the page"),
            "{err}"
        );
        drop(page);
        pool.stop().await;
    }

    #[tokio::test]
    async fn verify_starts_its_own_browser_when_none_is_shared() {
        // Needs Chrome (ADR-004)
        let (_dir, file) = one_reference();
        let args = args_for(&file, None);
        let mut out = Vec::new();
        let all_ok = run_verify_refs(args, &mut out).await.unwrap();
        assert!(!all_ok, "a dead reference makes the run fail");
        let output: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(output["summary"]["verified"], 1);
        assert_eq!(output["summary"]["dead"], 1);
        let written = std::fs::read_to_string(&file).unwrap();
        assert!(written.contains("status: dead"), "{written}");
    }

    /// Write a references file with one entry, at a closed port
    pub(crate) fn write_one_reference(file: &std::path::Path) {
        write_reference(file, "http://127.0.0.1:9/");
    }

    /// Write a references file with one entry, at `url`
    pub(crate) fn write_reference(file: &std::path::Path, url: &str) {
        let yaml = format!(
            "meta:\n  created: '2026-01-01'\n  last_verified: null\n  tool: ref\n  total_links: 1\n\
             references:\n- id: one\n  url: {url}\n  title: One\n  categories: [test]\n  \
             cited_in: []\n  status: pending\n"
        );
        std::fs::write(file, yaml).unwrap();
    }

    fn args_for(file: &std::path::Path, category: Option<Vec<String>>) -> VerifyRefsArgs {
        VerifyRefsArgs {
            file: file.to_path_buf(),
            parallel: 2,
            category,
            timeout: 5000,
            dry_run: false,
            profile: crate::profile::ProfileArgs {
                profile: Some(crate::profile::ProfileChoice::Fresh),
            },
            proxy: crate::proxy::ProxyArgs::default(),
        }
    }

    #[tokio::test]
    async fn the_command_needs_no_browser_when_nothing_is_chosen() {
        let (_dir, file) = one_reference();
        let output = verify_refs_core(&args_for(&file, Some(vec!["other".into()])))
            .await
            .unwrap();
        assert_eq!(output.summary.skipped, 1);
    }

    #[tokio::test]
    async fn a_reference_that_is_not_a_web_page_is_dead() {
        // Needs Chrome (ADR-004)
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("references.yaml");
        write_reference(&file, "file:///etc/hostname");
        let output = verify_refs_core(&args_for(&file, None)).await.unwrap();
        assert_eq!(output.summary.dead, 1);
        let written = std::fs::read_to_string(&file).unwrap();
        assert!(written.contains("Only http and https"), "{written}");
    }

    fn one_reference() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("references.yaml");
        write_one_reference(&file);
        (dir, file)
    }

    #[tokio::test]
    async fn a_chrome_failure_changes_nothing_in_the_file() {
        // Needs Chrome (ADR-004). Before, every entry was written as dead.
        let (_dir, file) = one_reference();
        let before = std::fs::read_to_string(&file).unwrap();
        let pool = Arc::new(
            BrowserPool::new(1, Some(&crate::profile::ProfileChoice::Fresh))
                .await
                .unwrap(),
        );
        pool.kill_chrome().await;

        let plan = Plan::load(&file, None).await.unwrap();
        let err = plan.run(&pool, 1, 5000, false).await.unwrap_err();
        assert!(err.is::<crate::browser::ChromeFailed>(), "{err:#}");
        let err = format!("{err:#}");
        assert!(err.starts_with("http://127.0.0.1:9/: "), "{err}");
        assert!(err.contains("Chrome failed"), "{err}");
        assert!(err.contains("was not changed"), "{err}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
    }

    #[tokio::test]
    async fn chrome_killed_mid_navigation_changes_nothing_in_the_file() {
        // Needs Chrome (ADR-004). Before, the page's failure was written as dead.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("references.yaml");
        let pool = Arc::new(
            BrowserPool::new(1, Some(&crate::profile::ProfileChoice::Fresh))
                .await
                .unwrap(),
        );
        write_reference(
            &file,
            &crate::browser::tests::serve_trap(&pool, "-KILL").await,
        );
        let before = std::fs::read_to_string(&file).unwrap();

        let plan = Plan::load(&file, None).await.unwrap();
        let err = plan.run(&pool, 1, 10_000, false).await.unwrap_err();
        assert!(err.is::<crate::browser::ChromeFailed>(), "{err:#}");
        assert!(format!("{err:#}").contains("was not changed"), "{err:#}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
        pool.stop().await;
    }

    #[tokio::test]
    async fn nothing_chosen_needs_no_browser() {
        let (_dir, file) = one_reference();
        let plan = Plan::load(&file, Some(&["other".to_string()]))
            .await
            .unwrap();
        assert!(plan.is_empty());
        let output = plan.nothing_to_verify();
        assert_eq!(output.summary.total, 1);
        assert_eq!(output.summary.skipped, 1);
        assert_eq!(output.summary.verified, 0);
    }

    #[tokio::test]
    async fn a_stale_reference_is_not_verified() {
        let (_dir, file) = one_reference();
        let text = std::fs::read_to_string(&file).unwrap();
        let mut refs: ReferencesFile = serde_saphyr::from_str(&text).unwrap();
        refs.references[0].status = Status::Stale;
        std::fs::write(&file, serde_saphyr::to_string(&refs).unwrap()).unwrap();
        let plan = Plan::load(&file, None).await.unwrap();
        assert!(plan.is_empty());
        let output = plan.nothing_to_verify();
        assert_eq!((output.summary.total, output.summary.skipped), (1, 1));
    }

    #[test]
    fn test_compute_summary_counts_each_status() {
        let statuses = [
            Status::Ok,
            Status::Dead,
            Status::Dead,
            Status::Paywall,
            Status::Login,
            Status::Redirect,
            Status::Blocked,
            Status::Timeout,
        ];
        let summary = compute_summary(10, 2, &statuses);
        assert_eq!(summary.total, 10);
        assert_eq!(summary.verified, 8);
        assert_eq!(summary.timeout, 1);
        assert_eq!(summary.blocked, 1);
        assert_eq!(summary.ok, 1);
        assert_eq!(summary.dead, 2);
        assert_eq!(summary.paywall, 1);
        assert_eq!(summary.login, 1);
        assert_eq!(summary.redirect, 1);
        assert_eq!(summary.skipped, 2);
    }
}
