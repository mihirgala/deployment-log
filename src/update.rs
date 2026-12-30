//! Self-update support. Checks the latest GitHub release, downloads and
//! verifies the platform asset, and stages it over the running app. The new
//! version is used on the next launch (or immediately via "Restart").

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const VERSION: &str = match option_env!("DEPLOYMENT_LOG_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};
pub const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

const REPO: &str = "mihirgala/deployment-log";
const MAX_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Vec<String>,
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            write!(f, "-{}", self.pre.join("."))?;
        }
        Ok(())
    }
}

impl Version {
    pub fn parse(input: &str) -> Option<Self> {
        let s = input.trim();
        let s = s
            .strip_prefix('v')
            .or_else(|| s.strip_prefix('V'))
            .unwrap_or(s);
        let s = s.split('+').next()?;
        let (core, pre) = match s.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (s, None),
        };
        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        let pre = match pre {
            Some(pre) => {
                let ids: Vec<String> = pre.split('.').map(str::to_string).collect();
                if ids.is_empty()
                    || ids.iter().any(|p| {
                        p.is_empty() || !p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
                {
                    return None;
                }
                ids
            }
            None => Vec::new(),
        };
        Some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }
}

fn cmp_pre(a: &[String], b: &[String]) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => {
            for (x, y) in a.iter().zip(b) {
                let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(nx), Ok(ny)) => nx.cmp(&ny),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => x.cmp(y),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            a.len().cmp(&b.len())
        }
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| cmp_pre(&self.pre, &other.pre))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub digest: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Release {
    pub tag: String,
    pub version: Version,
    pub page_url: String,
    pub assets: Vec<Asset>,
}

impl Release {
    pub fn from_json(v: &Value) -> Result<Self> {
        ensure!(v["draft"] != true, "The latest release is still a draft.");
        let tag = v["tag_name"]
            .as_str()
            .context("The latest release has no tag name.")?
            .to_string();
        let version =
            Version::parse(&tag).with_context(|| format!("Unrecognized release version {tag}."))?;
        let assets = v["assets"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|a| {
                        Some(Asset {
                            name: a["name"].as_str()?.to_string(),
                            url: a["browser_download_url"].as_str()?.to_string(),
                            size: a["size"].as_u64().unwrap_or(0),
                            digest: a["digest"].as_str().map(str::to_string),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self {
            tag,
            version,
            page_url: v["html_url"].as_str().unwrap_or("").to_string(),
            assets,
        })
    }

    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|a| a.name == name)
    }
}

pub fn platform_asset_name() -> Option<&'static str> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "deployment-log-windows-x64.exe",
        ("macos", "aarch64") => "deployment-log-macos-arm64.tar.gz",
        ("macos", "x86_64") => "deployment-log-macos-x64.tar.gz",
        ("linux", "x86_64") => "deployment-log-linux-x64.tar.gz",
        ("linux", "aarch64") => "deployment-log-linux-arm64.tar.gz",
        _ => return None,
    })
}

/// Parse `sha256sum` lines: `<hex>  <name>` or `<hex> *<name>`.
pub fn parse_checksums(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let hash = parts.next()?;
            let name = parts.next()?;
            if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            Some((
                hash.to_ascii_lowercase(),
                name.trim_start_matches('*').to_string(),
            ))
        })
        .collect()
}

/// Updates are installed automatically in release builds. Development builds
/// only check, unless DEPLOYMENT_LOG_ALLOW_DEV_UPDATE is set for testing.
pub fn install_enabled() -> bool {
    !cfg!(debug_assertions)
        || std::env::var_os("DEPLOYMENT_LOG_ALLOW_DEV_UPDATE").is_some_and(|v| !v.is_empty())
}

fn client(timeout: Duration) -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .https_only(true)
        .user_agent(format!("DeploymentLog/{VERSION}"))
        .connect_timeout(Duration::from_secs(15))
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let allowed = matches!(
                attempt.url().host_str(),
                Some(h) if h == "github.com" || h == "api.github.com" || h.ends_with(".githubusercontent.com")
            );
            if attempt.previous().len() < 8 && allowed && attempt.url().scheme() == "https" {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .context("Could not prepare the update request.")
}

