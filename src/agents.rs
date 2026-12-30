//! One-click registration of the MCP server in AI agents' own config files.
//! Only the `deployment-log` entry is touched; the previous file is kept beside
//! it as `*.deployment-log.bak`, and a file that does not parse is left alone.

use anyhow::{Context, Result, anyhow};
use serde_json::{Map, Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

const NAME: &str = "deployment-log";

#[derive(Clone, Copy)]
enum Format {
    /// JSON object holding the servers under `key`; `typed` adds `"type":"stdio"`.
    Json { key: &'static str, typed: bool },
    /// Codex `config.toml`, `[mcp_servers.<name>]`.
    Toml,
    /// T3 Code `settings.json`: `mcpServers.<name>.{enabled,transport}`.
    T3,
}

#[derive(Clone)]
pub struct Agent {
    pub name: &'static str,
    pub config: PathBuf,
    pub installed: bool,
    format: Format,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    NotConnected,
    Connected,
    /// Registered with another executable; `missing` if that file is gone.
    OtherCopy {
        missing: bool,
    },
    Unreadable(String),
}

pub fn detect() -> Vec<Agent> {
    let Some(home) = dirs::home_dir() else {
        return vec![];
    };
    let app_data = dirs::config_dir().unwrap_or_else(|| home.clone());
    let plain = Format::Json {
        key: "mcpServers",
        typed: false,
    };
    let agent = |name, config: PathBuf, installed, format| Agent {
        name,
        config,
        installed,
        format,
    };
    let codex = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    let desktop = claude_desktop_dir(&app_data);
    let cursor = home.join(".cursor");
    let vscode = app_data.join("Code").join("User");
    let gemini = home.join(".gemini");
    let antigravity = gemini.join("antigravity");
    let shared = gemini.join("config").join("mcp_config.json");
    let antigravity_config = if shared.exists() {
        shared
    } else {
        antigravity.join("mcp_config.json")
    };
    let t3 = std::env::var_os("T3CODE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".t3"))
        .join("userdata");
    let windsurf = home.join(".codeium").join("windsurf");
    vec![
        agent("T3 Code", t3.join("settings.json"), t3.is_dir(), Format::T3),
        agent(
            "Claude Code",
            home.join(".claude.json"),
            home.join(".claude.json").exists() || home.join(".claude").is_dir(),
            Format::Json {
                key: "mcpServers",
                typed: true,
            },
        ),
        agent(
            "Claude Desktop",
            desktop.join("claude_desktop_config.json"),
            desktop.is_dir(),
            plain,
        ),
        agent(
            "Codex",
            codex.join("config.toml"),
            codex.is_dir(),
            Format::Toml,
        ),
        agent("Cursor", cursor.join("mcp.json"), cursor.is_dir(), plain),
        agent(
            "VS Code",
            vscode.join("mcp.json"),
            vscode.is_dir(),
            Format::Json {
                key: "servers",
                typed: true,
            },
        ),
        agent(
            "Gemini CLI",
            gemini.join("settings.json"),
            gemini.join("settings.json").exists(),
            plain,
        ),
        agent(
            "Antigravity",
            antigravity_config,
            antigravity.is_dir(),
            plain,
        ),
        agent(
            "Windsurf",
            windsurf.join("mcp_config.json"),
            windsurf.is_dir(),
            plain,
        ),
    ]
}

/// The Microsoft Store build of Claude Desktop keeps its roaming data inside
/// its package folder.
fn claude_desktop_dir(app_data: &Path) -> PathBuf {
    #[cfg(windows)]
    if let Some(packages) = dirs::data_local_dir().map(|d| d.join("Packages"))
        && let Ok(entries) = fs::read_dir(packages)
    {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with("Claude_") {
                let dir = entry.path().join("LocalCache/Roaming/Claude");
                if dir.is_dir() {
                    return dir;
                }
            }
        }
    }
    app_data.join("Claude")
}

/// The snippet for agents that are not listed.
pub fn snippet(exe: &Path) -> String {
    format!(
        "{:#}",
        json!({"mcpServers": {NAME: {"command": exe, "args": ["--mcp"]}}})
    )
}

fn read(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text.trim_start_matches('\u{feff}').to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e).with_context(|| format!("Cannot read {}", path.display())),
    }
}

