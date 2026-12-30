# AGENTS.md

Project guidance for AI coding agents (Codex, OpenCode, Cursor, etc.). Claude Code reads `CLAUDE.md`, which mirrors this file; keep both in sync.

## Project

Deployment Log is a standalone Rust + GPUI desktop client for the team's Google Apps Script deployment log. It records a deployment request in Google Sheets. It never runs builds, installs packages, pushes commits or deploys code. No Google or GitHub credentials are committed to the repository.

## Layout

- Pending work page (`notices_page`, `notices_page_view`, `page_rows`, `mark_rows`): bell popup "View all" opens tabs for pending deployments/confirmations built from `Desk.pending` (not filtered by dismissals), with checkboxes, bulk marking, and an optional deployer comment (`fields[15]`) sent as `comment` in `markDeployed` and written by `server/Code.gs` to Deployer Comments. Redeploy the Apps Script when `Code.gs` changes.
- Pending requests page (`requests_page_view`, header button, `Action::OpenRequests`): read-only list of `Desk.pending` with tabs Made by you (`core::requested_by`) and All. The identity is `notify_name`, else the Deployer field, else `Settings::saved_deployer` (also used by check reminders). It shares the panel slot with the Pending work page through `Desk.list_page`.
- Deployer tagging: `@khantil`/`@ronak`/`@yash` are written as a prefix of Notes (`additionalComments`); `Settings.deployer_handle` (Connection field 16) is the deployer's own tag. `core::targets_deployer` gates Deploy notices in `sync_notices` and `page_rows` (only tagged handles are notified; untagged rows, including legacy ones, notify no one; a blank handle gets nothing). `Action::Review` requires at least one tag (chips or typed `@name` in notes). `Code.gs` `pending_` returns `additionalComments`; redeploy it. `Desk.tags` is cleared by `start_new_record`.
- `src/main.rs` — GPUI UI, `Desk` state, `Action` dispatch, auto-update scheduler and UI, `start_new_record`.
- `src/core.rs` — Git discovery and history, settings, keyring credentials, Apps Script HTTP calls, review/log logic, most tests.
- `src/mcp.rs` — stdio MCP server for agents (`deployment-log --mcp`; handled in `main()` before the instance lock). Tools: `log_deployment` (with `dry_run` and `commit: latest`), `repository_info`, `pending_requests`. Agents pay tokens for every definition and result: keep them terse, compact JSON, small default limits (a test caps `tools/list`). It reads `Settings` but never saves them; keep stdout for JSON-RPC only and keep its review rules in step with `Action::Review`/`Submit`.
- `src/agents.rs` — MCP page (`ListPage::Agents`, `Action::{OpenAgents, SetAgent, CopyMcp}`): detects agents and adds/removes only the `deployment-log` entry in their config files (JSON with preserved key order, or Codex TOML), with a backup. Registers `update::running_exe()`. `mcp.rs` records client names in `mcp-clients.json` for the page.
- `src/notify.rs` — system notifications for deployer mode: Windows reminder toasts, Linux `notify-rust` (resident, with actions), macOS `mac-notification-sys`; the in-app bell is the source of truth and a system dismiss never dismisses the in-app item.
- `src/background.rs` — single-instance lock, tray icon (`tray-icon` on Windows/macOS, `ksni` StatusNotifierItem on Linux), hide/show of the main window, tray events.
- `src/autostart.rs` — start at login (Windows Run key, macOS LaunchAgent, Linux XDG autostart), launching with `--hidden`.
- `src/icons.rs` — local-only icon discovery.
- `src/update.rs` — self-updater: version parsing, GitHub release lookup, token lookup, SHA-256 verification, per-platform staging and restart.
- `build.rs` — embeds `DEPLOYMENT_LOG_VERSION` and the Windows icon resource.
- `packaging/` — icons, `Info.plist`, desktop entry, Windows `.rc`.
- `.github/workflows/build.yml` — Windows/macOS/Linux build and tests, artifact upload, and the `release` job on `v*` tags.
- `README.md` — user-facing behavior, storage paths, build/release and auto-update docs. Keep it in sync with user-visible changes.

## Build and test

- `cargo test --locked` — unit tests.
- `cargo build --release --locked` — release build.
- CI runs `cargo +stable build --locked --release` and `cargo +stable test --locked --release` on Windows x64, macOS arm64 and Linux x64.
- Format touched Rust files with `rustfmt --edition 2024 <file>`.
- Rust 2024 edition. `gpui = "0.2.2"` and `gpui-component = "=0.5.1"` are pinned; do not bump them casually.
- If JavaScript/TypeScript tooling is ever added, use `pnpm`; never `npm` or `npx`.

## Auto update

Release builds self-update from GitHub Releases. Extend `src/update.rs` and the `UpdateState` / `Action::{CheckUpdate, Restart}` flow in `src/main.rs` rather than adding another update path.

