//! Starting Chrome, its switches and user agent, and the processes and
//! profile folders it leaves behind

use crate::cookies::Cookie;
use crate::profile;
use crate::proxy::Proxy;
use anyhow::{Context, Result};
use chromiumoxide::browser::BrowserConfigBuilder;
use chromiumoxide::cdp::browser_protocol::network::{CookieParam, TimeSinceEpoch};
use chromiumoxide::{Browser, BrowserConfig};
use std::path::{Path, PathBuf};

/// Set to the Chrome or Chromium program ref should start, instead of searching for one
pub const CHROME_PATH_ENV: &str = "REF_CHROME_PATH";

/// Names of Chrome and Chromium looked for in each folder on `PATH`, in order
#[cfg(not(target_os = "windows"))]
const PATH_NAMES: [&str; 5] = [
    "google-chrome-stable",
    "google-chrome",
    "chromium",
    "chromium-browser",
    "chrome",
];
#[cfg(target_os = "windows")]
const PATH_NAMES: [&str; 1] = ["chrome.exe"];

/// Where Chrome and Chromium are installed on this system, looked at after `PATH`
fn known_paths() -> Vec<String> {
    #[cfg(target_os = "linux")]
    let paths = [
        "/usr/bin/google-chrome-stable",
        "/usr/bin/google-chrome",
        "/usr/bin/chromium-browser",
        "/usr/bin/chromium",
        "/snap/bin/chromium",
        "/usr/local/bin/chrome",
        "/usr/local/bin/chromium",
    ]
    .map(String::from)
    .to_vec();

    #[cfg(target_os = "macos")]
    let paths = [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/Applications/Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
    ]
    .map(String::from)
    .to_vec();

    #[cfg(target_os = "windows")]
    let paths = vec![
        r"C:\Program Files\Google\Chrome\Application\chrome.exe".to_string(),
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe".to_string(),
        format!(
            r"{}\Google\Chrome\Application\chrome.exe",
            std::env::var("LOCALAPPDATA").unwrap_or_default()
        ),
    ];

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    let paths = Vec::new();

    paths
}

/// The Chrome to start: [`CHROME_PATH_ENV`] when it is set, else the first
/// Chrome or Chromium on `PATH`, else the first one installed where it usually is.
///
/// # Errors
/// When [`CHROME_PATH_ENV`] is not a program, or no Chrome is found; the
/// message says everything that was looked at.
pub(crate) fn detect_chrome_path() -> Result<PathBuf, String> {
    find_chrome(
        std::env::var_os(CHROME_PATH_ENV).as_deref(),
        std::env::var_os("PATH").as_deref(),
        &known_paths(),
    )
}

/// [`detect_chrome_path`] with the variable, `PATH` and the known paths given.
/// A path given is used or refused, never replaced by another Chrome. Folders
/// on `PATH` that are not absolute are skipped, so a Chrome in the current
/// folder is never started by accident.
fn find_chrome(
    given: Option<&std::ffi::OsStr>,
    path_var: Option<&std::ffi::OsStr>,
    known: &[String],
) -> Result<PathBuf, String> {
    if let Some(given) = given.filter(|g| !g.is_empty()) {
        let path = PathBuf::from(given);
        if is_program(&path) {
            return Ok(path);
        }
        return Err(format!(
            "{CHROME_PATH_ENV} is {}, which is not a program ref can run. \
             Set it to Chrome or Chromium, or unset it to let ref search.",
            path.display()
        ));
    }
    let folders: Vec<PathBuf> = path_var.map_or_else(Vec::new, |v| {
        std::env::split_paths(v)
            .filter(|d| d.is_absolute())
            .collect()
    });
    let on_path = folders
        .iter()
        .flat_map(|folder| PATH_NAMES.map(|name| folder.join(name)));
    on_path
        .chain(known.iter().map(PathBuf::from))
        .find(|p| is_program(p))
        .ok_or_else(|| not_found(known))
}

