use anyhow::{Context, Result, bail, ensure};
use chrono::{Local, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{LazyLock, Mutex},
    time::Duration,
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub url: String,
    pub repos: Vec<PathBuf>,
    pub workspace: Option<PathBuf>,
    pub environments: String,
    pub sides: String,
    pub count: usize,
    pub defaults: std::collections::BTreeMap<PathBuf, [String; 3]>,
    pub deployer_mode: bool,
    pub notify_name: String,
    /// This deployer's tag (e.g. "khantil"); rows tagged to others skip them.
    pub deployer_handle: String,
    pub dismissed: std::collections::BTreeSet<String>,
    pub start_at_login: bool,
}

/// Deployers that can be tagged on a request, written to Notes as `@name`.
pub const DEPLOYERS: [&str; 3] = ["Khantil", "Ronak", "Yash"];

fn handle_key(value: &str) -> String {
    value.trim().trim_start_matches('@').to_lowercase()
}

/// Known deployers tagged with `@name` anywhere in `text`.
pub fn tags_in(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for word in text.split_whitespace() {
        if let Some(name) = word.strip_prefix('@') {
            let key = name.trim_end_matches(|c: char| !c.is_alphanumeric());
            let key = key.to_lowercase();
            if DEPLOYERS.iter().any(|d| d.to_lowercase() == key) && !found.contains(&key) {
                found.push(key);
            }
        }
    }
    found
}

/// Notes with the chosen deployer tags prefixed (`@khantil @ronak note`).
pub fn tagged_notes(tags: &std::collections::BTreeSet<String>, notes: &str) -> String {
    let prefix = DEPLOYERS
        .iter()
        .filter(|d| tags.contains(**d))
        .map(|d| format!("@{}", d.to_lowercase()))
        .collect::<Vec<_>>()
        .join(" ");
    match (prefix.is_empty(), notes.trim().is_empty()) {
        (true, _) => notes.to_string(),
        (false, true) => prefix,
        (false, false) => format!("{prefix} {}", notes.trim()),
    }
}

