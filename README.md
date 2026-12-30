# Deployment Log

A standalone Rust and GPUI client for the same Google Apps Script used by Deployment Log 1.0.3. It records a deployment request. It never runs builds, installs packages, pushes commits or deploys code.

## Start

Run deployment-log.exe on Windows x64 with Git on PATH and the Visual C++ x64 runtime installed. You can also launch it from a T3 terminal with a folder argument, for example `deployment-log.exe .` when the executable is on PATH.

1. Click + Folder to choose a repository or subfolder, or paste the folder path and click Open. Launch with --browse to start with the folder picker. You can also open a parent folder to discover repositories up to four levels deep. The scanner visits up to 4,000 directories, skips hidden, build and dependency directories and junctions, and stops descending at each Git root. The last parent folder reopens on launch. Use Rescan after adding repositories. Search by project name to filter the list. Up to ten individually opened roots are also remembered. Switching projects preserves unsent drafts in memory while the branch is unchanged and the commit is still in the displayed history. Refresh rereads Git. While a repository or workspace is opening, the list and form show skeleton placeholders; read-only Git checks run in parallel so switching projects stays responsive.
2. Click the branch name above the commits or in the form. Filter local and remote-tracking branches by name and select one. The list shows Git history reachable from the selected ref, including shared ancestors. This never checks out files or fetches from the network. Remote-tracking refs reflect your last fetch. Refresh reloads the selected ref. Select the deployed commit. Check the project name against the sheet, enter a branch if HEAD is detached, and verify your Git user name. Choose the environment, side and Build on server. If the selected commit's tracked .gitignore ignores a dist or build output directory with no tracked files inside it (root or nested .gitignore, including glob and negation rules), Build on server is set to Yes automatically. If dist or build is kept in Git (tracked, even when a .gitignore names it) or is not ignored, Build on server is set to No automatically. Pick Yes or No yourself to override it; your manual choice is kept when you switch commits.
3. The Deploy on date starts as today's local date and stays editable. Enter another date (YYYY-MM-DD, DD/MM/YYYY, today or tomorrow), clear it, and add comments. Saved drafts keep the date exactly as left, including a cleared date. Select Review deployment. With no connection configured, this opens a local preview using just the selected commit.
4. Open Connection and enter the team's trusted Apps Script URL (https://script.google.com/macros/s/DEPLOYMENT_ID/exec) and team key. Save & test stores both and sends a lastCommit lookup with an empty project and environment. Back returns to the form. You can customize the option lists and history length here.
5. Review again. The client sends the project and environment with the team key to look up the previous commit. If the previous ID is available locally and differs, the suggestion covers changes since that commit. Otherwise it checks just the selected commit. Install packages is suggested as Yes when package.json, a manifest or any lockfile changed, including nested paths and files such as yarn.lock, pnpm-lock.yaml, package-lock.json, bun.lockb, bun.lock, npm-shrinkwrap.json or any *.lock file. Verify the suggestion and override it as needed. Push warnings rely on local remote-tracking branches, which may be stale.
6. Log deployment sends the record to the web app. Log anyway acknowledges a push warning. A reported duplicate requires a separate Add duplicate anyway action. If the request times out, check the sheet before retrying. The server chooses the tab and row.
7. After a deployment is logged, the rest of the app stays usable without pressing New record first. Selecting another repository, commit, branch, folder, Rescan or Refresh works immediately; leaving the success panel this way clears the environment, build-on-server, date and notes for the next record while keeping the project, deployer and side. Connection can also be opened and closed without clearing the record.

## Deployer mode and notifications

