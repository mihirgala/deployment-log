# AGENTS.md

Project guidance for AI coding agents (Codex, OpenCode, Cursor, etc.). Claude Code reads `CLAUDE.md`, which mirrors this file; keep both in sync.

## Project

Deployment Log is a standalone Rust + GPUI desktop client for the team's Google Apps Script deployment log. It records a deployment request in Google Sheets. It never runs builds, installs packages, pushes commits or deploys code. No Google or GitHub credentials are committed to the repository.

## Layout

- `src/main.rs` — GPUI UI, `Desk` state, `Action` dispatch, auto-update scheduler and UI, `start_new_record`.
- `src/core.rs` — Git discovery and history, settings, keyring credentials, Apps Script HTTP calls, review/log logic, most tests.
- `src/notify.rs` — system notifications for deployer mode: Windows reminder toasts, Linux `notify-rust` (resident, with actions), macOS `mac-notification-sys`; the in-app bell is the source of truth and a system dismiss never dismisses the in-app item.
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

- `update::VERSION` is `DEPLOYMENT_LOG_VERSION` when set, otherwise `CARGO_PKG_VERSION` (currently `0.3.1`). `build.rs` forwards a non-empty `DEPLOYMENT_LOG_VERSION`; CI sets it to the tag name on `v*` tag builds (`v1.2.3` becomes `1.2.3`) and to an empty string on branch/PR builds, which falls back to the Cargo version.
- `Desk::new` calls `start_auto_update`. When `update::install_enabled()` is true, it checks at launch and then every `update::CHECK_INTERVAL` (6 hours) while the app is open. The loop stops once a version is staged (`Ready`) or an install attempt fails with a version (`Failed { version: Some(..) }`); check failures (`Failed { version: None, .. }`) keep retrying each interval.
- `install_enabled()` is true in release builds, and in development builds only when `DEPLOYMENT_LOG_ALLOW_DEV_UPDATE` is set non-empty. Without it, development builds skip the auto loop; the manual Connection → "Check for updates" button still checks but stops at `Available` (shows version and release page, never installs). Setting `DEPLOYMENT_LOG_ALLOW_DEV_UPDATE=1` lets a `cargo run` dev binary be replaced by the downloaded release asset, so use it only when that is intended.
- Manual check (`Action::CheckUpdate`) saves a non-empty token field first and is ignored while `Checking`, `Installing` or `Ready`. `Action::Restart` calls `update::restart()` (spawns the current exe with the same args except `--browse`, `CREATE_NO_WINDOW` on Windows) and then quits.
- `UpdateState`: `Idle`, `Checking`, `UpToDate { latest }`, `Available { version, page_url }`, `Installing { version }`, `Ready { version }`, `Failed { version, page_url, error }`. The header chip (`update_chip`) shows "Updating to vX…" while installing, a "Restart for vX" button when ready, and "Update vX available" in dev/manual-check mode. If the user skips Restart, the staged version starts on the next launch.
- Connection shows `update::VERSION`, `update_summary()`, the GitHub token input (field index 13, cleared after save or check) and the check/restart button.

### GitHub release check and tokens

- Checks hit `https://api.github.com/repos/mihirgala/deployment-log/releases/latest`. Drafts are rejected, and a release is offered only when its version is strictly newer than `VERSION` (semver ordering including prerelease identifiers; build metadata ignored). GitHub's "latest" endpoint excludes prereleases; CI marks tags containing `-` as prereleases, so they are not offered automatically.
- The repository is public: `update::check` tries `update::token_candidates()` first and falls back to an anonymous request, so releases are readable without a token. `token_candidates()` returns, in order: the token saved in Connection (system credential manager, service `DeploymentLog`, account `github-update-token`), `DEPLOYMENT_LOG_UPDATE_TOKEN`, `GITHUB_TOKEN`, `GH_TOKEN`, then `gh auth token`. `update::check` returns the token that worked (or `None` for anonymous) so `update::install` reuses it for the download — keep the anonymous fallback so a stale saved token does not block updates. On the maintainer's machine `gh` is already signed in, so no extra setup is needed there.
- Only send tokens to GitHub endpoints. Never log or display them; the token input is masked and cleared once saved.

### Assets, checksum and staging