fn authorize(
    mut req: reqwest::blocking::RequestBuilder,
    token: Option<&str>,
) -> reqwest::blocking::RequestBuilder {
    if let Some(t) = token.map(str::trim).filter(|t| !t.is_empty()) {
        req = req.bearer_auth(t);
    }
    req
}

fn fetch_latest(client: &reqwest::blocking::Client, token: Option<&str>) -> Result<Release> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let req = authorize(
        client
            .get(url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28"),
        token,
    );
    let res = req.send().map_err(|e| e.without_url())?;
    let status = res.status();
    match status.as_u16() {
        404 => {
            bail!("No published release was found. Push a v* tag to publish one.")
        }
        401 | 403 => bail!(
            "GitHub refused the update request (HTTP {}). Check the API rate limit and try again later.",
            status.as_u16()
        ),
        _ => {}
    }
    ensure!(
        status.is_success(),
        "The update server returned HTTP {}.",
        status.as_u16()
    );
    let v: Value = res
        .json()
        .context("The update server returned an unexpected response.")?;
    Release::from_json(&v)
}

fn checksum_for(
    release: &Release,
    asset: &Asset,
    client: &reqwest::blocking::Client,
    token: Option<&str>,
) -> Result<String> {
    if let Some(digest) = &asset.digest {
        let hash = digest
            .strip_prefix("sha256:")
            .or_else(|| digest.strip_prefix("SHA256:"));
        if let Some(hash) =
            hash.filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Ok(hash.to_ascii_lowercase());
        }
    }
    let sums = release.asset("SHA256SUMS.txt").context(
        "This release has no SHA256SUMS.txt or asset digest, so the download cannot be verified. Refusing to update.",
    )?;
    let res = authorize(client.get(&sums.url), token)
        .send()
        .map_err(|e| e.without_url())?;
    ensure!(
        res.status().is_success(),
        "Could not download SHA256SUMS.txt (HTTP {}).",
        res.status().as_u16()
    );
    let text = res.text().context("Could not read SHA256SUMS.txt.")?;
    parse_checksums(&text)
        .into_iter()
        .find(|(_, name)| name == &asset.name)
        .map(|(hash, _)| hash)
        .with_context(|| format!("SHA256SUMS.txt has no entry for {}.", asset.name))
}

#[derive(Debug, Clone)]
pub struct ReadyUpdate {
    pub version: String,
    pub page_url: String,
    pub asset: Asset,
    pub checksum: String,
}

#[derive(Debug, Clone)]
pub enum CheckOutcome {
    UpToDate { latest: String },
    Available(ReadyUpdate),
}

/// Check for an update, trying each token candidate in order. Returns the
/// outcome and the token that worked, if any, for the download that follows.
pub fn check(tokens: &[String]) -> Result<(CheckOutcome, Option<String>)> {
    // The repository is public, so an anonymous request is the final fallback;
    // a stale saved token must never block updates.
    for token in tokens {
        if let Ok(outcome) = check_with(Some(token)) {
            return Ok((outcome, Some(token.clone())));
        }
    }
    Ok((check_with(None)?, None))
}

fn check_with(token: Option<&str>) -> Result<CheckOutcome> {
    let client = client(Duration::from_secs(20))?;
    let release = fetch_latest(&client, token)?;
    let current =
        Version::parse(VERSION).with_context(|| format!("Unrecognized app version {VERSION}."))?;
    if release.version <= current {
        return Ok(CheckOutcome::UpToDate {
            latest: release.version.to_string(),
        });
    }
    let name =
        platform_asset_name().context("Automatic updates are not available for this platform.")?;
    let asset = release
        .asset(name)
        .cloned()
        .with_context(|| format!("Release {} does not include {name}.", release.tag))?;
    let checksum = checksum_for(&release, &asset, &client, token)?;
    Ok(CheckOutcome::Available(ReadyUpdate {
        version: release.version.to_string(),
        page_url: release.page_url,
        asset,
        checksum,
    }))
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn verify_sha256(path: &Path, expected: &str) -> Result<()> {
    let actual = sha256_file(path)?;
    let expected = expected
        .trim()
        .trim_start_matches("sha256:")
        .to_ascii_lowercase();
    ensure!(
        actual == expected,
        "The downloaded update failed its checksum check and was discarded."
    );
    Ok(())
}

fn download(
    client: &reqwest::blocking::Client,
    asset: &Asset,
    token: Option<&str>,
    dest: &Path,
) -> Result<()> {
    let res = authorize(
        client
            .get(&asset.url)
            .header("Accept", "application/octet-stream"),
        token,
    )
    .send()
    .map_err(|e| e.without_url())?;
    let status = res.status();
    ensure!(
        status.is_success(),
        "Downloading the update failed (HTTP {}).",
        status.as_u16()
    );
    let cap = if asset.size > 0 {
        asset.size.min(MAX_DOWNLOAD_BYTES)
    } else {
        MAX_DOWNLOAD_BYTES
    };
    let mut file = fs::File::create(dest).context("Could not create the update download file.")?;
    let mut body = res.take(cap + 1);
    let copied =
        std::io::copy(&mut body, &mut file).context("Could not save the update download.")?;
    let _ = file.flush();
    ensure!(
        copied <= cap,
        "The update download was larger than expected and was discarded."
    );
    if asset.size > 0 {
        ensure!(
            copied == asset.size,
            "The update download was incomplete. Try again later."
        );
    }
    Ok(())
}

pub fn running_exe() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("Cannot locate the running Deployment Log app.")?;
    Ok(normalize_path(exe))
}

