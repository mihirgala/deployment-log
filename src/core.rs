use anyhow::{Context, Result, bail, ensure};
use chrono::{Local, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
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
        }
    }
}
impl Settings {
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
pub fn credential(url: &str) -> Result<keyring::Entry> {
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
    Ok(keyring::Entry::new("DeploymentLog", id)?)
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
    let root = PathBuf::from(git(path, &["rev-parse", "--show-toplevel"])?);
    let head = git(&root, &["symbolic-ref", "--quiet", "HEAD"]).unwrap_or_else(|_| "HEAD".into());
    let mut branches: Vec<String> = git(
        &root,
        &[
            "for-each-ref",
            "--sort=refname",
            "--format=%(refname)%09%(symref)",
            "refs/heads/",
            "refs/remotes/",
        ],
    )?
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
    let user = git(&root, &["config", "user.name"]).unwrap_or_default();
    let log = git(
        &root,
        &[
            "log",
            "--no-show-signature",
            &format!("-n{}", n.clamp(5, 200)),
            "--format=%H%x1f%h%x1f%an · %ar%x1f%s",
            &reference,
            "--",
        ],
    )?;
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
            const MANIFESTS: &[&str] = &[
                "package.json",
                "package-lock.json",
                "yarn.lock",
                "pnpm-lock.yaml",
                "bun.lockb",
                "bun.lock",
                "requirements.txt",
                "Pipfile",
                "Pipfile.lock",
                "poetry.lock",
                "pyproject.toml",
                "composer.json",
                "composer.lock",
                "Gemfile",
                "Gemfile.lock",
                "pom.xml",
                "build.gradle",
                "go.mod",
                "go.sum",
                "Cargo.toml",
                "Cargo.lock",
            ];
            let files: Vec<_> = s
                .split('\0')
                .filter(|path| MANIFESTS.contains(&path.rsplit('/').next().unwrap_or_default()))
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
        assert!(credential("https://script.google.com/macros/s/test-id/exec").is_ok());
        assert!(credential("https://script.google.com.example.org/macros/s/test-id/exec").is_err());
        assert!(credential("https://script.google.com/macros/s/test-id/exec?x=y").is_err());
    }
    #[test]
    fn logging_contract() {
        let record = json!({"commitId":"abc1234","packageInstall":"Yes"});
        let body = log_payload(record.clone(), false);
        assert_eq!(body, json!({"action":"log","force":false,"record":record}));
        assert_eq!(log_payload(record, true)["force"], true);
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