/// What ref looked at when no Chrome was found, and what to do
fn not_found(known: &[String]) -> String {
    let mut message = format!(
        "Chrome/Chromium not found. ref looked at:\n  {CHROME_PATH_ENV} (not set)\n  {} in each folder on PATH\n",
        PATH_NAMES.join(", ")
    );
    for path in known {
        message.push_str("  ");
        message.push_str(path);
        message.push('\n');
    }
    message.push_str("Install Chrome or Chromium, or set ");
    message.push_str(CHROME_PATH_ENV);
    message.push_str(" to the program.");
    message
}

/// Whether `path` is a file this user may run (symbolic links followed)
fn is_program(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && runnable(&m))
}

#[cfg(unix)]
fn runnable(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn runnable(_meta: &std::fs::Metadata) -> bool {
    true
}

/// Fresh profile folders not removed yet, each with a token its pool holds,
/// so the final clean-up can tell a pool that is gone from one still in use
/// (see [`remove_open_profiles`]).
type Tracked = Vec<(PathBuf, std::sync::Weak<()>)>;
static OPEN_PROFILES: std::sync::Mutex<Tracked> = std::sync::Mutex::new(Vec::new());

fn tracked() -> std::sync::MutexGuard<'static, Tracked> {
    OPEN_PROFILES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Track `dir` for the final clean-up while `owner` (held by its pool) lives
pub(super) fn track_profile(dir: &Path, owner: &std::sync::Arc<()>) {
    let mut dirs = tracked();
    dirs.retain(|(d, _)| d != dir);
    dirs.push((dir.to_path_buf(), std::sync::Arc::downgrade(owner)));
}

/// Stop tracking `dir` once it is gone; while it is still on disk it stays
/// on the list for the final clean-up
pub(super) fn untrack_profile(dir: &Path) {
    tracked().retain(|(d, _)| d != dir || d.exists());
}

/// Whether `dir` is on the list for the final clean-up
#[cfg(test)]
pub(super) fn is_tracked(dir: &Path) -> bool {
    tracked().iter().any(|(d, _)| d == dir)
}

/// Remove the fresh profiles of pools that are gone without removing them:
/// when ref was interrupted (Ctrl-C or SIGTERM), their Chrome was killed.
/// Profiles of pools still in use are left alone, so this is safe to call
/// while other work runs (tests run the program in-process).
pub fn remove_open_profiles() {
    let mut dirs = tracked();
    for (dir, owner) in dirs.iter() {
        if owner.upgrade().is_none() {
            remove_dir_retrying(dir);
        }
    }
    dirs.retain(|(dir, owner)| owner.upgrade().is_some() || dir.exists());
}

/// Remove a profile folder. A kill reaches only Chrome's main process: its
/// helpers (zygote, GPU, renderers) go on running, and writing to the folder,
/// until they notice it is gone, which takes longer on a busy machine. So end
/// every process still using the folder before each removal, and while the
/// folder is still there wait and remove again (at most 3 times, 300 ms apart).
/// A folder that is gone costs no waiting.
pub(super) fn remove_dir_retrying(dir: &Path) {
    for attempt in 0..3 {
        end_processes_using(dir);
        let _ = std::fs::remove_dir_all(dir);
        if !dir.exists() {
            return;
        }
        if attempt < 2 {
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
    }
}

/// Kill the processes using `dir` until none is left (at most 2 s). A process
/// killed on a busy machine can run on until it is next scheduled, and a Chrome
/// that is not dead yet can start a helper meanwhile, so one pass is not enough.
/// A killed process has no command line any more, so the loop ends once all are gone.
fn end_processes_using(dir: &Path) {
    for _ in 0..100 {
        if !kill_chrome_using(dir) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Extra Chrome switches as (name, value) pairs, without the leading `--`
/// (chromiumoxide adds it; an empty value means a bare switch).
///
/// Most keep Chrome from calling Google (component updates, sync, sign-in,
/// safe browsing, metrics, field trials) while it renders pages for ref.
const CHROME_SWITCHES: [(&str, &str); 21] = [
    ("headless", "new"),
    ("disable-gpu", ""),
    ("disable-dev-shm-usage", ""),
    ("no-first-run", ""),
    ("no-default-browser-check", ""),
    ("disable-background-networking", ""),
    ("disable-component-update", ""),
    ("disable-sync", ""),
    ("disable-default-apps", ""),
    ("disable-extensions", ""),
    ("disable-component-extensions-with-background-pages", ""),
    ("disable-domain-reliability", ""),
    ("disable-client-side-phishing-detection", ""),
    ("disable-breakpad", ""),
    ("disable-field-trial-config", ""),
    ("metrics-recording-only", ""),
    ("no-pings", ""),
    ("no-service-autorun", ""),
    ("password-store", "basic"),
    ("use-mock-keychain", ""),
    ("safebrowsing-disable-auto-update", ""),
];

/// Chrome features to turn off. Passed under the same `disable-features` key
/// chromiumoxide uses (its default is `TranslateUI`), so its builder merges
/// both lists into one switch
/// (Chrome keeps only the last of repeated switches, and the order of
/// separately keyed switches is random).
const DISABLED_FEATURES: [&str; 16] = [
    "Translate",
    "AutofillServerCommunication",
    "NetworkTimeServiceQuerying",
    "PreconnectToSearch",
    "OptimizationHints",
    "OptimizationGuideModelDownloading",
    "MediaRouter",
    "DialMediaRouteProvider",
    "CertificateTransparencyComponentUpdater",
    "InterestFeedContentSuggestions",
    "AccountConsistency",
    "GlobalMediaControls",
    "SafeBrowsingEnhancedProtection",
    "PrivacySandboxSettings4",
    "AimEnabled",
    "WebUIOmniboxPopup",
];

/// Apply [`CHROME_SWITCHES`] and [`DISABLED_FEATURES`] to a launch config.
fn with_chrome_args(mut builder: BrowserConfigBuilder) -> BrowserConfigBuilder {
    for (key, value) in CHROME_SWITCHES {
        builder = if value.is_empty() {
            builder.arg(key)
        } else {
            builder.arg((key, value))
        };
    }
    builder.arg(("disable-features", &DISABLED_FEATURES[..]))
}

pub(super) async fn launch(
    chrome_path: &Path,
    profile_dir: &Path,
    sandbox: bool,
    proxy: Option<&Proxy>,
) -> Result<(Browser, chromiumoxide::Handler)> {
    // chromiumoxide adds the leading "--" itself, so flags are written without it
    // (written with it, Chrome receives "----flag" and silently ignores it).
    let mut builder = BrowserConfig::builder()
        .chrome_executable(chrome_path)
        .user_data_dir(profile_dir)
        .env(PROFILE_MARK, profile_dir.display().to_string());
    builder = with_chrome_args(builder);
    if !sandbox {
        builder = builder.no_sandbox();
    }
    if let Some(proxy) = proxy {
        builder = builder.arg(("proxy-server", proxy.chrome_server().as_str()));
    }
    let config = builder
        .build()
        .map_err(anyhow::Error::msg)
        .context("Browser config error")?;

    Browser::launch(config)
        .await
        .context("Failed to launch Chrome")
}

/// Make sure a saved profile can be used: not Chrome's everyday folder (Chrome
/// 136+ refuses remote control there), created if missing, and not open in
/// another Chrome.
///
/// # Errors
/// Returns an error explaining what to do instead.
pub(crate) fn prepare_saved_profile(dir: &Path, home: Option<&Path>) -> Result<()> {
    if profile::is_chrome_default_dir(dir, home) {
        anyhow::bail!(
            "{} is your everyday Chrome profile. Chrome (version 136 and later) does not \
             let tools like ref control that profile, to protect its cookies. Use ref's \
             own saved profile instead: run `ref login` (without --profile), sign in to \
             your sites there once, and ref reuses those sessions.",
            dir.display()
        );
    }
    create_profile_dir(dir)
        .with_context(|| format!("Cannot create the profile folder {}", dir.display()))?;
    if let Some(pid) = profile_in_use(dir) {
        anyhow::bail!(
            "The profile {} is open in another Chrome (process {pid}): a `ref login` window, \
             a running `ref mcp` server or another ref command. Quit it fully (for `ref login`, \
             close every window) and try again.",
            dir.display()
        );
    }
    Ok(())
}

/// Create `dir` and any missing parents. On Unix they are for their owner only
/// (0700), because the folder holds the sessions you signed in with.
/// A folder that already exists keeps the permissions it has.
fn create_profile_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

/// The live process holding Chrome's `SingletonLock` in `dir`, if any
fn profile_in_use(dir: &Path) -> Option<u32> {
    let target = std::fs::read_link(dir.join("SingletonLock")).ok()?;
    let pid = profile::lock_owner_pid(&target.to_string_lossy())?;
    process_alive(pid).then_some(pid)
}

#[cfg(target_os = "linux")]
pub(super) fn process_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

/// Kill process `pid` outright
#[cfg(unix)]
pub(super) fn kill_process(pid: u32) {
    let _ = std::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status();
}

#[cfg(not(unix))]
pub(super) fn kill_process(_pid: u32) {}

#[cfg(all(unix, not(target_os = "linux")))]
pub(super) fn process_alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(not(unix))]
pub(super) fn process_alive(_pid: u32) -> bool {
    false
}

/// Clean up after ref runs that were killed outright (SIGKILL, power loss):
/// their Chrome may still be running and their profile is still on disk.
/// A profile is stale when the ref process named in it no longer exists.
#[cfg(target_os = "linux")]
pub(super) fn sweep_orphans() {
    sweep_orphans_in(&std::env::temp_dir());
}

/// [`sweep_orphans`] for the profile folders in `folder`
#[cfg(target_os = "linux")]
fn sweep_orphans_in(folder: &Path) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(pid) = profile_owner(&name) else {
            continue;
        };
        if pid == std::process::id() || Path::new(&format!("/proc/{pid}")).exists() {
            continue;
        }
        let dir = entry.path();
        // Wait and retry only after a kill, when Chrome's helpers may still be
        // writing; a folder nothing uses that cannot be removed (another
        // user's, in a shared temporary folder) costs one attempt
        if kill_chrome_using(&dir) {
            remove_dir_retrying(&dir);
        } else {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub(super) fn sweep_orphans() {}

/// The environment variable that names the profile folder of the Chrome that
/// ref starts. Every helper Chrome starts inherits it, also those with no
/// `--user-data-dir` on their command line (the zygote, utility processes).
const PROFILE_MARK: &str = "REF_CHROME_DIR";

/// True when one of the NUL-separated entries in the file `name` of the process
/// at `proc_path` is exactly `wanted` (a file that cannot be read has none)
#[cfg(target_os = "linux")]
fn proc_file_has(proc_path: &Path, name: &str, wanted: &str) -> bool {
    std::fs::read(proc_path.join(name))
        .unwrap_or_default()
        .split(|b| *b == 0)
        .any(|entry| entry == wanted.as_bytes())
}

/// Kill every process that uses `profile`: one with it as its user-data-dir on
/// the command line, or one that inherited ref's [`PROFILE_MARK`] for it from a
/// Chrome that ref started; true when there was one
#[cfg(target_os = "linux")]
fn kill_chrome_using(profile: &Path) -> bool {
    let flag = format!("--user-data-dir={}", profile.display());
    let mark = format!("{PROFILE_MARK}={}", profile.display());
    let mut killed = false;
    for proc_entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Ok(pid) = proc_entry.file_name().to_string_lossy().parse() else {
            continue;
        };
        let path = proc_entry.path();
        if proc_file_has(&path, "cmdline", &flag) || proc_file_has(&path, "environ", &mark) {
            kill_process(pid);
            killed = true;
        }
    }
    killed
}

#[cfg(not(target_os = "linux"))]
fn kill_chrome_using(_profile: &Path) -> bool {
    false
}

/// The ref process id in a profile folder name `ref-chrome-<pid>-<nanos>`
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // only the Linux sweep uses it
fn profile_owner(name: &str) -> Option<u32> {
    let rest = name.strip_prefix("ref-chrome-")?;
    let (pid, nanos) = rest.split_once('-')?;
    nanos.parse::<u32>().ok()?;
    pid.parse().ok()
}

/// A profile folder unique to this process and pool
pub(super) fn unique_profile_dir() -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    std::env::temp_dir().join(format!("ref-chrome-{}-{nanos}", std::process::id()))
}

/// Chrome refuses its sandbox as root; users can also opt out explicitly.
pub(crate) fn want_sandbox(env_value: Option<&str>, root: bool) -> bool {
    let opted_out = env_value.is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    !opted_out && !root
}

#[cfg(target_os = "linux")]
pub(crate) fn running_as_root() -> bool {
    std::fs::read_to_string("/proc/self/status").is_ok_and(|s| uid_is_root(&s))
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn running_as_root() -> bool {
    false
}

/// Parse the `Uid:` line of `/proc/self/status` (real, effective, ...).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn uid_is_root(status: &str) -> bool {
    status
        .lines()
        .find_map(|l| l.strip_prefix("Uid:"))
        .and_then(|rest| rest.split_whitespace().nth(1))
        == Some("0")
}

/// Check a user agent given by the user: not empty, one line, no control characters
/// (it goes into a request header). Surrounding spaces are trimmed.
///
/// # Errors
/// Returns an error saying what is wrong with it.
pub fn validate_user_agent(user_agent: &str) -> Result<String> {
    let ua = user_agent.trim();
    if ua.is_empty() {
        anyhow::bail!("The user agent is empty. Give a name and an email, e.g. \"Jane Doe jane@example.com\".");
    }
    if ua.chars().any(char::is_control) {
        anyhow::bail!("The user agent must be one line without control characters.");
    }
    Ok(ua.to_string())
}

/// Chrome's own user agent, without the "Headless" marker hidden and with
/// ref identifying itself, so sites see a real browser version and who is asking.
pub(super) fn honest_user_agent(chrome_ua: &str) -> String {
    let base = if chrome_ua.is_empty() {
        "Mozilla/5.0 (compatible)".to_string()
    } else {
        chrome_ua.replace("HeadlessChrome", "Chrome")
    };
    format!(
        "{base} mollendorff-ref/{} (+https://github.com/mollendorff-ai/ref)",
        env!("CARGO_PKG_VERSION")
    )
}

pub(super) fn to_cookie_param(c: &Cookie) -> Option<CookieParam> {
    let mut b = CookieParam::builder()
        .name(c.name.clone())
        .value(c.value.clone())
        .domain(c.domain.clone())
        .path(c.path.clone())
        .secure(c.secure)
        .http_only(c.http_only);
    if let Some(exp) = c.expires {
        #[allow(clippy::cast_precision_loss)]
        let exp = exp as f64;
        b = b.expires(TimeSinceEpoch::new(exp));
    }
    b.build().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chrome_is_found_on_this_system() {
        // Chrome is a requirement of ref, so of its tests (ADR-004)
        assert!(is_program(&detect_chrome_path().unwrap()));
    }

    /// A folder with an executable `name` in it (a stand-in for Chrome)
    #[cfg(unix)]
    fn program_in(dir: &Path, name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn the_variable_wins_and_is_never_replaced_by_another_chrome() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let given = program_in(temp.path(), "my-chrome");
        let on_path = tempfile::tempdir().unwrap();
        program_in(on_path.path(), "chromium");
        let path_var = on_path.path().as_os_str();

        let found = find_chrome(Some(given.as_os_str()), Some(path_var), &[]);
        assert_eq!(found, Ok(given.clone()));

        // A file that is not executable, a folder and a missing path are refused
        // by name, though a Chrome is on PATH
        let plain = temp.path().join("plain");
        std::fs::write(&plain, "").unwrap();
        std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644)).unwrap();
        for bad in [
            plain,
            temp.path().to_path_buf(),
            temp.path().join("missing"),
        ] {
            let err = find_chrome(Some(bad.as_os_str()), Some(path_var), &[]).unwrap_err();
            assert!(
                err.starts_with(&format!("{CHROME_PATH_ENV} is {}", bad.display())),
                "{err}"
            );
            assert!(err.contains("unset it"), "{err}");
        }

        // An empty variable counts as not set
        let found = find_chrome(Some("".as_ref()), Some(path_var), &[]);
        assert_eq!(found, Ok(on_path.path().join("chromium")));
    }

    #[cfg(unix)]
    #[test]
    fn path_is_searched_in_order_before_the_known_paths() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        program_in(second.path(), "google-chrome");
        let later_name = program_in(first.path(), "chrome");
        let known_dir = tempfile::tempdir().unwrap();
        let known = vec![program_in(known_dir.path(), "chrome").display().to_string()];
        let path_var =
            std::env::join_paths(["relative/dir".as_ref(), first.path(), second.path()]).unwrap();

        // The first folder on PATH wins, whichever name it has
        assert_eq!(find_chrome(None, Some(&path_var), &known), Ok(later_name));
        // Without PATH, or with nothing on it, the known paths
        assert_eq!(
            find_chrome(None, None, &known),
            Ok(PathBuf::from(&known[0]))
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_chrome_in_a_relative_folder_on_path_is_never_started() {
        // A relative PATH entry would name a Chrome in whatever folder ref runs in
        let path_var = std::ffi::OsString::from(".:relative");
        let err = find_chrome(None, Some(&path_var), &[]).unwrap_err();
        assert!(err.starts_with("Chrome/Chromium not found"), "{err}");
    }

    #[test]
    fn not_found_names_everything_ref_looked_at() {
        let known = vec!["/no/chrome".to_string(), "/no/chromium".to_string()];
        let err = find_chrome(None, Some("/no/such/folder".as_ref()), &known).unwrap_err();
        assert!(
            err.contains(&format!("{CHROME_PATH_ENV} (not set)")),
            "{err}"
        );
        assert!(
            err.contains(&format!("{} in each folder on PATH", PATH_NAMES.join(", "))),
            "{err}"
        );
        for path in &known {
            assert!(err.contains(&format!("\n  {path}\n")), "{err}");
        }
        assert!(
            err.ends_with(&format!("or set {CHROME_PATH_ENV} to the program.")),
            "{err}"
        );
        // Every known path of this system is in the message
        let err = not_found(&known_paths());
        for path in known_paths() {
            assert!(err.contains(&path), "{err}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_new_saved_profile_folder_is_for_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join(".ref").join("chrome-profile");
        prepare_saved_profile(&dir, None).unwrap();
        for made in [dir.parent().unwrap(), dir.as_path()] {
            let mode = std::fs::metadata(made).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700, "{}", made.display());
        }
        // A folder that exists already keeps its permissions
        let shared = temp.path().join("shared");
        std::fs::create_dir(&shared).unwrap();
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755)).unwrap();
        prepare_saved_profile(&shared, None).unwrap();
        let mode = std::fs::metadata(&shared).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
    }

    #[test]
    fn a_profile_open_in_another_chrome_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        // Chrome's lock names its host and process: this process is alive
        let lock = format!("host-{}", std::process::id());
        std::os::unix::fs::symlink(&lock, dir.path().join("SingletonLock")).unwrap();
        let err = prepare_saved_profile(dir.path(), None)
            .unwrap_err()
            .to_string();
        let open = format!("is open in another Chrome (process {})", std::process::id());
        assert!(err.contains(&open), "{err}");
    }

    // The sweep reads /proc, so it exists on Linux only
    #[cfg(target_os = "linux")]
    #[test]
    fn a_leftover_nothing_uses_costs_the_sweep_no_waiting() {
        // A stale entry that cannot be removed as a folder (a plain file), with
        // no Chrome on it, as another user's folder in a shared /tmp would be
        let temp = tempfile::tempdir().unwrap();
        let mut gone = std::process::Command::new("true").spawn().unwrap();
        gone.wait().unwrap();
        let stuck = temp.path().join(format!("ref-chrome-{}-4", gone.id()));
        std::fs::write(&stuck, "x").unwrap();
        let started = std::time::Instant::now();
        sweep_orphans_in(temp.path());
        let took = started.elapsed();
        assert!(stuck.exists());
        assert!(took < std::time::Duration::from_millis(250), "{took:?}");
    }

    #[test]
    fn the_sweep_ends_the_chrome_and_profile_of_a_dead_ref_only() {
        let temp = tempfile::tempdir().unwrap();
        // A process id that is free now: a ref killed before its clean-up
        let mut gone = std::process::Command::new("true").spawn().unwrap();
        gone.wait().unwrap();
        let dead = temp.path().join(format!("ref-chrome-{}-1", gone.id()));
        let own = temp
            .path()
            .join(format!("ref-chrome-{}-2", std::process::id()));
        let live = temp.path().join("ref-chrome-1-3");
        let other = temp.path().join("not-a-profile");
        for dir in [&dead, &own, &live, &other] {
            std::fs::create_dir(dir).unwrap();
        }
        // Its Chrome, still running on the profile
        let mut chrome = std::process::Command::new("sh")
            .arg("-c")
            .arg("sleep 60; true")
            .arg(format!("--user-data-dir={}", dead.display()))
            .spawn()
            .unwrap();

        sweep_orphans_in(temp.path());
        assert!(!dead.exists(), "the dead ref's profile was kept");
        let ended = chrome.wait().unwrap();
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&ended),
            Some(9)
        );
        for kept in [&own, &live, &other] {
            assert!(kept.exists(), "{} was removed", kept.display());
        }
        // A folder that cannot be read is nothing to sweep
        sweep_orphans_in(&temp.path().join("missing"));
    }

    #[test]
    fn test_chrome_switches_are_bare_names() {
        for (key, value) in CHROME_SWITCHES {
            assert!(!key.starts_with('-') && !key.contains('='), "{key}");
            assert!(!value.contains(' '), "{value}");
        }
        assert!(DISABLED_FEATURES.iter().all(|f| !f.contains([',', ' '])));
    }

    #[test]
    fn test_want_sandbox() {
        assert!(want_sandbox(None, false));
        assert!(!want_sandbox(None, true));
        assert!(!want_sandbox(Some("1"), false));
        assert!(!want_sandbox(Some("TRUE"), false));
        assert!(want_sandbox(Some("0"), false));
    }

    #[test]
    fn test_uid_is_root() {
        assert!(uid_is_root("Name:\tref\nUid:\t1000\t0\t0\t0\n"));
        assert!(!uid_is_root("Uid:\t1000\t1000\t1000\t1000\n"));
        assert!(!uid_is_root("Name:\tref\n"));
    }

    #[test]
    fn test_validate_user_agent() {
        assert_eq!(
            validate_user_agent("  Jane Doe jane@example.com ").unwrap(),
            "Jane Doe jane@example.com"
        );
        assert!(validate_user_agent("   ").is_err());
        assert!(validate_user_agent("a\r\nX-Evil: 1").is_err());
    }

    #[test]
    fn test_honest_user_agent() {
        let ua = honest_user_agent(
            "Mozilla/5.0 (X11; Linux x86_64) HeadlessChrome/142.0.0.0 Safari/537.36",
        );
        assert!(ua.contains(" Chrome/142.0.0.0 "));
        assert!(!ua.contains("Headless"));
        assert!(ua.contains("mollendorff-ref/"));
        assert!(honest_user_agent("").starts_with("Mozilla/5.0 (compatible) mollendorff-ref/"));
    }

    #[test]
    fn removing_a_profile_folder_waits_only_while_it_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile");
        std::fs::create_dir_all(profile.join("inner")).unwrap();
        let started = std::time::Instant::now();
        remove_dir_retrying(&profile);
        assert!(!profile.exists());
        // Gone at once: no waiting
        assert!(started.elapsed() < std::time::Duration::from_millis(250));
        let again = std::time::Instant::now();
        remove_dir_retrying(&profile);
        assert!(again.elapsed() < std::time::Duration::from_millis(250));
    }

    /// A child process that is killed when the test ends, whatever its outcome
    struct KillOnDrop(std::process::Child);

    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
        }
    }

    #[test]
    fn processes_still_writing_to_a_profile_are_ended_before_it_is_removed() {
        // Like a Chrome helper that outlives the main process and keeps writing
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile");
        std::fs::create_dir_all(profile.join("inner")).unwrap();
        let mut writer = KillOnDrop(
            std::process::Command::new("sh")
                .arg("-c")
                .arg("d=${0#--user-data-dir=}; touch \"$d/inner/f\"; echo writing; while :; do mkdir -p \"$d/inner\"; touch \"$d/inner/f\"; done")
                .arg(format!("--user-data-dir={}", profile.display()))
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap(),
        );
        // A program that is only starting has no command line in /proc yet
        let mut said = [0; 8];
        let out = writer.0.stdout.as_mut().unwrap();
        std::io::Read::read_exact(out, &mut said).unwrap();
        assert_eq!(&said, b"writing\n");
        remove_dir_retrying(&profile);
        // Ended by a kill before the removal; it was never waited for, so it is
        // a zombie now and `try_wait` returns at once
        let ended = writer.0.try_wait().unwrap();
        assert_eq!(
            ended
                .as_ref()
                .and_then(std::os::unix::process::ExitStatusExt::signal),
            Some(9),
            "the writer was left running"
        );
        assert!(!profile.exists(), "the writer's folder was left behind");
    }

    #[test]
    fn a_helper_with_no_profile_on_its_command_line_is_found_by_its_environment() {
        // Like Chrome's zygote: started by Chrome, so it inherited the mark
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile");
        std::fs::create_dir_all(&profile).unwrap();
        let mut helper = std::process::Command::new("sh")
            .arg("-c")
            .arg("sleep 60; true")
            .env(PROFILE_MARK, profile.display().to_string())
            .spawn()
            .unwrap();
        let other = dir.path().join("other");
        assert!(!kill_chrome_using(&other), "a folder nobody uses");
        assert!(kill_chrome_using(&profile));
        let ended = helper.wait().unwrap();
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&ended),
            Some(9)
        );
    }

    #[test]
    fn a_folder_that_cannot_be_removed_is_tried_three_times() {
        // A plain file is not a folder, so removing it as one always fails
        let dir = tempfile::tempdir().unwrap();
        let stuck = dir.path().join("stuck");
        std::fs::write(&stuck, "x").unwrap();
        let started = std::time::Instant::now();
        remove_dir_retrying(&stuck);
        let took = started.elapsed();
        assert!(stuck.exists());
        // Three tries, two waits of 300 ms between them
        assert!(took >= std::time::Duration::from_millis(600), "{took:?}");
        assert!(took < std::time::Duration::from_secs(3), "{took:?}");
    }

    #[test]
    fn only_the_profiles_of_pools_that_are_gone_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let (live, gone) = (dir.path().join("live"), dir.path().join("gone"));
        std::fs::create_dir_all(&live).unwrap();
        std::fs::create_dir_all(&gone).unwrap();
        let live_owner = std::sync::Arc::new(());
        track_profile(&live, &live_owner);
        track_profile(&gone, &std::sync::Arc::new(()));

        remove_open_profiles();
        assert!(live.exists(), "the profile of a pool in use was removed");
        assert!(
            !gone.exists(),
            "the profile of a pool that is gone was kept"
        );
        assert!(!is_tracked(&gone));
        // A folder still on disk stays tracked
        untrack_profile(&live);
        assert!(is_tracked(&live));
        std::fs::remove_dir(&live).unwrap();
        untrack_profile(&live);
        assert!(!is_tracked(&live));
    }

    #[test]
    fn test_profile_owner() {
        assert_eq!(profile_owner("ref-chrome-4195-594839600"), Some(4195));
        assert_eq!(profile_owner("ref-chrome-x-1"), None);
        assert_eq!(profile_owner("ref-chrome-12"), None);
        assert_eq!(profile_owner("ref-chrome-12-abc"), None);
        assert_eq!(profile_owner("chromiumoxide-runner"), None);
        let own = unique_profile_dir();
        let name = own.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(profile_owner(&name), Some(std::process::id()));
    }

    #[test]
    fn test_unique_profile_dirs() {
        let a = unique_profile_dir();
        std::thread::sleep(std::time::Duration::from_millis(1));
        assert_ne!(a, unique_profile_dir());
        assert!(a.starts_with(std::env::temp_dir()));
    }

    #[test]
    fn test_to_cookie_param() {
        let c = Cookie {
            domain: ".example.com".into(),
            path: "/".into(),
            secure: true,
            http_only: true,
            expires: Some(1_893_456_000),
            name: "sid".into(),
            value: "abc".into(),
        };
        let p = to_cookie_param(&c).unwrap();
        assert_eq!(p.name, "sid");
        assert_eq!(p.domain.as_deref(), Some(".example.com"));
        assert!(p.expires.is_some());
        let session = Cookie { expires: None, ..c };
        assert!(to_cookie_param(&session).unwrap().expires.is_none());
    }
}