fn normalize_path(p: PathBuf) -> PathBuf {
    let p = fs::canonicalize(&p).unwrap_or(p);
    #[cfg(windows)]
    {
        if let Some(s) = p.to_str() {
            if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
                return PathBuf::from(format!(r"\\{rest}"));
            }
            if let Some(rest) = s.strip_prefix(r"\\?\") {
                return PathBuf::from(rest);
            }
        }
    }
    p
}

/// Downloads, verifies and stages an update over the running app.
pub fn install(update: &ReadyUpdate, token: Option<&str>) -> Result<()> {
    let exe = running_exe()?;
    let work = std::env::temp_dir().join(format!(
        "deployment-log-update-{}-{}",
        std::process::id(),
        update.version
    ));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).context("Cannot create a temporary folder for the update.")?;
    let outcome = (|| -> Result<()> {
        let archive = work.join(&update.asset.name);
        let client = client(Duration::from_secs(300))?;
        download(&client, &update.asset, token, &archive)?;
        verify_sha256(&archive, &update.checksum)?;
        install_download(&archive, &exe, &work)
    })();
    let _ = fs::remove_dir_all(&work);
    outcome
}

/// Move the verified update over `target`, keeping the previous file as
/// `<target>.old` so a failed swap can be rolled back. Windows cannot
/// overwrite a running executable, but it can rename it out of the way.
#[cfg(windows)]
fn replace_file_with_update(target: &Path, new_file: &Path) -> Result<()> {
    let name = target
        .file_name()
        .context("The app path has no file name.")?
        .to_string_lossy()
        .into_owned();
    let staged = target.with_file_name(format!("{name}.new"));
    let old = target.with_file_name(format!("{name}.old"));
    let _ = fs::remove_file(&staged);
    fs::copy(new_file, &staged).with_context(|| {
        format!(
            "Cannot write an update next to {}. Move Deployment Log to a folder you can write to.",
            target.display()
        )
    })?;
    // An MCP server started from an earlier build keeps `.old` locked.
    let old = match fs::remove_file(&old) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            target.with_file_name(format!("{name}.{}.old", std::process::id()))
        }
        _ => old,
    };
    fs::rename(target, &old).with_context(|| {
        format!(
            "Cannot replace {} while it is running. Move Deployment Log to a folder you can write to, then try again.",
            target.display()
        )
    })?;
    if let Err(e) = fs::rename(&staged, target) {
        let _ = fs::rename(&old, target);
        let _ = fs::remove_file(&staged);
        bail!("Could not finish installing the update: {e}");
    }
    Ok(())
}

#[cfg(windows)]
fn install_download(download: &Path, exe: &Path, _work: &Path) -> Result<()> {
    replace_file_with_update(exe, download)
}