### Runtime behavior

- `update::VERSION` is `DEPLOYMENT_LOG_VERSION` when set, otherwise `CARGO_PKG_VERSION` (currently `0.3.9`). `build.rs` forwards a non-empty `DEPLOYMENT_LOG_VERSION`; CI sets it to the tag name on `v*` tag builds (`v1.2.3` becomes `1.2.3`) and to an empty string on branch/PR builds, which falls back to the Cargo version.
- `Desk::new` calls `start_auto_update`. When `update::install_enabled()` is true, it checks at launch and then every `update::CHECK_INTERVAL` (6 hours) while the app is open. The loop stops once a version is staged (`Ready`) or an install attempt fails with a version (`Failed { version: Some(..) }`); check failures (`Failed { version: None, .. }`) keep retrying each interval.
- `install_enabled()` is true in release builds, and in development builds only when `DEPLOYMENT_LOG_ALLOW_DEV_UPDATE` is set non-empty. Without it, development builds skip the auto loop; the manual Connection → "Check for updates" button still checks but stops at `Available` (shows version and release page, never installs). Setting `DEPLOYMENT_LOG_ALLOW_DEV_UPDATE=1` lets a `cargo run` dev binary be replaced by the downloaded release asset, so use it only when that is intended.
- Manual check (`Action::CheckUpdate`) is ignored while `Checking`, `Installing` or `Ready`. `Action::Restart` calls `update::restart()` (spawns the current exe with the same args except `--browse`, `CREATE_NO_WINDOW` on Windows) and then quits.
- `UpdateState`: `Idle`, `Checking`, `UpToDate { latest }`, `Available { version, page_url }`, `Installing { version }`, `Ready { version }`, `Failed { version, page_url, error }`. The header chip (`update_chip`) shows "Updating to vX…" while installing, a "Restart for vX" button when ready, and "Update vX available" in dev/manual-check mode. If the user skips Restart, the staged version starts on the next launch.
- Connection shows `update::VERSION`, `update_summary()`, and the check/restart button (there is no token input; field index 13 is unused).

### GitHub release check and tokens

- Checks hit `https://api.github.com/repos/mihirgala/deployment-log/releases/latest`. Drafts are rejected, and a release is offered only when its version is strictly newer than `VERSION` (semver ordering including prerelease identifiers; build metadata ignored). GitHub's "latest" endpoint excludes prereleases; CI marks tags containing `-` as prereleases, so they are not offered automatically.
- The repository is public: `update::check` tries `update::token_candidates()` first and falls back to an anonymous request, so releases are readable without a token. `token_candidates()` returns, in order: `DEPLOYMENT_LOG_UPDATE_TOKEN`, `GITHUB_TOKEN`, `GH_TOKEN`, then `gh auth token`. `update::check` returns the token that worked (or `None` for anonymous) so `update::install` reuses it for the download — keep the anonymous fallback so a stale token does not block updates. On the maintainer's machine `gh` is already signed in, so no extra setup is needed there.
- Only send tokens to GitHub endpoints. Never log or display them; the app never stores a GitHub token (no keychain access for updates).

### Assets, checksum and staging

- Platform asset names (`update::platform_asset_name`): `deployment-log-windows-x64.exe`, `deployment-log-macos-arm64.tar.gz`, `deployment-log-macos-x64.tar.gz`, `deployment-log-linux-x64.tar.gz`, `deployment-log-linux-arm64.tar.gz`. CI currently publishes Windows x64, macOS arm64 and Linux x64. Renames must be updated together in `src/update.rs`, `.github/workflows/build.yml` and `README.md`.
- Checksum comes from the asset's `digest` (`sha256:…`) when present, otherwise from the release's `SHA256SUMS.txt` entry matching the asset name. If neither exists, the updater refuses to install. Downloads are capped at 256 MB, checked against the asset size, and redirects are limited to HTTPS on `github.com`, `api.github.com` and `*.githubusercontent.com` (max 8 hops).
- `update::install` downloads into a temp folder (`deployment-log-update-<pid>-<version>`), verifies SHA-256, then swaps:
  - Windows: copies to `<exe>.new`, renames the running `<exe>` to `<exe>.old`, renames `.new` into place, rolls back on failure.
  - macOS: extracts the tar with `tar`, ad-hoc signs the fresh `.app` (or binary) via `codesign --force --sign - -r <file containing: designated => identifier "com.mihirgala.deployment-log">` (stable requirement so Keychain ACLs survive updates), stages `.<App>.new` next to the bundle, moves the old bundle to `.<App>.old` and swaps; falls back to replacing the binary when not inside an `.app` bundle.
  - Linux: extracts the tar, finds the `deployment-log` binary, copies to `.<name>.new` beside the executable, sets mode 755 and renames it over the executable.