/// Whether a deployment request should notify the deployer with `handle`.
/// Only the tagged deployers are notified; an untagged request notifies no one.
pub fn targets_deployer(row: &PendingRow, handle: &str) -> bool {
    let tags = tags_in(&row.additional_comments);
    tags.contains(&handle_key(handle))
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            url: String::new(),
            repos: vec![],
            workspace: None,
            environments: "Stage, Production, Uat".into(),
            sides: "Frontend, Backend".into(),
            count: 30,
            defaults: Default::default(),
            deployer_mode: false,
            notify_name: String::new(),
            deployer_handle: String::new(),
            dismissed: Default::default(),
            start_at_login: true,
        }
    }
}
impl Settings {
    /// The deployer name saved on the most repositories.
    pub fn saved_deployer(&self) -> Option<&str> {
        let mut counts = std::collections::BTreeMap::<&str, usize>::new();
        for [_, user, _] in self.defaults.values() {
            if !user.trim().is_empty() {
                *counts.entry(user.trim()).or_default() += 1;
            }
        }
        counts
            .into_iter()
            .max_by_key(|(_, count)| *count)
            .map(|(name, _)| name)
    }
    fn path() -> Result<PathBuf> {
        Ok(dirs::data_local_dir()
            .context("Missing app data directory")?
            .join("DeploymentLog/settings.json"))
    }
    pub fn load() -> Result<Self> {
        let p = Self::path()?;
        if !p.try_exists()? {
            return Ok(Self::default());
        }
        Ok(serde_json::from_slice(&fs::read(p)?)?)
    }
    pub fn save(&self) -> Result<()> {
        let p = Self::path()?;
        fs::create_dir_all(p.parent().unwrap())?;
        let tmp = p.with_extension("tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(tmp, p)?;
        Ok(())
    }
}
fn deployment_id(url: &str) -> Result<&str> {
    let id = url
        .trim_end_matches('/')
        .strip_prefix("https://script.google.com/macros/s/")
        .or_else(|| {
            url.trim_end_matches('/')
                .strip_prefix("https://script.googleusercontent.com/macros/s/")
        })
        .and_then(|s| s.strip_suffix("/exec"))
        .unwrap_or("");
    ensure!(
        !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)),
        "Use the Apps Script URL ending in /macros/s/…/exec"
    );
    Ok(id)
}
pub fn credential(url: &str) -> Result<keyring::Entry> {
    Ok(keyring::Entry::new("DeploymentLog", deployment_id(url)?)?)
}
pub fn call(url: &str, mut body: Value) -> Result<Value> {
    body["key"] = json!(
        credential(url)?
            .get_password()
            .context("Enter the team key in Connection and save it.")?
    );
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .timeout(Duration::from_secs(if body["action"] == "log" {
            60
        } else {
            15
        }))
        .redirect(reqwest::redirect::Policy::custom(|a| {
            if a.previous().len() < 6
                && matches!(
                    a.url().host_str(),
                    Some("script.googleusercontent.com" | "script.google.com")
                )
            {
                a.follow()
            } else {
                a.stop()
            }
        }))
        .build()?;
    let res = client
        .post(url)
        .header("Content-Type", "text/plain;charset=utf-8")
        .body(body.to_string())
        .send()
        .map_err(|e| e.without_url())?;
    ensure!(
        res.status().is_success(),
        "Apps Script returned HTTP {}. Check access.",
        res.status()
    );
    let v: Value = res
        .json()
        .context("Expected JSON. Check the web app URL and access settings.")?;
    if v["ok"] != true && !v["duplicate"].is_object() {
        bail!(
            "{}",
            v["error"].as_str().unwrap_or("Sheet rejected the request")
        )
    }
    Ok(v)
}
pub fn last(url: &str, project: &str, env: &str) -> Result<Value> {
    call(
        url,
        json!({"action":"lastCommit","project":project,"environment":env}),
    )
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct PendingRow {
    #[serde(default)]
    pub sheet: String,
    #[serde(default)]
    pub row: u32,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub environment: String,
    #[serde(default)]
    pub branch: String,
    #[serde(rename = "commitId", default)]
    pub commit_id: String,
    #[serde(rename = "deployerName", default)]
    pub deployer_name: String,
    #[serde(rename = "deployedStatus", default)]
    pub deployed_status: String,
    #[serde(rename = "checkStatus", default)]
    pub check_status: String,
    #[serde(rename = "deployerComments", default)]
    pub deployer_comments: String,
    #[serde(rename = "requestDate", default)]
    pub request_date: String,
    #[serde(rename = "toBeDeployedOn", default)]
    pub to_be_deployed_on: String,
    #[serde(rename = "additionalComments", default)]
    pub additional_comments: String,
}

pub fn normalized_name(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Whether `identity` is the person who logged `row`. A blank identity owns nothing.
pub fn requested_by(row: &PendingRow, identity: &str) -> bool {
    let identity = normalized_name(identity);
    !identity.is_empty() && normalized_name(&row.deployer_name) == identity
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusUpdate {
    pub deployed_status: String,
    pub check_status: String,
}

pub fn pending_payload() -> Value {
    json!({"action":"pending"})
}
pub fn mark_deployed_payload(row: &PendingRow, comment: &str) -> Value {
    let mut value = json!({
        "action": "markDeployed",
        "sheet": row.sheet,
        "row": row.row,
        "project": row.project,
        "commitId": row.commit_id
    });
    let comment = comment.trim();
    if !comment.is_empty() {
        value["comment"] = json!(comment);
    }
    value
}
pub fn mark_checked_payload(row: &PendingRow) -> Value {
    json!({
        "action": "markChecked",
        "sheet": row.sheet,
        "row": row.row,
        "project": row.project,
        "commitId": row.commit_id
    })
}
fn status_from(value: &Value) -> StatusUpdate {
    StatusUpdate {
        deployed_status: value["deployedStatus"]
            .as_str()
            .unwrap_or("ToDo")
            .to_string(),
        check_status: value["checkStatus"].as_str().unwrap_or("ToDo").to_string(),
    }
}
pub fn pending(url: &str) -> Result<Vec<PendingRow>> {
    let value = call(url, pending_payload())?;
    let rows = value.get("rows").cloned().unwrap_or_else(|| json!([]));
    let rows: Vec<PendingRow> =
        serde_json::from_value(rows).context("Unexpected pending deployment response.")?;
    Ok(rows)
}
pub fn mark_deployed(url: &str, row: &PendingRow, comment: &str) -> Result<StatusUpdate> {
    let value = call(url, mark_deployed_payload(row, comment))?;
    Ok(status_from(&value))
}
pub fn mark_checked(url: &str, row: &PendingRow) -> Result<StatusUpdate> {
    let value = call(url, mark_checked_payload(row))?;
    Ok(status_from(&value))
}
pub fn date(s: &str) -> Result<String> {
    let today = Local::now().date_naive();
    let d = match s.trim().to_lowercase().as_str() {
        "" => return Ok(String::new()),
        "today" => today,
        "tomorrow" => today.succ_opt().unwrap(),
        x => ["%Y-%m-%d", "%d-%m-%Y", "%d/%m/%Y", "%d.%m.%Y"]
            .iter()
            .find_map(|f| NaiveDate::parse_from_str(x, f).ok())
            .context("Use a valid date like 2026-12-31, today or tomorrow.")?,
    };
    Ok(d.to_string())
}
fn git(path: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let o = cmd
        .current_dir(path)
        .args(args)
        .output()
        .context("Cannot start Git. Check the folder and Git installation.")?;
    ensure!(
        o.status.success(),
        "{}",
        String::from_utf8_lossy(&o.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&o.stdout).trim_end().into())
}

/// A single line from a tracked .gitignore, resolved against the repository root.
struct IgnoreRule {
    base: String,
    pattern: String,
    negated: bool,
    dir_only: bool,
    anchored: bool,
    matcher: regex::Regex,
}

fn glob_matcher(glob: &str) -> Option<regex::Regex> {
    let mut out = String::from("^");
    let mut chars = glob.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' if chars.peek() == Some(&'*') => {
                chars.next();
                if chars.peek() == Some(&'/') {
                    chars.next();
                    out.push_str("(?:.*/)?");
                } else {
                    out.push_str(".*");
                }
            }
            '*' => out.push_str("[^/]*"),
            '?' => out.push_str("[^/]"),
            _ => out.push_str(&regex::escape(&c.to_string())),
        }
    }
    out.push('$');
    regex::Regex::new(&out).ok()
}