- Platform asset names (`update::platform_asset_name`): `deployment-log-windows-x64.exe`, `deployment-log-macos-arm64.tar.gz`, `deployment-log-macos-x64.tar.gz`, `deployment-log-linux-x64.tar.gz`, `deployment-log-linux-arm64.tar.gz`. CI currently publishes Windows x64, macOS arm64 and Linux x64. Renames must be updated together in `src/update.rs`, `.github/workflows/build.yml` and `README.md`.
- Checksum comes from the asset's `digest` (`sha256:…`) when present, otherwise from the release's `SHA256SUMS.txt` entry matching the asset name. If neither exists, the updater refuses to install. Downloads are capped at 256 MB, checked against the asset size, and redirects are limited to HTTPS on `github.com`, `api.github.com` and `*.githubusercontent.com` (max 8 hops).
- `update::install` downloads into a temp folder (`deployment-log-update-<pid>-<version>`), verifies SHA-256, then swaps:
  - Windows: copies to `<exe>.new`, renames the running `<exe>` to `<exe>.old`, renames `.new` into place, rolls back on failure.
  - macOS: extracts the tar with `tar`, ad-hoc signs the fresh `.app` (or binary) via `codesign --force --sign -`, stages `.<App>.new` next to the bundle, moves the old bundle to `.<App>.old` and swaps; falls back to replacing the binary when not inside an `.app` bundle.
  - Linux: extracts the tar, finds the `deployment-log` binary, copies to `.<name>.new` beside the executable, sets mode 755 and renames it over the executable.
- `main()` calls `update::cleanup_previous()` before starting GPUI: removes `.old`/`.new` leftovers on Windows, `.<App>.old`/`.new` on macOS, `.<name>.new` on Linux.
- Tests in `src/update.rs` cover version ordering, release/checksum parsing, SHA-256 verification and the Windows swap (`windows_swap_keeps_previous_copy`, Windows only).

### Releases

- Version is kept in `Cargo.toml`, `Cargo.lock` and `packaging/Info.plist` (currently all `0.3.1`). For the next version bump those files together; refresh `Cargo.lock` with a non-`--locked` cargo command once, then return to `--locked`. CI overrides the macOS bundle version from the tag (or Cargo.toml for non-tag builds) and embeds the tag version in tag builds.
- Publish with `git tag v0.3.2 && git push origin v0.3.2`. Tags must start with `v` and parse as a version. The `release` job waits for all three builds, downloads artifacts, renames the Windows exe to `deployment-log-windows-x64.exe`, generates `SHA256SUMS.txt`, and creates or updates (uploads with `--clobber`) the GitHub Release. Hyphenated tags are marked prerelease.
- Builds before 0.2.0 have no updater, so one manual install of a 0.3.0+ build is required before auto-updates work; later releases install automatically. A live check before any release is published correctly reports "No published release was found…".

## Post-deployment navigation (click-lock fix)

- `Desk.success: Option<Value>` holds the successful `log` response; `panel()` renders the "Deployment logged" panel while it is `Some`.
- `locked` in `render()` is `self.review.is_some() || self.settings || self.busy`. `success` must NOT be included in `locked`: it previously was, which disabled repository rows, commit rows, Refresh, branch picker, Rescan and Connection and occluded the sidebar footer until "New record" was clicked. Keep the rest of the app interactive after a successful log.
- `start_new_record()` is the single reset path for a new record. It clears `success`, environment (`picks[0]`), build-on-server (`picks[2]`) and `build_manual`, resets the date field (index 3) to today, clears notes (index 4) and re-runs `check_build`. It keeps project, branch, deployer, application side (`picks[1]`), selected commit, drafts and repository.
- Callers: `Action::Load` and `Action::Branch` (when `success` is `Some`), `Action::Choose` (when `success` is `Some`), and `Action::New`. `Done::Loaded` also clears `success`. If a new navigation action should dismiss the success panel, call `start_new_record()` instead of resetting fields by hand.
- Opening Connection (`Action::Settings`) does not clear `success`; Back returns to the success panel. "Open sheet" (`Action::Sheet`) opens only `https://docs.google.com/spreadsheets/…` URLs.

## Other invariants

- The app only records deployments; never add code that runs builds, installs packages, pushes commits or deploys.
- Icons are discovered locally only; never fetch remote icons.
- Settings save atomically (temp file + rename) to `dirs::data_local_dir()/DeploymentLog/settings.json`. Secrets stay in the OS credential manager under service `DeploymentLog` (team key per deployment ID; `github-update-token` for updates).
- Keep `README.md`, `AGENTS.md` and `CLAUDE.md` current when changing behavior covered here.