/// Deletes the previous executable left behind by an update.
#[cfg(windows)]
pub fn cleanup_previous() {
    let Ok(exe) = running_exe() else { return };
    let Some(name) = exe.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return;
    };
    let _ = fs::remove_file(exe.with_file_name(format!("{name}.old")));
    let entries = exe.parent().and_then(|dir| fs::read_dir(dir).ok());
    for entry in entries.into_iter().flatten().flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        if file.starts_with(&format!("{name}.")) && file.ends_with(".old") {
            let _ = fs::remove_file(entry.path());
        }
    }
    let _ = fs::remove_file(exe.with_file_name(format!("{name}.new")));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn extract_tar(archive: &Path, dest: &Path) -> Result<()> {
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(archive)
        .arg("-C")
        .arg(dest)
        .status()
        .context("Cannot start tar to unpack the update.")?;
    ensure!(status.success(), "Could not unpack the update archive.");
    Ok(())
}

/// Replace a standalone Unix executable and stage it next to the old one.
/// `sign` re-applies an ad hoc macOS signature, required on Apple silicon.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn stage_binary(fresh: &Path, exe: &Path, _sign: bool) -> Result<()> {
    let name = exe
        .file_name()
        .context("The app path has no file name.")?
        .to_string_lossy()
        .into_owned();
    let staged = exe.with_file_name(format!(".{name}.new"));
    let _ = fs::remove_file(&staged);
    fs::copy(fresh, &staged).with_context(|| {
        format!(
            "Cannot write an update next to {}. Move Deployment Log to a folder you can write to.",
            exe.display()
        )
    })?;
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(target_os = "macos")]
    if _sign {
        sign(&staged)?;
    }
    fs::rename(&staged, exe).with_context(|| {
        format!(
            "Cannot replace {}. Move Deployment Log to a folder you can write to, then try again.",
            exe.display()
        )
    })?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn find_binary(dir: &Path, depth: usize) -> Option<PathBuf> {
    let mut subdirs = Vec::new();
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_file() {
            if path.file_name().and_then(|n| n.to_str()) == Some("deployment-log") {
                return Some(path);
            }
        } else if path.is_dir() && depth > 0 {
            subdirs.push(path);
        }
    }
    subdirs.into_iter().find_map(|d| find_binary(&d, depth - 1))
}

#[cfg(target_os = "linux")]
fn install_download(download: &Path, exe: &Path, work: &Path) -> Result<()> {
    let unpacked = work.join("unpacked");
    fs::create_dir_all(&unpacked)?;
    extract_tar(download, &unpacked)?;
    let fresh = find_binary(&unpacked, 2)
        .context("The update archive does not contain the deployment-log executable.")?;
    stage_binary(&fresh, exe, false)
}

#[cfg(target_os = "linux")]
pub fn cleanup_previous() {
    let Ok(exe) = running_exe() else { return };
    if let Some(name) = exe.file_name() {
        let _ = fs::remove_file(exe.with_file_name(format!(".{}.new", name.to_string_lossy())));
    }
}

#[cfg(target_os = "macos")]
fn app_bundle(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    if macos.file_name()? != "MacOS" {
        return None;
    }
    let contents = macos.parent()?;
    if contents.file_name()? != "Contents" {
        return None;
    }
    let bundle = contents.parent()?;
    if bundle.extension().and_then(|e| e.to_str()) != Some("app") {
        return None;
    }
    Some(bundle.to_path_buf())
}

#[cfg(target_os = "macos")]
fn find_app(dir: &Path, depth: usize) -> Option<PathBuf> {
    let mut subdirs = Vec::new();
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) == Some("app")
            && path.join("Contents/MacOS").is_dir()
        {
            return Some(path);
        }
        if depth > 0 {
            subdirs.push(path);
        }
    }
    subdirs.into_iter().find_map(|d| find_app(&d, depth - 1))
}