fn ignore_rules(base: &str, content: &str) -> Vec<IgnoreRule> {
    let mut rules = Vec::new();
    for raw in content.lines() {
        let mut text = raw.trim_end();
        if text.is_empty() {
            continue;
        }
        if let Some(rest) = text.strip_prefix("\\#") {
            text = rest;
        } else if text.starts_with('#') {
            continue;
        }
        let negated = text.starts_with('!') && !text.starts_with("\\!");
        if negated {
            text = &text[1..];
        } else if let Some(rest) = text.strip_prefix("\\!") {
            text = rest;
        }
        let dir_only = text.ends_with('/');
        let pattern = text.trim_matches('/');
        if pattern.is_empty() {
            continue;
        }
        let anchored = text.starts_with('/') || pattern.contains('/');
        let Some(matcher) = glob_matcher(pattern) else {
            continue;
        };
        rules.push(IgnoreRule {
            base: base.to_string(),
            pattern: pattern.to_string(),
            negated,
            dir_only,
            anchored,
            matcher,
        });
    }
    rules
}

fn rule_matches(rule: &IgnoreRule, path: &str, is_dir: bool) -> bool {
    if rule.dir_only && !is_dir {
        return false;
    }
    let rel = if rule.base.is_empty() {
        path
    } else {
        match path
            .strip_prefix(&rule.base)
            .and_then(|r| r.strip_prefix('/'))
        {
            Some(r) => r,
            None => return false,
        }
    };
    if rel.is_empty() {
        return false;
    }
    let text = if rule.anchored {
        rel
    } else {
        rel.rsplit('/').next().unwrap_or(rel)
    };
    rule.matcher.is_match(text)
}

fn is_ignored(rules: &[IgnoreRule], path: &str, is_dir: bool) -> bool {
    let mut ignored = false;
    for rule in rules {
        if rule_matches(rule, path, is_dir) {
            ignored = !rule.negated;
        }
    }
    ignored
}

/// A representative path for a pattern that names a dist or build directory.
fn output_candidate(rule: &IgnoreRule) -> Option<String> {
    let name: String = rule
        .pattern
        .rsplit('/')
        .next()?
        .chars()
        .filter(|c| *c != '*' && *c != '?')
        .collect();
    if name != "dist" && name != "build" {
        return None;
    }
    let mut segments = Vec::new();
    for segment in rule.pattern.split('/') {
        if segment.is_empty() || segment == "**" {
            continue;
        }
        segments.push(if segment.chars().any(|c| c == '*' || c == '?') {
            "x"
        } else {
            segment
        });
    }
    if segments.is_empty() {
        return None;
    }
    let path = segments.join("/");
    Some(if rule.base.is_empty() {
        path
    } else {
        format!("{}/{}", rule.base, path)
    })
}

/// A commit's tree never changes, so its ignore result can be memoized by root and hash.
static OUTPUT_CACHE: LazyLock<Mutex<HashMap<(PathBuf, String), bool>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn cached_outputs_ignored(root: &Path, commit: &str) -> Option<bool> {
    OUTPUT_CACHE
        .lock()
        .ok()?
        .get(&(root.to_path_buf(), commit.to_string()))
        .copied()
}

/// Whether the selected commit ignores a `dist` or `build` output directory.
/// Only tracked .gitignore files at that commit are read; the work tree and the
/// checked-out branch are never touched.
pub fn outputs_ignored(root: &Path, commit: &str) -> Result<bool> {
    if let Some(ignored) = cached_outputs_ignored(root, commit) {
        return Ok(ignored);
    }
    let ignored = scan_outputs_ignored(root, commit)?;
    if let Ok(mut cache) = OUTPUT_CACHE.lock() {
        cache.insert((root.to_path_buf(), commit.to_string()), ignored);
    }
    Ok(ignored)
}

