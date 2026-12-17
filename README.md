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

## Local storage and development

The team key is stored per deployment ID using Windows Credential Manager, macOS Keychain or Linux Secret Service. The web app URL, recent paths, options and per-repository defaults are saved under %LOCALAPPDATA%\DeploymentLog\settings.json. Reviewing remembers the project, deployer and application side. The app does not read VS Code credentials.

Build from the source folder with Rust MSVC, Visual Studio C++ Build Tools and a Windows SDK. Run `cargo test --locked` and `cargo build --release --locked`. Windows development builds are unsigned. No Google credentials are bundled.

## Desktop builds

GitHub Actions builds and tests Windows x64, macOS on Apple silicon and Linux x64 on pushes to main, version tags, pull requests and manual runs. Download the appropriate artifact from a successful run within 14 days. Extract the inner tar archive on Linux and macOS to preserve executable permissions. The macOS app uses an ad hoc signature and is not notarized. Windows binaries are unsigned. Linux needs a graphical desktop, Vulkan drivers, a Secret Service provider and a file chooser portal. All platforms require Git on PATH.

The app reads icons from local HTML links and common favicon, icon and logo paths. It supports JPEG, PNG, ICO, SVG, WebP, GIF and BMP. Missing icons use a folder symbol. It never fetches remote icons. Use Rescan after adding icons.

The desktop app icon lives in packaging (icon.svg, icon.png, icon.ico, icon.icns). Windows builds embed it in the executable for Explorer, window and taskbar icons. The macOS app bundle uses icon.icns from Info.plist. The Linux archive includes icon.png and deployment-log.desktop so desktop environments can show and launch it with the same icon.

Drafts stay in memory per repository and branch. If a selected commit leaves the visible history, choose another commit before reviewing. Before sending, the app rechecks the commit against the local Git ref. A duplicate override applies to one submission attempt.
