//! Local MCP server (`deployment-log --mcp`): newline-delimited JSON-RPC over
//! stdio. It records deployment requests with the same settings, team key and
//! review rules as the window. Settings are only read, never written.

use crate::core::*;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::{BufRead, Write},
    path::Path,
};

const PROTOCOL: &str = "2025-06-18";

pub fn serve() -> Result<()> {
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str(&line) {
            Ok::<Value, _>(message) => {
                if message["method"] == "initialize" {
                    // Only informs the app's MCP page; never fail the session over it.
                    let _ = remember(&message["params"]["clientInfo"]);
                }
                handle(&message, Settings::load)
            }
            Err(_) => Some(failure(Value::Null, -32700, "Parse error")),
        };
        if let Some(reply) = reply {
            writeln!(out, "{reply}")?;
            out.flush()?;
        }
    }
    Ok(())
}

fn clients_path() -> Result<std::path::PathBuf> {
    Ok(dirs::data_local_dir()
        .context("Missing app data directory")?
        .join("DeploymentLog/mcp-clients.json"))
}

fn load_clients(path: &Path) -> std::collections::BTreeMap<String, String> {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn remember(client: &Value) -> Result<()> {
    let name = client["name"].as_str().context("Unnamed client")?;
    let path = clients_path()?;
    let mut seen = load_clients(&path);
    seen.insert(
        name.to_string(),
        chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
    );
    std::fs::create_dir_all(path.parent().context("No folder")?)?;
    std::fs::write(path, serde_json::to_vec_pretty(&seen)?)?;
    Ok(())
}

/// Agents that have started the server, as `(client name, last start)`, newest first.
pub fn recent_clients() -> Vec<(String, String)> {
    let Ok(path) = clients_path() else {
        return vec![];
    };
    let mut seen: Vec<_> = load_clients(&path).into_iter().collect();
    seen.sort_by(|a, b| b.1.cmp(&a.1));
    seen.truncate(6);
    seen
}

fn failure(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

/// Notifications and responses (no id or no method) get no reply.
fn handle(message: &Value, settings: impl Fn() -> Result<Settings>) -> Option<Value> {
    let id = message.get("id")?.clone();
    let method = message["method"].as_str()?;
    let params = &message["params"];
    let result = match method {
        "initialize" => json!({
            "protocolVersion": params["protocolVersion"].as_str().unwrap_or(PROTOCOL),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "deployment-log", "version": crate::update::VERSION},
            "instructions": "Records deployment requests in the team's Google Sheet; it never builds, pushes or deploys. Call preview_deployment first, and call log_deployment only when the user asked for the request to be logged.",
        }),
        "ping" => json!({}),
        "tools/list" => json!({"tools": tools()}),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            let args = &params["arguments"];
            let outcome = settings().and_then(|cfg| call_tool(&cfg, name, args));
            let (text, is_error) = match outcome {
                Ok(v) => (format!("{v:#}"), false),
                Err(e) => (format!("{e:#}"), true),
            };
            json!({"content":[{"type":"text","text":text}],"isError":is_error})
        }
        _ => return Some(failure(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

fn tools() -> Value {
    let repo = json!({"type":"string","description":"Absolute path of the Git repository (or a folder inside it)."});
    let branch = json!({"type":"string","description":"Local or remote-tracking branch, e.g. main or origin/main. Defaults to the checked-out branch."});
    let record = json!({
        "repo": repo,
        "branch": branch,
        "commit": {"type":"string","description":"Hash (7+ characters) of the commit to deploy. Defaults to the branch tip in preview_deployment."},
        "environment": {"type":"string","description":"One of the environments from repository_info."},
        "side": {"type":"string","description":"Application side, one of the sides from repository_info."},
        "deployers": {"type":"array","items":{"type":"string","enum": DEPLOYERS},"description":"Who to notify. At least one, unless notes already contain an @name."},
        "notes": {"type":"string"},
        "deploy_on": {"type":"string","description":"YYYY-MM-DD, today or tomorrow. Defaults to today; an empty string means on priority."},
        "project": {"type":"string","description":"Project name as in the sheet. Defaults to the saved or folder name."},
        "deployer_name": {"type":"string","description":"Name of the person requesting. Defaults to the saved or Git user name."},
        "build_on_server": {"type":"string","enum":["Yes","No"],"description":"Defaults from the commit's .gitignore."},
        "install_packages": {"type":"string","enum":["Yes","No"],"description":"Defaults from the dependency files changed."}
    });
    let mut log = record.clone();
    log["allow_unpushed"] = json!({"type":"boolean","description":"Log even though the commit may not be pushed. Only with the user's agreement."});
    log["force_duplicate"] = json!({"type":"boolean","description":"Add a second row for an already logged commit. Only with the user's agreement."});
    json!([
        {
            "name": "repository_info",
            "description": "Project name, branches, recent commits and the allowed environments and sides for a repository.",
            "inputSchema": {"type":"object","properties":{"repo":repo,"branch":branch},"required":["repo"]},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "preview_deployment",
            "description": "Build the deployment record and check it against the sheet without writing anything.",
            "inputSchema": {"type":"object","properties":record,"required":["repo","environment","side"]},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "log_deployment",
            "description": "Write a deployment request to the team's Google Sheet and notify the tagged deployers. After a timeout, check pending_requests before retrying.",
            "inputSchema": {"type":"object","properties":log,"required":["repo","commit","environment","side"]},
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "openWorldHint": true}
        },
        {
            "name": "pending_requests",
            "description": "Requests from this and last month that are not yet both deployed and checked.",
            "inputSchema": {"type":"object","properties":{}},
            "annotations": {"readOnlyHint": true}
        }
    ])
}

fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args[key].as_str().map(str::trim).filter(|v| !v.is_empty())
}

/// The configured option matching `args[key]`, ignoring case.
fn option(args: &Value, key: &str, list: &str) -> Result<String> {
    let value = text(args, key).with_context(|| format!("{key} is required: {list}"))?;
    list.split(',')
        .map(str::trim)
        .find(|o| o.eq_ignore_ascii_case(value))
        .map(str::to_string)
        .with_context(|| format!("{key} must be one of: {list}"))
}

fn open_repo(args: &Value) -> Result<Repo> {
    let path = Path::new(text(args, "repo").context("repo is required.")?);
    ensure!(path.is_absolute(), "repo must be an absolute path.");
    let repo = open(path, 200)?;
    let Some(branch) = text(args, "branch") else {
        return Ok(repo);
    };
    let reference = repo
        .branches
        .iter()
        .find(|r| *r == branch || branch_label(r) == branch)
        .with_context(|| format!("No branch named {branch}."))?
        .clone();
    open_branch(path, 200, Some(&reference))
}

/// The saved project, deployer and side for a repository, else its defaults.
fn identity(cfg: &Settings, repo: &Repo) -> (String, String) {
    match cfg.defaults.get(&repo.root) {
        Some([project, user, _]) => (project.clone(), user.clone()),
        None => (
            repo.root
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            repo.user.clone(),
        ),
    }
}

struct Prepared {
    repo: Repo,
    commit: Commit,
    review: Review,
}

fn prepare(cfg: &Settings, args: &Value) -> Result<Prepared> {
    let repo = open_repo(args)?;
    let commit = match text(args, "commit") {
        Some(hash) => {
            let hash = hash.to_lowercase();
            ensure!(hash.len() >= 7, "commit needs at least 7 characters.");
            repo.commits
                .iter()
                .find(|c| c.hash.starts_with(&hash))
                .context("That commit is not in the last 200 commits of this branch.")?
        }
        None => &repo.commits[0],
    }
    .clone();
    let (project, user) = identity(cfg, &repo);
    let project = text(args, "project").map_or(project, str::to_string);
    let user = text(args, "deployer_name").map_or(user, str::to_string);
    let branch = if repo.branch.is_empty() {
        text(args, "branch").unwrap_or_default().to_string()
    } else {
        repo.branch.clone()
    };
    ensure!(
        !project.is_empty() && !branch.is_empty() && !user.is_empty(),
        "project, branch and deployer_name are required (HEAD may be detached)."
    );
    let mut tags = BTreeSet::new();
    for value in args["deployers"].as_array().into_iter().flatten() {
        let name = value.as_str().unwrap_or_default().trim_start_matches('@');
        let known = DEPLOYERS
            .iter()
            .find(|d| d.eq_ignore_ascii_case(name))
            .with_context(|| format!("Unknown deployer: {value}"))?;
        tags.insert(known.to_string());
    }
    let notes = tagged_notes(&tags, text(args, "notes").unwrap_or_default());
    ensure!(
        !tags_in(&notes).is_empty(),
        "Tag at least one deployer: {}.",
        DEPLOYERS.join(", ")
    );
    let build = match text(args, "build_on_server") {
        Some(_) => option(args, "build_on_server", "Yes, No")?,
        None if outputs_ignored(&repo.root, &commit.hash)? => "Yes".into(),
        None => "No".into(),
    };
    let record = json!({
        "project": project,
        "branch": branch,
        "deployerName": user,
        "environment": option(args, "environment", &cfg.environments)?,
        "frontendBackend": option(args, "side", &cfg.sides)?,
        "buildRequired": build,
        "commitId": commit.short,
        "additionalComments": notes,
        "toBeDeployedOn": date(args["deploy_on"].as_str().unwrap_or("today"))?,
        "requestDate": date("today")?
    });
    validate_selection(&repo.root, &repo.reference, &commit)?;
    let mut review = review(repo.root.clone(), commit.clone(), cfg.url.clone(), record)?;
    if text(args, "install_packages").is_some() {
        review.install = option(args, "install_packages", "Yes, No")?;
    }
    Ok(Prepared {
        repo,
        commit,
        review,
    })
}

fn call_tool(cfg: &Settings, name: &str, args: &Value) -> Result<Value> {
    match name {
        "repository_info" => {
            let repo = open_repo(args)?;
            let (project, user) = identity(cfg, &repo);
            Ok(json!({
                "project": project,
                "deployer_name": user,
                "branch": repo.branch,
                "branches": repo.branches.iter().map(|r| branch_label(r)).collect::<Vec<_>>(),
                "commits": repo.commits.iter().take(cfg.count.clamp(5, 200))
                    .map(|c| json!({"hash":c.short,"subject":c.subject,"author":c.meta}))
                    .collect::<Vec<_>>(),
                "environments": cfg.environments,
                "sides": cfg.sides,
                "deployers": DEPLOYERS,
                "connected": !cfg.url.is_empty(),
            }))
        }
        "preview_deployment" => {
            let p = prepare(cfg, args)?;
            Ok(json!({
                "record": p.review.record,
                "install_packages": p.review.install,
                "dependency_hint": p.review.hint,
                "warning": p.review.warning,
                "commit_subject": p.commit.subject,
            }))
        }
        "log_deployment" => {
            ensure!(
                !cfg.url.is_empty(),
                "Open Deployment Log and set up Connection first."
            );
            ensure!(text(args, "commit").is_some(), "commit is required.");
            let mut p = prepare(cfg, args)?;
            ensure!(
                p.review.warning.is_empty() || args["allow_unpushed"] == true,
                "Not logged. {} Push it, or set allow_unpushed if the user agrees.",
                p.review.warning
            );
            if args["force_duplicate"] == true {
                p.review.duplicate = Some(String::new());
            }
            let payload = p.review.submission()?;
            validate_selection(&p.repo.root, &p.repo.reference, &p.commit)?;
            let v = call(&cfg.url, payload)
                .map_err(|e| anyhow::anyhow!("{e}. Check the sheet before retrying."))?;
            if v["ok"] != true {
                bail!(
                    "Not logged: already in {} row {}. Set force_duplicate if the user wants another record.",
                    v["duplicate"]["sheet"].as_str().unwrap_or("the sheet"),
                    v["duplicate"]["row"]
                );
            }
            Ok(v)
        }
        "pending_requests" => {
            ensure!(
                !cfg.url.is_empty(),
                "Open Deployment Log and set up Connection first."
            );
            Ok(json!(pending(&cfg.url)?))
        }
        _ => bail!("Unknown tool: {name}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(method: &str, params: Value) -> Value {
        handle(
            &json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}),
            || Ok(Settings::default()),
        )
        .unwrap()
    }

    #[test]
    fn protocol() {
        let init = send("initialize", json!({"protocolVersion":"2024-11-05"}));
        assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(
            send("tools/list", json!({}))["result"]["tools"][2]["name"],
            "log_deployment"
        );
        assert_eq!(send("nope", json!({}))["error"]["code"], -32601);
        let note = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
        assert!(handle(&note, || Ok(Settings::default())).is_none());
    }

    #[test]
    fn preview_without_connection_and_log_refused() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        for args in [
            &["init", "-b", "main"][..],
            &[
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-m",
                "one",
            ],
        ] {
            let status = std::process::Command::new("git")
                .current_dir(tmp.path())
                .args(args)
                .status()?;
            ensure!(status.success(), "git failed");
        }
        let cfg = Settings::default();
        let mut args = json!({
            "repo": tmp.path(), "environment": "uat", "side": "backend",
            "deployer_name": "T", "deployers": ["yash"], "notes": "hi"
        });
        let preview = call_tool(&cfg, "preview_deployment", &args)?;
        assert_eq!(preview["record"]["environment"], "Uat");
        assert_eq!(preview["record"]["additionalComments"], "@yash hi");
        assert!(!preview["warning"].as_str().unwrap().is_empty());
        assert!(call_tool(&cfg, "log_deployment", &args).is_err());
        args["deployers"] = json!([]);
        assert!(call_tool(&cfg, "preview_deployment", &args).is_err());
        Ok(())
    }
}