fn scan_outputs_ignored(root: &Path, commit: &str) -> Result<bool> {
    let listing = git(root, &["ls-tree", "-r", "--name-only", "-z", commit])?;
    let tracked: Vec<&str> = listing.split('\0').filter(|p| !p.is_empty()).collect();
    let mut files: Vec<(usize, String)> = tracked
        .iter()
        .filter(|p| **p == ".gitignore" || p.ends_with("/.gitignore"))
        .map(|p| (p.matches('/').count(), p.to_string()))
        .collect();
    files.sort();
    let mut rules = Vec::new();
    for (_, file) in files {
        let Ok(content) = git(root, &["show", &format!("{commit}:{file}")]) else {
            continue;
        };
        let base = file.strip_suffix("/.gitignore").unwrap_or("");
        rules.extend(ignore_rules(base, &content));
    }
    if rules.is_empty() {
        return Ok(false);
    }
    let mut candidates = vec!["dist".to_string(), "build".to_string()];
    candidates.extend(rules.iter().filter_map(output_candidate));
    for path in candidates {
        let ignored =
            is_ignored(&rules, &path, true) || is_ignored(&rules, &format!("{path}/_"), false);
        if !ignored {
            continue;
        }
        // Tracked files are never ignored, even when a pattern names their folder.
        let prefix = format!("{path}/");
        if tracked.iter().any(|p| *p == path || p.starts_with(&prefix)) {
            continue;
        }
        return Ok(true);
    }
    Ok(false)
}
#[derive(Clone)]
pub struct Commit {
    pub hash: String,
    pub short: String,
    pub subject: String,
    pub meta: String,
}
pub fn branch_label(reference: &str) -> &str {
    reference
        .strip_prefix("refs/heads/")
        .or_else(|| reference.strip_prefix("refs/remotes/"))
        .unwrap_or("Detached HEAD")
}
pub struct Repo {
    pub reference: String,
    pub branches: Vec<String>,
    pub root: PathBuf,
    pub branch: String,
    pub user: String,
    pub commits: Vec<Commit>,
}
pub fn open(path: &Path, n: usize) -> Result<Repo> {
    open_branch(path, n, None)
}
pub fn open_branch(path: &Path, n: usize, selected: Option<&str>) -> Result<Repo> {
    // All five Git reads are independent and read-only. Starting them together
    // keeps project switching to one process-start latency instead of five.
    let requested = selected.unwrap_or("HEAD").to_string();
    let limit = format!("-n{}", n.clamp(5, 200));
    let (root, head, refs, user, log) = std::thread::scope(|scope| {
        let root = scope.spawn(|| git(path, &["rev-parse", "--show-toplevel"]));
        let head = scope.spawn(|| git(path, &["symbolic-ref", "--quiet", "HEAD"]));
        let refs = scope.spawn(|| {
            git(
                path,
                &[
                    "for-each-ref",
                    "--sort=refname",
                    "--format=%(refname)%09%(symref)",
                    "refs/heads/",
                    "refs/remotes/",
                ],
            )
        });
        let user = scope.spawn(|| git(path, &["config", "user.name"]));
        let log = scope.spawn(|| {
            git(
                path,
                &[
                    "log",
                    "--no-show-signature",
                    &limit,
                    "--format=%H%x1f%h%x1f%an · %ar%x1f%s",
                    &requested,
                    "--",
                ],
            )
        });
        let join = |r: std::thread::Result<Result<String>>| match r {
            Ok(v) => v,
            Err(_) => Err(anyhow::anyhow!("Git command failed.")),
        };
        (
            join(root.join()),
            head.join().ok().and_then(|r| r.ok()),
            join(refs.join()),
            user.join().ok().and_then(|r| r.ok()),
            join(log.join()),
        )
    });
    let root = PathBuf::from(root?);
    let head = head.unwrap_or_else(|| "HEAD".into());
    let mut branches: Vec<String> = refs?
        .lines()
        .filter_map(|line| {
            let (reference, sym) = line.split_once('\t').unwrap_or((line, ""));
            (sym.is_empty() && !reference.is_empty()).then(|| reference.to_owned())
        })
        .collect();
    if head != "HEAD" && !branches.contains(&head) {
        ensure!(
            selected.is_some() || !branches.is_empty(),
            "This repository has no commits yet. Create or fetch a commit, then reopen it."
        );
        ensure!(
            selected.is_some(),
            "The checked-out branch has no commits. Check out a branch with history first."
        );
    }
    branches.retain(|r| r != &head);
    branches.insert(0, head.clone());
    let reference = selected.unwrap_or(&head).to_string();
    ensure!(
        branches.contains(&reference),
        "Branch no longer exists. Reopen the repository to reload its branches."
    );
    let branch = if reference == "HEAD" {
        String::new()
    } else {
        branch_label(&reference).to_string()
    };
    let user = user.unwrap_or_default();
    let log = log?;
    let commits: Vec<_> = log
        .lines()
        .filter_map(|l| {
            let mut f = l.splitn(4, '\x1f');
            Some(Commit {
                hash: f.next()?.into(),
                short: f.next()?.into(),
                meta: f.next()?.into(),
                subject: f.next()?.into(),
            })
        })
        .collect();
    ensure!(!commits.is_empty(), "No commits found.");
    Ok(Repo {
        reference,
        branches,
        root,
        branch,
        user,
        commits,
    })
}
/// Revalidate a frozen selection immediately before review and before each write.
pub fn validate_selection(root: &Path, reference: &str, c: &Commit) -> Result<()> {
    let tip = git(
        root,
        &["rev-parse", "--verify", &format!("{reference}^{{commit}}")],
    )
    .map_err(|_| {
        anyhow::anyhow!("Branch unavailable. Reopen the repository and select a branch.")
    })?;
    if reference == "HEAD" {
        ensure!(
            git(root, &["symbolic-ref", "--quiet", "HEAD"]).is_err(),
            "HEAD is now on a branch. Reopen the repository."
        );
    }
    ensure!(
        git(root, &["merge-base", "--is-ancestor", &c.hash, &tip]).is_ok(),
        "The selected commit is no longer on this branch. Refresh and choose a commit."
    );
    ensure!(
        git(
            root,
            &["rev-parse", "--verify", &format!("{}^{{commit}}", c.short)]
        )
        .is_ok_and(|id| id == c.hash),
        "The short commit ID is ambiguous. Refresh and select the commit again."
    );
    Ok(())
}
pub struct Review {
    pub warning: String,
    pub hint: String,
    pub install: String,
    pub record: Value,
    pub duplicate: Option<String>,
}
pub fn review(root: PathBuf, c: Commit, url: String, record: Value) -> Result<Review> {
    let warning = match git(&root, &["branch", "-r", "--contains", &c.hash]) {
        Ok(s) if !s.is_empty() => String::new(),
        Ok(_) => "No local remote-tracking branch contains this commit. It may be unpushed.".into(),
        Err(_) => "Could not verify push status.".into(),
    };
    let (install, hint) = if url.is_empty() {
        let (install, hint) = suggestion(&root, &c, "");
        (
            install,
            format!("Local preview · Set up Connection to log. {hint}"),
        )
    } else {
        let v = last(
            &url,
            record["project"].as_str().unwrap_or_default(),
            record["environment"].as_str().unwrap_or_default(),
        )?;
        suggestion(&root, &c, v["commitId"].as_str().unwrap_or("").trim())
    };
    Ok(Review {
        warning,
        hint,
        install: install.into(),
        record,
        duplicate: None,
    })
}
impl Review {
    pub fn submission(&mut self) -> Result<Value> {
        ensure!(
            !self.install.is_empty(),
            "Select whether to install packages."
        );
        ensure!(
            self.record["requestDate"] == date("today")?,
            "The date changed since review. Choose Edit and review again."
        );
        let mut record = self.record.clone();
        record["packageInstall"] = json!(self.install);
        Ok(log_payload(record, self.duplicate.take().is_some()))
    }
}
pub fn log_payload(record: Value, force: bool) -> Value {
    json!({"action":"log","record":record,"force":force})
}
fn dependency_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    const MANIFESTS: &[&str] = &[
        "package.json",
        "requirements.txt",
        "pipfile",
        "pyproject.toml",
        "composer.json",
        "gemfile",
        "pom.xml",
        "build.gradle",
        "go.mod",
        "go.sum",
        "cargo.toml",
    ];
    MANIFESTS.contains(&name.as_str())
        || name.ends_with(".lock")
        || name.ends_with(".lockb")
        || name.ends_with("lock.json")
        || name.ends_with("lock.yaml")
        || name.ends_with("lock.yml")
        || name.ends_with("lock.toml")
        || name.ends_with("lockfile")
        || matches!(
            name.as_str(),
            "npm-shrinkwrap.json" | "shrinkwrap.yaml" | "shrinkwrap.yml"
        )
}