Turn on **Deployer mode** in the header to be notified of new deployment requests. Each request raises a persistent system notification with a **Deployed** button, and the request also appears under the bell icon in the app. On Windows these are reminder toasts, on Linux freedesktop notifications (resident, no timeout, with action buttons) and on macOS user notifications (set the app's notification style to Alerts in System Settings to see the buttons; macOS toasts cannot be withdrawn programmatically). Dismissing the system notification only hides that toast; the bell keeps the item until you dismiss it in the app or mark it done. When a request is marked deployed, the person who logged it is notified and can mark it **Checked** from the bell.

**Tagging deployers.** When logging a deployment you can tag `@khantil`, `@ronak` and/or `@yash`; at least one tag is required to review a request, and you can use the chips or type `@name` in Additional comments; the tags are written at the start of the Notes cell. Only the tagged deployers are notified (toast and bell); a request with no tag, including older rows, notifies no one. Each deployer sets **Your deployer tag** (khantil, ronak or yash) in Connection; with none set they receive nothing. Redeploy `server/Code.gs`, which now returns Notes to the app; until then no request notifies anyone.

The bell popup has a **View all** button that opens the **Pending work** page with two tabs: **Pending deployments** (requests waiting for you as deployer) and **Pending confirmations** (your own requests that are deployed and waiting for your check). Tick one or more rows (or Select all) and mark them together. On the deployments tab you can add an optional deployer comment, which is written to the sheet's Deployer Comments column (appended with ` | ` if a note exists). This needs the updated `server/Code.gs` deployed.

## Pending requests

The **Pending requests** button in the header lists requests that are not yet both deployed and checked, newest first, covering this month and last month (up to 200 rows). It works with Deployer mode on or off and has two tabs: **Made by you** (rows whose Deployer Name matches **Your name** in Connection, or the Deployer field if that is blank, or before a repository is open, the Deployer name saved on most repositories) and **All**. Each row shows whether it is waiting to deploy or awaiting a check, and **Open row** opens it in Google Sheets. The list is read-only and refreshes every 10 seconds.

## Agents (MCP)

`deployment-log --mcp` runs a local MCP server over stdio so coding agents can record deployment requests. It opens no window, and uses the URL, team key and saved project and deployer names from the app, so set up Connection in the app first. It never builds, pushes or deploys.

The **MCP** button in the header opens a page showing whether T3 Code, Claude Code, Claude Desktop, Codex, Cursor, VS Code, Gemini CLI, Antigravity and Windsurf have the server registered, with one-click **Connect** and **Disconnect**. Only the `deployment-log` entry is changed, the previous config is kept beside it as `*.deployment-log.bak`, and a file that cannot be parsed (for example one with comments) is left alone. Restart the agent after connecting. **Recent agent sessions** lists agents that have actually started the server. **Copy setup** copies the JSON for any other agent.

To register by hand, use the full path of the executable, for example:

```
claude mcp add --scope user deployment-log -- "C:\path\to\deployment-log.exe" --mcp
```

On macOS the executable is `Deployment Log.app/Contents/MacOS/deployment-log` inside the app bundle.

| Tool | Writes | Purpose |
| --- | --- | --- |
| `log_deployment` | Yes, unless `dry_run` | Add the row and notify the tagged deployers |
| `repository_info` | No | Recent commits (5 by default), branches, environments and sides |
| `pending_requests` | No | Requests not yet deployed and checked (10 by default, optional project filter) |

Results are kept short to save agent tokens. Logging takes one call: it needs a commit hash or `latest`, environment, side and at least one tagged deployer. As in the app, a commit that may be unpushed and a duplicate are refused unless the agent sets `allow_unpushed` or `force_duplicate`.

## Running in the background

Closing the window does not quit Deployment Log: it keeps running in the system tray (menu bar on macOS) so deployer notifications keep arriving. Click the tray icon, or choose **Open Deployment Log**, to bring the window back; **Quit Deployment Log** in the tray menu is the only way to exit. Launching the app again while it is running just shows the existing window. On macOS the Dock icon disappears while the window is closed (menu-bar only) and returns when you reopen it.

Installed (release) builds start at login straight into the tray (`--hidden`). Turn this off under Connection → Start at login. It uses the per-user Run key on Windows, a LaunchAgent on macOS and an XDG autostart entry on Linux. Development builds never register themselves.

On Linux the tray is a StatusNotifierItem, so it needs a desktop that shows tray icons (KDE, or GNOME with the AppIndicator extension). Linux cannot hide a window through GPUI, so closing minimizes it instead. If no tray is available, closing the window quits as before. A staged update is applied the next time the app starts, so use Quit from the tray (or the Restart button) to pick it up.

## Local storage and development

The team key is stored per deployment ID using Windows Credential Manager, macOS Keychain or Linux Secret Service. The web app URL, recent paths, options and per-repository defaults are saved under %LOCALAPPDATA%\DeploymentLog\settings.json. Reviewing remembers the project, deployer and application side. The app does not read VS Code credentials.

Build from the source folder with Rust MSVC, Visual Studio C++ Build Tools and a Windows SDK. Run `cargo test --locked` and `cargo build --release --locked`. Windows development builds are unsigned. No Google credentials are bundled.

## Desktop builds

GitHub Actions builds and tests Windows x64, macOS on Apple silicon and Linux x64 on pushes to main, version tags, pull requests and manual runs. Download the appropriate artifact from a successful run within 14 days. Extract the inner tar archive on Linux and macOS to preserve executable permissions. The macOS app uses an ad hoc signature and is not notarized. Windows binaries are unsigned. Linux needs a graphical desktop, Vulkan drivers, a Secret Service provider and a file chooser portal. All platforms require Git on PATH.

Pushing a version tag such as `v0.2.1` also publishes a GitHub Release with `deployment-log-windows-x64.exe`, `deployment-log-macos-arm64.tar.gz`, `deployment-log-linux-x64.tar.gz` and `SHA256SUMS.txt`. Tag builds report the tag version to the updater; other builds use the version in Cargo.toml (currently 0.3.9). Tags containing a hyphen are published as prereleases and are not offered as automatic updates. Install a build containing the updater once manually, for example the v0.2.0 release; later releases install automatically.

## Auto update

Release builds check GitHub Releases shortly after launch and every six hours, download the asset for the current platform, verify its SHA-256 checksum and stage it over the running app. The header shows Updating and then Restart for vX.Y.Z; restarting launches the new version, and skipping the restart still starts the new version next launch. When restarting, the app keeps its arguments except --browse. On Windows the previous executable is kept as deployment-log.exe.old until the next launch; on macOS the app bundle is replaced and re-signed ad hoc, so the app must be in a folder you can write to. Linux replaces the executable in place. Connection shows the app version, update status and a Check for updates button. Development builds (cargo run) only check and show the available version, unless DEPLOYMENT_LOG_ALLOW_DEV_UPDATE=1 is set.

The GitHub repository is public, so update checks work without any token. If a token is available (DEPLOYMENT_LOG_UPDATE_TOKEN, GITHUB_TOKEN, GH_TOKEN or `gh auth token`) it is tried first, and the app falls back to an anonymous request, so a stale token never blocks updates. An update only installs when the latest published release is newer than the running version.

The app reads icons from local HTML links and common favicon, icon and logo paths. It supports JPEG, PNG, ICO, SVG, WebP, GIF and BMP. Missing icons use a folder symbol. It never fetches remote icons. Use Rescan after adding icons.

The desktop app icon lives in packaging (icon.svg, icon.png, icon.ico, icon.icns). Windows builds embed it in the executable for Explorer, window and taskbar icons. The macOS app bundle uses icon.icns from Info.plist. The Linux archive includes icon.png and deployment-log.desktop so desktop environments can show and launch it with the same icon.

Drafts stay in memory per repository and branch. If a selected commit leaves the visible history, choose another commit before reviewing. Before sending, the app rechecks the commit against the local Git ref. A duplicate override applies to one submission attempt.