- `main()` calls `update::cleanup_previous()` before starting GPUI: removes `.old`/`.new` leftovers on Windows, `.<App>.old`/`.new` on macOS, `.<name>.new` on Linux.
- Tests in `src/update.rs` cover version ordering, release/checksum parsing, SHA-256 verification and the Windows swap (`windows_swap_keeps_previous_copy`, Windows only).

### Releases

- Version is kept in `Cargo.toml`, `Cargo.lock` and `packaging/Info.plist` (currently all `0.3.9`). For the next version bump those files together; refresh `Cargo.lock` with a non-`--locked` cargo command once, then return to `--locked`. CI overrides the macOS bundle version from the tag (or Cargo.toml for non-tag builds) and embeds the tag version in tag builds.
- Publish with `git tag v0.3.9 && git push origin v0.3.9`. Tags must start with `v` and parse as a version. The `release` job waits for all three builds, downloads artifacts, renames the Windows exe to `deployment-log-windows-x64.exe`, generates `SHA256SUMS.txt`, and creates or updates (uploads with `--clobber`) the GitHub Release. Hyphenated tags are marked prerelease.
- Builds before 0.2.0 have no updater, so one manual install of a 0.3.0+ build is required before auto-updates work; later releases install automatically. A live check before any release is published correctly reports "No published release was found…".

## Background / tray

- `main()` calls `background::acquire_instance` first. A second launch writes `show.request` in the data dir and exits; the running instance polls it in `start_toast_events` (`background::drain`) and shows its window. Debug builds use separate lock/request files (`instance-dev.lock`, `show-dev.request`). After an update the restarted copy is launched with `--restarted` and waits up to 20 s for the lock; `update::restart` strips `--hidden`/`--restarted`/`--browse` and adds `--restarted`.
- `background::start_tray()` runs inside `Application::run`. While `background::tray_active()` is true, `on_window_should_close` hides the window (`hide_window`: `ShowWindow(SW_HIDE)` on Windows, `cx.hide()` plus Accessory activation policy (no Dock icon) on macOS, minimize on Linux) and returns false. Tray **Quit** and `Action::Restart` call `background::begin_quit()` then `cx.quit()`. Without a tray the window closes and the app quits (`on_window_closed`).
- All paths that un-hide go through `background::show_main_window` (tray Open / click, second launch, toast `Opened`, macOS `on_reopen`). Push a `TrayEvent::Open` instead of calling window code from inside an entity update.
- The workspace launch argument is `launch_target()`, which ignores `--hidden` and `--restarted`. Never read `args_os().nth(1)` directly.
- `Settings.start_at_login` (default true, Connection toggle). Release builds call `autostart::set` on every launch; debug builds never touch login items.
- Windows has no `show: false` problem: a `--hidden` launch opens the window with `show: false`; macOS/Linux open then hide.

## Post-deployment navigation (click-lock fix)

- `Desk.success: Option<Value>` holds the successful `log` response; `panel()` renders the "Deployment logged" panel while it is `Some`.
- `locked` in `render()` is `self.review.is_some() || self.settings || self.busy`. `success` must NOT be included in `locked`: it previously was, which disabled repository rows, commit rows, Refresh, branch picker, Rescan and Connection and occluded the sidebar footer until "New record" was clicked. Keep the rest of the app interactive after a successful log.
- `start_new_record()` is the single reset path for a new record. It clears `success`, environment (`picks[0]`), build-on-server (`picks[2]`) and `build_manual`, resets the date field (index 3) to today, clears notes (index 4) and re-runs `check_build`. It keeps project, branch, deployer, application side (`picks[1]`), selected commit, drafts and repository.
- Callers: `Action::Load` and `Action::Branch` (when `success` is `Some`), `Action::Choose` (when `success` is `Some`), and `Action::New`. `Done::Loaded` also clears `success`. If a new navigation action should dismiss the success panel, call `start_new_record()` instead of resetting fields by hand.
- Opening Connection (`Action::Settings`) does not clear `success`; Back returns to the success panel. "Open sheet" (`Action::Sheet`) opens only `https://docs.google.com/spreadsheets/…` URLs.

## Other invariants

- The app only records deployments; never add code that runs builds, installs packages, pushes commits or deploys.
- Text inputs (`gpui-component` `Input`) size their text area as 100% of their parent. If no ancestor has a definite width, it measures 0px (or the box shrink-wraps) and every typed character scrolls out of view. The page panel therefore gets a pixel width (`panel_w` in `render`, viewport minus the repository and commit columns, max 740) and `field()` uses `w_full()`. Keep a definite-width ancestor over any new input; never fix this with `set_value`/cursor parking.
- Icons are discovered locally only; never fetch remote icons.
- Settings save atomically (temp file + rename) to `dirs::data_local_dir()/DeploymentLog/settings.json`. Secrets stay in the OS credential manager under service `DeploymentLog` (team key per deployment ID).
- Keep `README.md`, `AGENTS.md` and `CLAUDE.md` current when changing behavior covered here.