fn suggestion(root: &Path, c: &Commit, prev: &str) -> (&'static str, String) {
    let since = (4..=64).contains(&prev.len())
        && prev.bytes().all(|b| b.is_ascii_hexdigit())
        && !c.hash.starts_with(prev)
        && git(&root, &["cat-file", "-e", &format!("{prev}^{{commit}}")]).is_ok();
    let diff = if since {
        git(&root, &["diff", "--name-only", "-z", prev, &c.hash, "--"])
    } else if let Ok(parent) = git(root, &["rev-parse", "--verify", &format!("{}^1", c.hash)]) {
        git(root, &["diff", "--name-only", "-z", &parent, &c.hash, "--"])
    } else {
        git(
            root,
            &[
                "diff-tree",
                "--root",
                "--no-commit-id",
                "-r",
                "--name-only",
                "-z",
                &c.hash,
            ],
        )
    };
    let (install, hint) = match diff {
        Ok(s) => {
            let files: Vec<_> = s
                .split('\0')
                .filter(|path| dependency_file(path))
                .take(3)
                .collect();
            let scope = if since {
                format!("Since {prev}")
            } else {
                "Selected commit only".into()
            };
            if files.is_empty() {
                ("No", format!("{scope} · No dependency files changed"))
            } else {
                ("Yes", format!("{scope} · Changed {}", files.join(", ")))
            }
        }
        Err(_) => ("", "Dependency check unavailable. Choose manually.".into()),
    };
    (install, hint)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dates() {
        assert_eq!(date("29/02/2024").unwrap(), "2024-02-29");
        assert_eq!(date("  ").unwrap(), "");
        assert!(date("2025-02-29").is_err());
        assert!(date("tomorrow").unwrap() > date("Today").unwrap());
    }
    #[test]
    fn endpoint() {
        assert!(deployment_id("https://script.google.com/macros/s/test-id/exec").is_ok());
        assert!(
            deployment_id("https://script.google.com.example.org/macros/s/test-id/exec").is_err()
        );
        assert!(deployment_id("https://script.google.com/macros/s/test-id/exec?x=y").is_err());
    }
    #[test]
    fn logging_contract() {
        let record = json!({"commitId":"abc1234","packageInstall":"Yes"});
        let body = log_payload(record.clone(), false);
        assert_eq!(body, json!({"action":"log","force":false,"record":record}));
        assert_eq!(log_payload(record, true)["force"], true);
    }
    #[test]
    fn deployer_tags_target_notifications() {
        let tags: std::collections::BTreeSet<String> =
            ["Khantil".to_string(), "Yash".to_string()].into();
        assert_eq!(tagged_notes(&tags, "ship it"), "@khantil @yash ship it");
        assert_eq!(tagged_notes(&tags, ""), "@khantil @yash");
        assert_eq!(tagged_notes(&Default::default(), "plain"), "plain");
        assert_eq!(tags_in("@Khantil, @bob please @yash"), ["khantil", "yash"]);
        let row = |notes: &str| PendingRow {
            additional_comments: notes.into(),
            ..Default::default()
        };
        assert!(!targets_deployer(&row("no tags"), "ronak"));
        assert!(targets_deployer(&row("@khantil go"), "@Khantil"));
        assert!(!targets_deployer(&row("@khantil go"), "ronak"));
        assert!(!targets_deployer(&row("@khantil go"), ""));
    }
    #[test]
    fn notification_contract() {
        assert_eq!(pending_payload(), json!({"action": "pending"}));
        let mine = PendingRow {
            deployer_name: "Asha  Rao".into(),
            ..Default::default()
        };
        assert!(requested_by(&mine, " asha rao "));
        assert!(!requested_by(&mine, "ronak"));
        assert!(!requested_by(&PendingRow::default(), ""));
        let mut cfg = Settings::default();
        assert_eq!(cfg.saved_deployer(), None);
        for (repo, user) in [
            ("a", "Ravi"),
            ("b", "Asha Rao"),
            ("c", "Asha Rao"),
            ("d", ""),
        ] {
            cfg.defaults
                .insert(repo.into(), ["p".into(), user.into(), "Frontend".into()]);
        }
        assert_eq!(cfg.saved_deployer(), Some("Asha Rao"));
        let row: PendingRow = serde_json::from_value(json!({
            "sheet": "Dec'26",
            "row": 2,
            "project": "Web",
            "branch": "main",
            "commitId": "abc1234",
            "deployerName": "Mihir Gala",
            "deployerComments": "QA checked",
            "requestDate": "2026-12-18",
            "toBeDeployedOn": "2026-12-19",
            "deployedStatus": "Done",
            "checkStatus": "ToDo"
        }))
        .unwrap();
        assert_eq!(row.sheet, "Dec'26");
        assert_eq!(row.row, 2);
        assert_eq!(row.commit_id, "abc1234");
        assert_eq!(row.deployer_name, "Mihir Gala");
        assert_eq!(row.deployer_comments, "QA checked");
        assert_eq!(row.deployed_status, "Done");
        assert_eq!(row.check_status, "ToDo");
        assert_eq!(
            mark_deployed_payload(&row, "  "),
            json!({
                "action": "markDeployed",
                "sheet": "Dec'26",
                "row": 2,
                "project": "Web",
                "commitId": "abc1234"
            })
        );
        assert_eq!(
            mark_deployed_payload(&row, " Rolled out ")["comment"],
            "Rolled out"
        );
        assert_eq!(mark_checked_payload(&row)["action"], "markChecked");
        assert_eq!(
            status_from(&json!({"deployedStatus": "Done", "checkStatus": "ToDo"})),
            StatusUpdate {
                deployed_status: "Done".into(),
                check_status: "ToDo".into()
            }
        );
        assert_eq!(
            status_from(&json!({})),
            StatusUpdate {
                deployed_status: "ToDo".into(),
                check_status: "ToDo".into()
            }
        );
    }
    #[test]
    fn settings_default_new_fields_and_keep_dismissed() -> Result<()> {
        let old: Settings = serde_json::from_value(json!({
            "url": "https://script.google.com/macros/s/test-id/exec",
            "count": 12
        }))?;
        assert_eq!(old.count, 12);
        assert!(!old.deployer_mode);
        assert!(old.notify_name.is_empty());
        assert!(old.dismissed.is_empty());
        assert!(old.start_at_login);
        let saved = json!({
            "deployer_mode": true,
            "notify_name": "Mihir Gala",
            "dismissed": ["deploy:Dec'26:2:abc1234", "check:Dec'26:2:abc1234"]
        });
        let restored: Settings = serde_json::from_value(saved)?;
        assert!(restored.deployer_mode);
        assert_eq!(restored.notify_name, "Mihir Gala");
        assert!(restored.dismissed.contains("deploy:Dec'26:2:abc1234"));
        assert!(restored.dismissed.contains("check:Dec'26:2:abc1234"));
        let round_trip: Settings = serde_json::from_slice(&serde_json::to_vec_pretty(&restored)?)?;
        assert_eq!(round_trip.dismissed, restored.dismissed);
        Ok(())
    }
    #[test]
    fn git_workflow() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let nested = dir.join("sub dir");
        fs::create_dir(&nested)?;
        git(dir, &["init", "-q", "-b", "main"])?;
        for name in ["first", "Cargo.lock", "last"] {
            fs::write(nested.join(name), "test")?;
            git(dir, &["add", "."])?;
            git(
                dir,
                &[
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.org",
                    "-c",
                    "commit.gpgSign=false",
                    "commit",
                    "-qm",
                    name,
                ],
            )?;
        }
        let r = open(&nested, 30)?;
        assert_eq!(r.branch, "main");
        assert_eq!(r.commits.len(), 3);
        let c = &r.commits[0];
        assert_eq!(c.subject, "last");
        assert_eq!(suggestion(dir, c, &r.commits[2].short).0, "Yes");
        assert_eq!(suggestion(dir, c, "--help").0, "No");
        assert_eq!(suggestion(dir, c, &c.short).0, "No");
        let preview = || review(r.root.clone(), c.clone(), String::new(), json!({}));
        assert!(!preview()?.warning.is_empty());
        git(dir, &["update-ref", "refs/remotes/origin/main", "HEAD"])?;
        assert!(preview()?.warning.is_empty());
        git(dir, &["checkout", "--detach", "-q"])?;
        assert!(open(dir, 30)?.branch.is_empty());
        Ok(())
    }
    #[test]
    fn lockfile_and_manifest_suggestions() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"])?;
        let write = |name: &str, body: &str| -> Result<()> {
            let path = dir.join(name);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(path, body)?;
            Ok(())
        };
        let commit = |message: &str| -> Result<()> {
            git(dir, &["add", "."])?;
            git(
                dir,
                &[
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.org",
                    "-c",
                    "commit.gpgSign=false",
                    "commit",
                    "-qm",
                    message,
                ],
            )?;
            Ok(())
        };
        write("README.md", "base")?;
        commit("base")?;
        for name in [
            "frontend/package.json",
            "apps/web/pnpm-lock.yaml",
            "tools/cli/package-lock.json",
            "packages/ui/yarn.lock",
            "mobile/bun.lockb",
            "mobile2/bun.lock",
            "server/Cargo.lock",
            "services/api/poetry.lock",
            "scripts/custom-deps.lock",
            "npm-shrinkwrap.json",
            "nested/sub/requirements.txt",
            "nested/sub/Gemfile.lock",
        ] {
            write(name, "changed")?;
            commit(name)?;
            let r = open(dir, 30)?;
            assert_eq!(
                suggestion(dir, &r.commits[0], "--help").0,
                "Yes",
                "expected install suggestion for {name}"
            );
        }
        for name in [
            "docs/clock.md",
            "src/block.rs",
            "apps/web/styles.css",
            "README.md",
        ] {
            write(name, "unrelated change")?;
            commit(name)?;
            let r = open(dir, 30)?;
            assert_eq!(
                suggestion(dir, &r.commits[0], "--help").0,
                "No",
                "expected no install suggestion for {name}"
            );
        }
        Ok(())
    }
    fn ignore_case(root_ignore: &str, extra: &[(&str, &str)]) -> Result<bool> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"])?;
        fs::write(dir.join(".gitignore"), root_ignore)?;
        fs::write(dir.join("README.md"), "readme")?;
        for (name, body) in extra {
            let path = dir.join(name);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, body)?;
        }
        git(dir, &["add", "."])?;
        git(
            dir,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.org",
                "-c",
                "commit.gpgSign=false",
                "commit",
                "-qm",
                "init",
            ],
        )?;
        let head = git(dir, &["rev-parse", "HEAD"])?;
        let direct = outputs_ignored(dir, &head)?;
        assert_eq!(direct, outputs_ignored(dir, &head)?);
        assert_eq!(cached_outputs_ignored(dir, &head), Some(direct));
        let _ = open(dir, 30)?;
        Ok(direct)
    }
    #[test]
    fn gitignored_outputs() -> Result<()> {
        for ignore in [
            "dist/\n",
            "build/\n",
            "/dist/\n",
            "dist\n",
            "dist/**\n",
            "build/*\n",
            "**/dist/\n",
            "frontend/dist/\n",
            "dist/\n!dist/keep.txt\n",
            "node_modules/\nbuild/\n.env\n",
        ] {
            assert!(
                ignore_case(ignore, &[])?,
                "{ignore:?} should count as ignored"
            );
        }
        for ignore in [
            "",
            "node_modules/\n.env\n",
            "dist/\n!dist/\n",
            "!dist/\n",
            "# dist/\n",
            "dist-archive/\n",
            "dist/*\n!dist/_\n",
        ] {
            assert!(!ignore_case(ignore, &[])?, "{ignore:?} should not count");
        }
        assert!(ignore_case("", &[("frontend/.gitignore", "dist/\n")])?);
        assert!(ignore_case("", &[("services/api/.gitignore", "build/\n")])?);
        assert!(!ignore_case("", &[("frontend/.gitignore", "# dist/\n")])?);
        Ok(())
    }
    #[test]
    fn gitignore_is_taken_from_the_selected_commit() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"])?;
        fs::write(dir.join("README.md"), "first")?;
        git(dir, &["add", "."])?;
        git(
            dir,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.org",
                "-c",
                "commit.gpgSign=false",
                "commit",
                "-qm",
                "first",
            ],
        )?;
        let first = git(dir, &["rev-parse", "HEAD"])?;
        assert!(!outputs_ignored(dir, &first)?);
        fs::write(dir.join(".gitignore"), "dist/\n")?;
        git(dir, &["add", ".gitignore"])?;
        git(
            dir,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.org",
                "-c",
                "commit.gpgSign=false",
                "commit",
                "-qm",
                "ignore dist",
            ],
        )?;
        let second = git(dir, &["rev-parse", "HEAD"])?;
        assert!(outputs_ignored(dir, &second)?);
        assert!(!outputs_ignored(dir, &first)?);
        let _ = open(dir, 30)?;
        Ok(())
    }
    #[test]
    fn tracked_outputs_are_not_treated_as_gitignored() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"])?;
        let commit = |message: &str| -> Result<String> {
            git(
                dir,
                &[
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.org",
                    "-c",
                    "commit.gpgSign=false",
                    "commit",
                    "-qm",
                    message,
                ],
            )?;
            git(dir, &["rev-parse", "HEAD"])
        };
        fs::write(dir.join(".gitignore"), "dist/\n")?;
        fs::write(dir.join("README.md"), "readme")?;
        git(dir, &["add", "."])?;
        let ignored = commit("ignore dist")?;
        assert!(outputs_ignored(dir, &ignored)?);
        fs::create_dir_all(dir.join("dist"))?;
        fs::write(dir.join("dist/app.js"), "committed output")?;
        git(dir, &["add", "-f", "dist/app.js"])?;
        let tracked = commit("keep dist in git")?;
        assert!(!outputs_ignored(dir, &tracked)?);
        fs::write(dir.join(".gitignore"), "build/\n")?;
        git(dir, &["add", ".gitignore"])?;
        let build_ignored = commit("ignore build")?;
        assert!(outputs_ignored(dir, &build_ignored)?);
        fs::create_dir_all(dir.join("build"))?;
        fs::write(dir.join("build/out.js"), "committed build output")?;
        git(dir, &["add", "-f", "build/out.js"])?;
        let build_tracked = commit("keep build in git")?;
        assert!(!outputs_ignored(dir, &build_tracked)?);
        Ok(())
    }
}