fn parse_json(text: &str) -> Result<Map<String, Value>> {
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    serde_json::from_str(text).map_err(|e| {
        anyhow!("The config is not plain JSON ({e}). Use Copy setup and add it by hand.")
    })
}

fn parse_toml(text: &str) -> Result<toml_edit::DocumentMut> {
    text.parse()
        .map_err(|e| anyhow!("The config is not valid TOML: {e}"))
}

/// The registered command, if this agent has a `deployment-log` entry.
fn command(agent: &Agent, text: &str) -> Result<Option<String>> {
    Ok(match agent.format {
        Format::Json { key, .. } => parse_json(text)?
            .get(key)
            .and_then(|servers| servers.get(NAME))
            .map(|entry| entry["command"].as_str().unwrap_or_default().to_string()),
        Format::T3 => parse_json(text)?
            .get("mcpServers")
            .and_then(|servers| servers.get(NAME))
            // A server switched off in T3 counts as not connected.
            .filter(|entry| entry["enabled"] != false)
            .map(|entry| {
                entry["transport"]["command"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            }),
        Format::Toml => parse_toml(text)?
            .get("mcp_servers")
            .and_then(|servers| servers.get(NAME))
            .map(|entry| {
                entry
                    .get("command")
                    .and_then(|c| c.as_str())
                    .unwrap_or_default()
                    .to_string()
            }),
    })
}

pub fn status(agent: &Agent, exe: &Path) -> Status {
    match read(&agent.config).and_then(|text| command(agent, &text)) {
        Ok(None) => Status::NotConnected,
        Ok(Some(found)) if Path::new(&found) == exe => Status::Connected,
        Ok(Some(found)) => Status::OtherCopy {
            missing: !Path::new(&found).is_file(),
        },
        Err(e) => Status::Unreadable(e.to_string()),
    }
}

/// `exe` to register the server, `None` to remove it.
pub fn set(agent: &Agent, exe: Option<&Path>) -> Result<()> {
    let text = read(&agent.config)?;
    let exe = exe
        .map(|p| p.to_str().context("The app path is not valid UTF-8."))
        .transpose()?;
    let out = match agent.format {
        Format::Json { key, typed } => {
            let entry = exe.map(|exe| {
                let mut entry = json!({"command": exe, "args": ["--mcp"]});
                if typed {
                    entry["type"] = json!("stdio");
                }
                entry
            });
            set_json(&text, key, entry)?
        }
        Format::T3 => {
            let entry = exe.map(|exe| {
                json!({"enabled": true, "transport":
                    {"type": "stdio", "command": exe, "args": ["--mcp"], "env": []}})
            });
            set_json(&text, "mcpServers", entry)?
        }
        Format::Toml => {
            let mut doc = parse_toml(&text)?;
            let servers = doc
                .entry("mcp_servers")
                .or_insert_with(|| {
                    let mut table = toml_edit::Table::new();
                    table.set_implicit(true);
                    toml_edit::Item::Table(table)
                })
                .as_table_like_mut()
                .context("mcp_servers in the config is not a table.")?;
            match exe {
                Some(exe) => {
                    let mut entry = toml_edit::Table::new();
                    entry.insert("command", toml_edit::value(exe));
                    let args = toml_edit::Array::from_iter(["--mcp"]);
                    entry.insert("args", toml_edit::value(args));
                    servers.insert(NAME, toml_edit::Item::Table(entry));
                }
                None => {
                    servers.remove(NAME);
                }
            }
            doc.to_string()
        }
    };
    write(&agent.config, &out)
}

/// Add, replace or (`None`) remove this server under `key`.
fn set_json(text: &str, key: &str, entry: Option<Value>) -> Result<String> {
    let mut root = parse_json(text)?;
    let servers = root
        .entry(key)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .with_context(|| format!("\"{key}\" in the config is not an object."))?;
    match entry {
        Some(entry) => {
            servers.insert(NAME.into(), entry);
        }
        None => {
            servers.shift_remove(NAME);
        }
    }
    Ok(format!("{:#}\n", Value::Object(root)))
}

/// Atomic replace that keeps the file's permissions and follows symlinks.
fn write(path: &Path, text: &str) -> Result<()> {
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let parent = path.parent().context("The config path has no folder.")?;
    fs::create_dir_all(parent)?;
    let file = path
        .file_name()
        .context("The config path has no file name.")?
        .to_string_lossy()
        .into_owned();
    let tmp = parent.join(format!("{file}.deployment-log.tmp"));
    if path.exists() {
        fs::copy(&path, parent.join(format!("{file}.deployment-log.bak")))?;
        fs::copy(&path, &tmp)?;
    }
    fs::write(&tmp, text)?;
    fs::rename(&tmp, &path).with_context(|| format!("Cannot save {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(config: PathBuf, format: Format) -> Agent {
        Agent {
            name: "Test",
            config,
            installed: true,
            format,
        }
    }

    #[test]
    fn json_keeps_other_entries() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("c.json");
        let original = r#"{"z":1,"mcpServers":{"other":{"command":"x"}},"a":2}"#;
        fs::write(&path, original)?;
        let a = agent(
            path.clone(),
            Format::Json {
                key: "mcpServers",
                typed: true,
            },
        );
        let exe = std::env::current_exe()?;
        assert_eq!(status(&a, &exe), Status::NotConnected);
        set(&a, Some(&exe))?;
        assert_eq!(status(&a, &exe), Status::Connected);
        assert_eq!(
            status(&a, Path::new("elsewhere")),
            Status::OtherCopy { missing: false }
        );
        assert_eq!(
            fs::read_to_string(tmp.path().join("c.json.deployment-log.bak"))?,
            original
        );
        set(&a, None)?;
        let after: Value = serde_json::from_str(&fs::read_to_string(&path)?)?;
        assert_eq!(after, serde_json::from_str::<Value>(original)?);
        let keys: Vec<_> = after.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["z", "mcpServers", "a"]);
        Ok(())
    }

    #[test]
    fn t3_nests_the_transport() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("settings.json");
        fs::write(&path, r#"{"theme":"x","mcpServers":{}}"#)?;
        let a = agent(path.clone(), Format::T3);
        let exe = std::env::current_exe()?;
        set(&a, Some(&exe))?;
        assert_eq!(status(&a, &exe), Status::Connected);
        let text = fs::read_to_string(&path)?;
        fs::write(
            &path,
            text.replace("\"enabled\": true", "\"enabled\": false"),
        )?;
        assert_eq!(status(&a, &exe), Status::NotConnected);
        set(&a, None)?;
        let after: Value = serde_json::from_str(&fs::read_to_string(&path)?)?;
        assert_eq!(after, json!({"theme":"x","mcpServers":{}}));
        Ok(())
    }

    #[test]
    fn toml_keeps_comments() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("config.toml");
        let original = "# mine\nmodel = \"m\"\n\n[mcp_servers.other]\ncommand = \"x\"\n";
        fs::write(&path, original)?;
        let a = agent(path.clone(), Format::Toml);
        let exe = std::env::current_exe()?;
        set(&a, Some(&exe))?;
        assert_eq!(status(&a, &exe), Status::Connected);
        assert!(fs::read_to_string(&path)?.starts_with(original));
        set(&a, None)?;
        assert_eq!(fs::read_to_string(&path)?, original);
        Ok(())
    }

    #[test]
    fn unparsable_config_is_untouched() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("mcp.json");
        fs::write(&path, "// comment\n{}")?;
        let a = agent(
            path.clone(),
            Format::Json {
                key: "servers",
                typed: true,
            },
        );
        assert!(set(&a, Some(Path::new("x"))).is_err());
        assert_eq!(fs::read_to_string(&path)?, "// comment\n{}");
        Ok(())
    }
}