#[cfg(target_os = "macos")]
fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let src = entry.path();
        let dst = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_dir(&src, &dst)?;
        } else if kind.is_file() {
            fs::copy(&src, &dst)?;
        } else if kind.is_symlink() {
            let target = fs::read_link(&src)?;
            std::os::unix::fs::symlink(&target, &dst).ok();
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn sign(path: &Path) -> Result<()> {
    // Keep the Keychain ACL valid across updates: pin to the bundle id, not the
    // per-build cdhash. codesign reads the requirement from a file.
    let req = std::env::temp_dir().join(format!("deployment-log-{}.req", std::process::id()));
    fs::write(
        &req,
        "designated => identifier \"com.mihirgala.deployment-log\"\n",
    )?;
    let status = Command::new("codesign")
        .arg("--force")
        .arg("--sign")
        .arg("-")
        .arg("-r")
        .arg(&req)
        .arg(path)
        .status()
        .context("Cannot start codesign to sign the update.");
    let _ = fs::remove_file(&req);
    let status = status?;
    ensure!(status.success(), "Could not sign the downloaded app.");
    Ok(())
}

#[cfg(target_os = "macos")]
fn install_download(download: &Path, exe: &Path, work: &Path) -> Result<()> {
    let unpacked = work.join("unpacked");
    fs::create_dir_all(&unpacked)?;
    extract_tar(download, &unpacked)?;
    if let Some(bundle) = app_bundle(exe) {
        let fresh = find_app(&unpacked, 2)
            .context("The update archive does not contain Deployment Log.app.")?;
        sign(&fresh)?;
        let parent = bundle
            .parent()
            .context("The app bundle has no parent folder.")?;
        let name = bundle
            .file_name()
            .context("The app bundle has no name.")?
            .to_string_lossy()
            .into_owned();
        let staged = parent.join(format!(".{name}.new"));
        let old = parent.join(format!(".{name}.old"));
        let _ = fs::remove_dir_all(&staged);
        copy_dir(&fresh, &staged).with_context(|| {
            format!(
                "Cannot write an update next to {}. Move Deployment Log to a folder you can write to.",
                bundle.display()
            )
        })?;
        let _ = fs::remove_dir_all(&old);
        fs::rename(&bundle, &old).with_context(|| {
            format!(
                "Cannot replace {} while it is running. Move Deployment Log to a folder you can write to, then try again.",
                bundle.display()
            )
        })?;
        if let Err(e) = fs::rename(&staged, &bundle) {
            let _ = fs::rename(&old, &bundle);
            let _ = fs::remove_dir_all(&staged);
            bail!("Could not finish installing the update: {e}");
        }
        Ok(())
    } else {
        let fresh = find_app(&unpacked, 2)
            .map(|app| app.join("Contents/MacOS/deployment-log"))
            .filter(|p| p.is_file())
            .context("The update archive does not contain the app binary.")?;
        stage_binary(&fresh, exe, true)
    }
}

#[cfg(target_os = "macos")]
pub fn cleanup_previous() {
    let Ok(exe) = running_exe() else { return };
    let Some(bundle) = app_bundle(&exe) else {
        return;
    };
    let (Some(parent), Some(name)) = (bundle.parent(), bundle.file_name()) else {
        return;
    };
    let name = name.to_string_lossy();
    let _ = fs::remove_dir_all(parent.join(format!(".{name}.old")));
    let _ = fs::remove_dir_all(parent.join(format!(".{name}.new")));
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn install_download(_download: &Path, _exe: &Path, _work: &Path) -> Result<()> {
    bail!("Automatic updates are not supported on this platform.");
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn cleanup_previous() {}

/// Launch the newly installed executable with the same arguments.
pub fn restart() -> Result<()> {
    let exe = running_exe()?;
    let mut cmd = Command::new(&exe);
    // The restarted copy must show its window and may start while this one is
    // still exiting, so it waits for the single-instance lock.
    cmd.args(std::env::args_os().skip(1).filter(|a| {
        !matches!(
            a.to_string_lossy().as_ref(),
            "--browse" | "--hidden" | "--restarted"
        )
    }));
    cmd.arg("--restarted");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.spawn()
        .with_context(|| format!("Could not start {}", exe.display()))?;
    Ok(())
}

fn gh_token() -> Option<String> {
    let mut cmd = Command::new("gh");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let out = cmd.args(["auth", "token"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!token.is_empty()).then_some(token)
}

/// Optional tokens, in order: environment variables, then an existing `gh`
/// CLI login. The repository is public, so none are required, and nothing is
/// read from the system keychain.
pub fn token_candidates() -> Vec<String> {
    let mut tokens = Vec::new();
    let mut add = |token: String| {
        if !token.is_empty() && !tokens.contains(&token) {
            tokens.push(token);
        }
    };
    for key in ["DEPLOYMENT_LOG_UPDATE_TOKEN", "GITHUB_TOKEN", "GH_TOKEN"] {
        if let Ok(value) = std::env::var(key) {
            add(value.trim().to_string());
        }
    }
    if let Some(token) = gh_token() {
        add(token);
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn version_ordering() {
        assert!(Version::parse("1.2.3") > Version::parse("1.2.2"));
        assert!(Version::parse("v0.10.0") > Version::parse("0.9.9"));
        assert!(Version::parse("1.0.0") > Version::parse("1.0.0-rc.1"));
        assert!(Version::parse("1.0.0-rc.2") > Version::parse("1.0.0-rc.1"));
        assert!(Version::parse("1.0.0-rc.10") > Version::parse("1.0.0-rc.2"));
        assert!(Version::parse("1.0.0-beta") > Version::parse("1.0.0-alpha"));
        assert_eq!(Version::parse("0.2.0+build5"), Version::parse("v0.2.0"));
        assert_eq!(Version::parse("1.2.3").unwrap().to_string(), "1.2.3");
        for bad in ["", "latest", "1.2", "1.2.3.4", "1.2.x", "1.2.3-"] {
            assert!(Version::parse(bad).is_none(), "{bad:?} should be rejected");
        }
        assert!(Version::parse("v0.2.0") > Version::parse("0.1.0"));
        assert!(Version::parse("v0.1.0") <= Version::parse("0.1.0"));
        assert!(Version::parse("v0.0.9") < Version::parse("0.1.0"));
        assert!(Version::parse("nightly").is_none());
    }

    #[test]
    fn release_parsing() {
        let payload = json!({
            "tag_name": "v0.4.0",
            "html_url": "https://github.com/mihirgala/deployment-log/releases/tag/v0.4.0",
            "draft": false,
            "assets": [
                {"name": "deployment-log-windows-x64.exe", "browser_download_url": "https://example.test/win.exe", "size": 12, "digest": "sha256:ABC"},
                {"name": "SHA256SUMS.txt", "browser_download_url": "https://example.test/sums", "size": 99}
            ]
        });
        let release = Release::from_json(&payload).unwrap();
        assert_eq!(release.tag, "v0.4.0");
        assert_eq!(release.version.to_string(), "0.4.0");
        assert_eq!(
            release
                .asset("deployment-log-windows-x64.exe")
                .unwrap()
                .size,
            12
        );
        assert!(release.asset("missing").is_none());
        assert!(Release::from_json(&json!({"tag_name": "nightly", "draft": false})).is_err());
        assert!(Release::from_json(&json!({"tag_name": "v1.0.0", "draft": true})).is_err());

        let sums = "\
aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  deployment-log-windows-x64.exe\r
BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB *deployment-log-linux-x64.tar.gz\r
not-a-hash  ignored.bin\r
";
        let parsed = parse_checksums(sums);
        assert_eq!(
            parsed,
            vec![
                ("a".repeat(64), "deployment-log-windows-x64.exe".to_string()),
                (
                    "b".repeat(64),
                    "deployment-log-linux-x64.tar.gz".to_string()
                ),
            ]
        );
    }

    #[test]
    fn checksum_roundtrip() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let file = tmp.path().join("asset.bin");
        fs::write(&file, b"deployment-log update payload")?;
        let hash = sha256_file(&file)?;
        assert_eq!(hash.len(), 64);
        verify_sha256(&file, &hash)?;
        verify_sha256(&file, &format!("sha256:{}", hash.to_uppercase()))?;
        let wrong = if hash.starts_with('0') {
            format!("1{}", &hash[1..])
        } else {
            format!("0{}", &hash[1..])
        };
        assert!(verify_sha256(&file, &wrong).is_err());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn windows_swap_keeps_previous_copy() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let target = tmp.path().join("deployment-log.exe");
        let download = tmp.path().join("download.exe");
        fs::write(&target, b"old build")?;
        fs::write(&download, b"new build")?;
        replace_file_with_update(&target, &download)?;
        assert_eq!(fs::read(&target)?, b"new build");
        assert_eq!(
            fs::read(tmp.path().join("deployment-log.exe.old"))?,
            b"old build"
        );
        assert!(!tmp.path().join("deployment-log.exe.new").exists());

        // A second update replaces the stale .old copy cleanly.
        fs::write(&download, b"newer build")?;
        replace_file_with_update(&target, &download)?;
        assert_eq!(fs::read(&target)?, b"newer build");
        assert_eq!(
            fs::read(tmp.path().join("deployment-log.exe.old"))?,
            b"new build"
        );
        Ok(())
    }
}