pub enum Selection {
    Repository(Repo),
    Workspace(PathBuf, Vec<PathBuf>),
}

pub fn discover(path: &Path, n: usize) -> Result<Selection> {
    ensure!(
        path.is_dir(),
        "Folder unavailable. Check the path and try again."
    );
    if path.ancestors().any(|p| p.join(".git").exists()) {
        return Ok(Selection::Repository(open(path, n)?));
    }
    let mut found = Vec::new();
    let mut queue = std::collections::VecDeque::from([(path.to_path_buf(), 0)]);
    let mut visited = 0;
    while let Some((dir, depth)) = queue.pop_front() {
        visited += 1;
        if visited > 4000 {
            break;
        }
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if depth == 0 => return Err(e.into()),
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if name.starts_with('.')
                || matches!(
                    name.as_str(),
                    "node_modules"
                        | "target"
                        | "vendor"
                        | "dist"
                        | "build"
                        | "out"
                        | "coverage"
                        | "__pycache__"
                        | "graphify-out"
                        | "venv"
                )
            {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    continue;
                }
            }
            if !meta.is_dir() || meta.is_symlink() {
                continue;
            }
            let child = entry.path();
            if child.join(".git").exists() {
                found.push(child)
            } else if depth < 3 && queue.len() + visited < 4000 {
                queue.push_back((child, depth + 1))
            }
        }
    }
    ensure!(
        !found.is_empty(),
        "No repositories found within four levels. Choose a folder closer to the repository."
    );
    found.sort_by_cached_key(|p| p.to_string_lossy().to_lowercase());
    Ok(Selection::Workspace(path.to_owned(), found))
}

#[cfg(test)]
mod discovery_tests {
    use super::*;
    #[test]
    fn workspace_and_worktrees() -> Result<()> {
        let folder = tempfile::tempdir()?;
        for name in [
            "team/service/.git",
            "web/.git",
            "web/nested/.git",
            "node_modules/library/.git",
            "target/cache/.git",
        ] {
            fs::create_dir_all(folder.path().join(name))?;
        }
        fs::create_dir(folder.path().join("checkout"))?;
        fs::write(folder.path().join("checkout/.git"), "gitdir: elsewhere")?;
        let Selection::Workspace(_, list) = discover(folder.path(), 30)? else {
            panic!()
        };
        assert_eq!(
            list,
            ["checkout", "team/service", "web"].map(|p| folder.path().join(p))
        );
        Ok(())
    }
    #[test]
    fn empty_folder() {
        let temp = tempfile::tempdir().unwrap();
        assert!(discover(temp.path(), 30).is_err())
    }
}

#[test]
fn branch_history_is_scoped() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let dir = folder.path();
    git(dir, &["init", "-q", "-b", "main"])?;
    let commit = |message: &str| {
        git(
            dir,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.org",
                "-c",
                "commit.gpgSign=false",
                "commit",
                "--allow-empty",
                "-qm",
                message,
            ],
        )
    };
    commit("base")?;
    git(dir, &["checkout", "-qb", "feature/sidebar"])?;
    commit("feature change")?;
    git(
        dir,
        &["update-ref", "refs/remotes/origin/feature/sidebar", "HEAD"],
    )?;
    git(
        dir,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/feature/sidebar",
        ],
    )?;
    git(dir, &["checkout", "-q", "main"])?;
    commit("main change")?;
    let main = open(dir, 30)?;
    assert_eq!(main.branches.len(), 3);
    assert_eq!(main.commits[0].subject, "main change");
    for b in [
        "refs/heads/feature/sidebar",
        "refs/remotes/origin/feature/sidebar",
    ] {
        let feature = open_branch(dir, 30, Some(b))?;
        assert_eq!(
            feature
                .commits
                .iter()
                .map(|c| c.subject.as_str())
                .collect::<Vec<_>>(),
            ["feature change", "base"]
        );
        assert_eq!(git(dir, &["branch", "--show-current"])?, "main");
    }
    assert!(open_branch(dir, 30, Some("refs/heads/gone")).is_err());
    let feature = open_branch(dir, 30, Some("refs/heads/feature/sidebar"))?;
    validate_selection(dir, &feature.reference, &feature.commits[0])?;
    git(dir, &["update-ref", &feature.reference, "HEAD"])?;
    assert!(validate_selection(dir, &feature.reference, &feature.commits[0]).is_err());
    validate_selection(dir, &feature.reference, &feature.commits[1])?;
    git(dir, &["update-ref", "-d", &feature.reference])?;
    assert!(validate_selection(dir, &feature.reference, &feature.commits[1]).is_err());
    Ok(())
}

#[test]
fn duplicate_force_is_single_use() -> Result<()> {
    let mut r = Review {
        warning: String::new(),
        hint: String::new(),
        install: "No".into(),
        record: json!({"requestDate":date("today")?}),
        duplicate: Some("Already logged".into()),
    };
    assert_eq!(r.submission()?["force"], true);
    assert_eq!(r.submission()?["force"], false);
    r.record["requestDate"] = json!("2001-02-03");
    assert!(r.submission().is_err());
    Ok(())
}
#[test]
fn empty_repo_has_clear_error() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    git(tmp.path(), &["init", "-q"])?;
    assert!(
        open(tmp.path(), 30)
            .err()
            .unwrap()
            .to_string()
            .contains("no commits")
    );
    Ok(())
}
