#![windows_subsystem = "windows"]
mod agents;
mod autostart;
mod background;
mod core;
mod icons;
mod mcp;
mod notify;
mod update;
use crate::core::*;
use gpui_component::{Icon, IconName as I, input::InputEvent};
use std::path::Path;
struct Draft {
    values: [String; 5],
    picks: [String; 3],
    hash: String,
    branch: String,
    build_manual: bool,
}
fn name(p: &Path) -> String {
    p.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
use anyhow::{Context as _, Result, ensure};
use gpui::*;
use gpui_component::{
    Root, Theme, ThemeMode,
    input::{Input, InputState},
};
use serde_json::{Value, json};
use std::path::PathBuf;

enum Done {
    Loaded(Repo),
    Checked(Review),
    Logged(Value),
    Connected,
}
#[derive(Clone)]
enum Action {
    Browse,
    OpenPath,
    Load(PathBuf),
    Branch(PathBuf, String),

    Choose(usize),
    Pick(usize, String),
    Settings,
    Save,
    Test,
    Back,
    Review,
    Submit,
    Sheet,
    New,
    Day(String),
    CheckUpdate,
    Restart,
    ToggleDeployerMode,
    ToggleStartAtLogin,
    MarkNotice(String),
    DismissNotice(String),
    OpenNotices,
    OpenRequests,
    OpenAgents,
    /// Register (`true`) or remove the MCP server for `agents[i]`.
    SetAgent(usize, bool),
    CopyMcp,
    /// `true` shows only requests made by this user.
    RequestTab(bool),
    OpenRow(String),
    NoticeTab(NoticeKind),
    MarkSelected,
    RefreshNotices,
    Tag(String),
}

/// Full-panel list shown in place of the deployment form.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ListPage {
    Work,
    Requests,
    Agents,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NoticeKind {
    Deploy,
    Check,
}
impl NoticeKind {
    fn prefix(self) -> &'static str {
        match self {
            NoticeKind::Deploy => "deploy",
            NoticeKind::Check => "check",
        }
    }
}
#[derive(Clone)]
struct Notice {
    key: String,
    kind: NoticeKind,
    row: PendingRow,
}
fn notice_key(kind: NoticeKind, row: &PendingRow) -> String {
    format!(
        "{}:{}:{}:{}",
        kind.prefix(),
        row.sheet,
        row.row,
        row.commit_id
    )
}
fn status_done(value: &str) -> bool {
    value.trim().eq_ignore_ascii_case("done")
}
fn row_summary(row: &PendingRow) -> String {
    format!(
        "{} · {} · {} · {}",
        row.project, row.environment, row.branch, row.commit_id
    )
}
#[derive(Clone)]
enum UpdateState {
    Idle,
    Checking,
    UpToDate {
        latest: String,
    },
    Available {
        version: String,
        page_url: String,
    },
    Installing {
        version: String,
    },
    Ready {
        version: String,
    },
    Failed {
        version: Option<String>,
        page_url: Option<String>,
        error: String,
    },
}
struct Desk {
    cfg: Settings,
    repo: Option<Repo>,
    selected: usize,
    missing_hash: Option<String>,
    fields: Vec<Entity<InputState>>,
    picks: [String; 3],
    settings: bool,
    review: Option<Review>,
    success: Option<Value>,
    status: String,
    busy: bool,
    loading: Option<PathBuf>,
    serial: u64,
    projects: Vec<PathBuf>,
    icons: std::collections::HashMap<PathBuf, Option<PathBuf>>,
    picking_branch: Option<&'static str>,
    drafts: std::collections::HashMap<(PathBuf, String), Draft>,
    build_manual: bool,
    build_serial: u64,
    update: UpdateState,
    pending: Vec<PendingRow>,
    pending_serial: u64,
    pending_error: Option<String>,
    notices: Vec<Notice>,
    notices_open: bool,
    list_page: Option<ListPage>,
    requests_mine: bool,
    notice_tab: NoticeKind,
    notice_selected: std::collections::BTreeSet<String>,
    shown_toasts: std::collections::BTreeSet<String>,
    notice_busy: std::collections::BTreeSet<String>,
    notice_errors: std::collections::BTreeMap<String, String>,
    tags: std::collections::BTreeSet<String>,
    agents: Vec<(agents::Agent, agents::Status)>,
    agent_clients: Vec<(String, String)>,
}
fn choices(s: &str) -> impl Iterator<Item = &str> {
    s.split(',').map(str::trim).filter(|x| !x.is_empty())
}
const FIELD_HINTS: [&str; 17] = [
    "Project name",
    "Branch",
    "Your name",
    "YYYY-MM-DD",
    "Optional notes",
    "https://script.google.com/macros/s/…/exec",
    "Leave blank to keep saved key",
    "Stage, Production, Uat",
    "Frontend, Backend",
    "30",
    "Paste folder path",
    "Find repository…",
    "Find branch…",
    "Leave blank to keep saved GitHub token",
    "Your name · check-status notifications",
    "Optional deployer comment, added to the sheet",
    "Your deployer tag · khantil, ronak or yash",
];
impl Desk {
    fn field_value(cfg: &Settings, i: usize) -> String {
        match i {
            5 => cfg.url.clone(),
            7 => cfg.environments.clone(),
            8 => cfg.sides.clone(),
            9 => cfg.count.to_string(),
            14 => cfg.notify_name.clone(),
            16 => cfg.deployer_handle.clone(),
            _ => String::new(),
        }
    }
    fn new_field(
        i: usize,
        value: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(FIELD_HINTS[i])
                .masked(i == 6 || i == 13)
                .default_value(value)
        })
    }
    fn new(cfg: Settings, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let fields: Vec<_> = (0..FIELD_HINTS.len())
            .map(|i| Self::new_field(i, Self::field_value(&cfg, i), w, cx))
            .collect();
        cx.subscribe(&fields[12], |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify()
            }
        })
        .detach();
        cx.subscribe(&fields[11], |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify()
            }
        })
        .detach();
        let mut desk = Self {
            cfg,
            fields,
            repo: None,
            selected: 0,
            missing_hash: None,
            picks: Default::default(),
            settings: false,
            review: None,
            success: None,
            status: String::new(),
            busy: false,
            loading: None,
            serial: 0,
            projects: vec![],
            icons: Default::default(),
            picking_branch: None,
            drafts: Default::default(),
            agents: vec![],
            agent_clients: vec![],
            build_manual: false,
            build_serial: 0,
            update: UpdateState::Idle,
            pending: Vec::new(),
            pending_serial: 0,
            pending_error: None,
            notices: Vec::new(),
            notices_open: false,
            list_page: None,
            requests_mine: true,
            notice_tab: NoticeKind::Deploy,
            notice_selected: Default::default(),
            shown_toasts: Default::default(),
            notice_busy: Default::default(),
            notice_errors: Default::default(),
            tags: Default::default(),
        };
        notify::reset();
        desk.start_auto_update(cx);
        desk.start_notification_loop(cx);
        desk.start_toast_events(cx);
        desk
    }
    fn notification_identity(&self, cx: &App) -> String {
        let configured = self.cfg.notify_name.trim();
        if !configured.is_empty() {
            return configured.to_string();
        }
        let typed = self.val(2, cx);
        if !typed.trim().is_empty() {
            typed
        } else {
            // No repository is open yet, so the Deployer field is still empty.
            self.cfg.saved_deployer().unwrap_or_default().to_string()
        }
    }
    fn start_notification_loop(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let alive = this.update(cx, |s, cx| s.refresh_pending(cx)).is_ok();
                if !alive {
                    break;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(10))
                    .await;
            }
        })
        .detach();
    }
    fn start_toast_events(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(150))
                    .await;
                for event in background::drain() {
                    let _ = cx.update(|cx| match event {
                        background::TrayEvent::Open => background::show_main_window(cx),
                        background::TrayEvent::Quit => {
                            background::begin_quit();
                            cx.quit();
                        }
                    });
                }
                let events = notify::drain();
                if events.is_empty() {
                    continue;
                }
                let alive = this
                    .update(cx, |s, cx| {
                        for event in events {
                            s.handle_toast_event(event, cx);
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }
    fn refresh_pending(&mut self, cx: &mut Context<Self>) {
        let url = self.cfg.url.clone();
        if url.is_empty() {
            self.pending.clear();
            self.pending_error = None;
            self.sync_notices(cx);
            return;
        }
        self.pending_serial = self.pending_serial.wrapping_add(1);
        let serial = self.pending_serial;
        let task = cx.background_executor().spawn(async move { pending(&url) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.pending_serial != serial {
                    return;
                }
                match result {
                    Ok(rows) => {
                        s.pending = rows;
                        s.pending_error = None;
                    }
                    Err(error) => s.pending_error = Some(error.to_string()),
                }
                s.sync_notices(cx);
                cx.notify();
            });
        })
        .detach();
    }
    fn sync_notices(&mut self, cx: &mut Context<Self>) {
        let identity = normalized_name(&self.notification_identity(cx));
        let mut desired = Vec::new();
        for row in &self.pending {
            let deployed_done = status_done(&row.deployed_status);
            let check_done = status_done(&row.check_status);
            if self.cfg.deployer_mode
                && !deployed_done
                && targets_deployer(row, &self.cfg.deployer_handle)
            {
                let key = notice_key(NoticeKind::Deploy, row);
                if !self.cfg.dismissed.contains(&key) {
                    desired.push(Notice {
                        key,
                        kind: NoticeKind::Deploy,
                        row: row.clone(),
                    });
                }
            }
            if deployed_done
                && !check_done
                && !identity.is_empty()
                && normalized_name(&row.deployer_name) == identity
            {
                let key = notice_key(NoticeKind::Check, row);
                if !self.cfg.dismissed.contains(&key) {
                    desired.push(Notice {
                        key,
                        kind: NoticeKind::Check,
                        row: row.clone(),
                    });
                }
            }
        }
        // Requester check reminders first, then deployer requests; preserve the
        // server's newest-first order within each group.
        desired.sort_by_key(|notice| match notice.kind {
            NoticeKind::Check => 0,
            NoticeKind::Deploy => 1,
        });
        let desired_keys: std::collections::BTreeSet<String> =
            desired.iter().map(|notice| notice.key.clone()).collect();
        let stale: Vec<String> = self
            .shown_toasts
            .iter()
            .filter(|key| !desired_keys.contains(*key))
            .cloned()
            .collect();
        for key in stale {
            notify::remove(&key);
            self.shown_toasts.remove(&key);
        }
        self.notice_errors
            .retain(|key, _| desired_keys.contains(key));
        if notify::supported() {
            for notice in &desired {
                if self.shown_toasts.contains(&notice.key) {
                    continue;
                }
                let row = &notice.row;
                let (title, line1, line2, action_label, action) = match notice.kind {
                    NoticeKind::Deploy => {
                        let requested = if row.deployer_name.is_empty() {
                            "Unknown requester".to_string()
                        } else {
                            format!("Requested by {}", row.deployer_name)
                        };
                        let dates = match (
                            row.to_be_deployed_on.is_empty(),
                            row.request_date.is_empty(),
                        ) {
                            (false, _) => format!("Deploy on {}", row.to_be_deployed_on),
                            (true, false) => format!("Requested {}", row.request_date),
                            (true, true) => String::new(),
                        };
                        let line2 = if dates.is_empty() {
                            requested
                        } else {
                            format!("{requested} · {dates}")
                        };
                        (
                            "New deployment request".to_string(),
                            row_summary(row),
                            line2,
                            "Mark as deployed".to_string(),
                            notify::ToastAction::Deploy,
                        )
                    }
                    NoticeKind::Check => (
                        "Deployment deployed · check status".to_string(),
                        row_summary(row),
                        format!(
                            "Verify and mark Check Status Done ({} · row {}).",
                            row.sheet, row.row
                        ),
                        "Mark check as done".to_string(),
                        notify::ToastAction::Check,
                    ),
                };
                if notify::show(notify::ToastContent {
                    key: notice.key.clone(),
                    title,
                    line1,
                    line2,
                    action_label,
                    action,
                }) {
                    self.shown_toasts.insert(notice.key.clone());
                }
            }
        }
        self.notices = desired;
    }
    fn handle_toast_event(&mut self, event: notify::ToastEvent, cx: &mut Context<Self>) {
        match event {
            notify::ToastEvent::Action { key, action } => {
                let kind = match action {
                    notify::ToastAction::Deploy => NoticeKind::Deploy,
                    notify::ToastAction::Check => NoticeKind::Check,
                };
                self.mark_notice(&key, Some(kind), cx);
            }
            notify::ToastEvent::Dismissed { .. } => {
                // Dismissing the Windows toast only hides that system toast.
                // The in-app bell keeps the notice until it is dismissed here
                // or marked done.
            }
            notify::ToastEvent::Opened { .. } => {
                // Un-hides the window when the app is sitting in the tray.
                background::push(background::TrayEvent::Open);
                self.notices_open = true;
                self.refresh_pending(cx);
            }
            notify::ToastEvent::Failed { key, error } => {
                self.notice_errors
                    .insert(key, format!("System notification failed: {error}"));
            }
        }
    }
    fn dismiss_notice(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.cfg.dismissed.insert(key.to_string())
            && let Err(error) = self.cfg.save()
        {
            self.status = error.to_string();
        }
        if self.shown_toasts.remove(key) {
            notify::remove(key);
        }
        self.notice_errors.remove(key);
        self.sync_notices(cx);
        cx.notify();
    }
    fn toggle_start_at_login(&mut self, cx: &mut Context<Self>) {
        self.cfg.start_at_login = !self.cfg.start_at_login;
        if let Err(error) = self.cfg.save() {
            self.status = error.to_string();
        }
        // Development builds never touch the login items.
        if !cfg!(debug_assertions)
            && let Err(error) = autostart::set(self.cfg.start_at_login)
        {
            self.status = error.to_string();
        }
        cx.notify();
    }
    fn toggle_deployer_mode(&mut self, cx: &mut Context<Self>) {
        self.cfg.deployer_mode = !self.cfg.deployer_mode;
        if let Err(error) = self.cfg.save() {
            self.status = error.to_string();
        }
        self.sync_notices(cx);
        self.refresh_pending(cx);
        cx.notify();
    }
    fn mark_notice(&mut self, key: &str, kind_hint: Option<NoticeKind>, cx: &mut Context<Self>) {
        let Some(notice) = self.notices.iter().find(|notice| notice.key == key) else {
            return;
        };
        if kind_hint.is_some_and(|kind| kind != notice.kind) {
            return;
        }
        let item = (notice.key.clone(), notice.kind, notice.row.clone());
        self.mark_rows(vec![item], String::new(), cx);
    }
    /// Mark several rows one after another in a single background task. The
    /// comment is only sent with Deployed Status updates.
    fn mark_rows(
        &mut self,
        items: Vec<(String, NoticeKind, PendingRow)>,
        comment: String,
        cx: &mut Context<Self>,
    ) {
        if self.cfg.url.is_empty() {
            return;
        }
        let items: Vec<_> = items
            .into_iter()
            .filter(|(key, _, _)| !self.notice_busy.contains(key))
            .collect();
        if items.is_empty() {
            return;
        }
        for (key, _, _) in &items {
            self.notice_busy.insert(key.clone());
            self.notice_errors.remove(key);
        }
        let url = self.cfg.url.clone();
        let task = cx.background_executor().spawn(async move {
            items
                .into_iter()
                .map(|(key, kind, row)| {
                    let result = match kind {
                        NoticeKind::Deploy => mark_deployed(&url, &row, &comment),
                        NoticeKind::Check => mark_checked(&url, &row),
                    };
                    (key, kind, row, result)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            let _ = this.update(cx, |s, cx| {
                for (key, kind, row, result) in results {
                    s.finish_notice_action(&key, kind, &row, result, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn finish_notice_action(
        &mut self,
        key: &str,
        kind: NoticeKind,
        row: &PendingRow,
        result: Result<StatusUpdate>,
        cx: &mut Context<Self>,
    ) {
        self.notice_busy.remove(key);
        match result {
            Ok(update) => {
                for pending in &mut self.pending {
                    if pending.sheet == row.sheet && pending.row == row.row {
                        pending.deployed_status = update.deployed_status.clone();
                        pending.check_status = update.check_status.clone();
                    }
                }
                self.notice_errors.remove(key);
                self.notice_selected.remove(key);
                if self.shown_toasts.remove(key) {
                    notify::remove(key);
                }
                self.status = match kind {
                    NoticeKind::Deploy => "Marked Deployed Status as Done.".into(),
                    NoticeKind::Check => "Marked Check Status as Done.".into(),
                };
                self.sync_notices(cx);
                self.refresh_pending(cx);
            }
            Err(error) => {
                self.notice_errors
                    .insert(key.to_string(), format!("{error}"));
                self.refresh_pending(cx);
            }
        }
    }
    /// Rows for the Pending work page, independent of popup dismissals.
    fn page_rows(&self, kind: NoticeKind, cx: &App) -> Vec<(String, PendingRow)> {
        let identity = normalized_name(&self.notification_identity(cx));
        self.pending
            .iter()
            .filter(|row| {
                let deployed = status_done(&row.deployed_status);
                match kind {
                    NoticeKind::Deploy => {
                        self.cfg.deployer_mode
                            && !deployed
                            && targets_deployer(row, &self.cfg.deployer_handle)
                    }
                    NoticeKind::Check => {
                        deployed
                            && !status_done(&row.check_status)
                            && !identity.is_empty()
                            && normalized_name(&row.deployer_name) == identity
                    }
                }
            })
            .map(|row| (notice_key(kind, row), row.clone()))
            .collect()
    }
    /// Clear submission-specific fields so the next deployment starts fresh.
    fn start_new_record(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        self.success = None;
        self.tags.clear();
        self.picks[0].clear();
        self.picks[2].clear();
        self.build_manual = false;
        self.set(3, date("today")?, w, cx);
        self.set(4, String::new(), w, cx);
        self.check_build(cx);
        Ok(())
    }
    fn update_summary(&self) -> String {
        match &self.update {
            UpdateState::Idle => {
                if update::install_enabled() {
                    "Updates are checked automatically at launch.".into()
                } else {
                    "Automatic update installs are off in development builds.".into()
                }
            }
            UpdateState::Checking => "Checking for updates…".into(),
            UpdateState::UpToDate { latest } => {
                format!("Up to date. Latest release is v{latest}.")
            }
            UpdateState::Available { version, page_url } => format!(
                "Version v{version} is available from {page_url}. Automatic installs are off in development builds."
            ),
            UpdateState::Installing { version } => {
                format!("Downloading and installing v{version}…")
            }
            UpdateState::Ready { version } => format!(
                "Version v{version} is installed and will start automatically next launch. Restart to use it now."
            ),
            UpdateState::Failed {
                version,
                page_url,
                error,
            } => match (version, page_url) {
                (Some(v), Some(url)) => {
                    format!("Update to v{v} failed: {error} Download it manually from {url}")
                }
                (Some(v), None) => format!("Update to v{v} failed: {error}"),
                _ => format!("Update check failed: {error}"),
            },
        }
    }
    fn update_chip(&self, cx: &Context<Self>) -> Option<AnyElement> {
        match &self.update {
            UpdateState::Installing { version } => Some(
                row()
                    .flex_none()
                    .child(Icon::new(I::LoaderCircle).size(px(14.)))
                    .child(label(&format!("Updating to v{version}…")).text_xs())
                    .into_any_element(),
            ),
            UpdateState::Ready { version } => Some(
                self.btn(
                    "restart-update",
                    format!("Restart for v{version}"),
                    Action::Restart,
                    true,
                    cx,
                )
                .into_any_element(),
            ),
            UpdateState::Available { version, .. } => Some(
                label(&format!("Update v{version} available"))
                    .text_xs()
                    .flex_none()
                    .into_any_element(),
            ),
            _ => None,
        }
    }
    fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if !matches!(
            self.update,
            UpdateState::Idle
                | UpdateState::UpToDate { .. }
                | UpdateState::Available { .. }
                | UpdateState::Failed { .. }
        ) {
            return;
        }
        self.update = UpdateState::Checking;
        cx.notify();
        cx.spawn(async move |this, cx| {
            run_update(this, cx).await;
        })
        .detach();
    }
    fn start_auto_update(&mut self, cx: &mut Context<Self>) {
        if !update::install_enabled() {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                let proceed = this
                    .update(cx, |s, cx| {
                        if !matches!(
                            s.update,
                            UpdateState::Idle
                                | UpdateState::UpToDate { .. }
                                | UpdateState::Failed { .. }
                        ) {
                            return false;
                        }
                        s.update = UpdateState::Checking;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !proceed {
                    break;
                }
                run_update(this.clone(), cx).await;
                let stop = this
                    .update(cx, |s, _| {
                        matches!(
                            s.update,
                            UpdateState::Ready { .. }
                                | UpdateState::Failed {
                                    version: Some(_),
                                    ..
                                }
                        )
                    })
                    .unwrap_or(true);
                if stop {
                    break;
                }
                cx.background_executor().timer(update::CHECK_INTERVAL).await;
            }
        })
        .detach();
    }
    fn set(&self, i: usize, v: String, w: &mut Window, cx: &mut Context<Self>) {
        self.fields[i].update(cx, |s, cx| s.set_value(v, w, cx))
    }
    fn val(&self, i: usize, cx: &App) -> String {
        self.fields[i].read(cx).value().trim().to_string()
    }
    fn load_icons(&self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        let task = cx.background_executor().spawn(async move {
            paths
                .into_iter()
                .map(|p| {
                    let icon = icons::find(&p);
                    (p, icon)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let icons = task.await;
            let _ = this.update(cx, |s, cx| {
                s.icons.extend(icons);
                cx.notify()
            });
        })
        .detach();
    }
    fn project_icon(&self, path: &Path) -> AnyElement {
        let fallback = || {
            Icon::new(I::Folder)
                .size(px(16.))
                .text_color(rgb(0xa1a1aa))
                .into_any_element()
        };
        if let Some(Some(file)) = self.icons.get(path) {
            return img(file.clone())
                .size(px(18.))
                .flex_none()
                .rounded_sm()
                .object_fit(ObjectFit::Contain)
                .with_fallback(fallback)
                .into_any_element();
        }
        fallback()
    }
    /// Re-check whether the selected commit ignores dist/build. Runs Git off
    /// the UI thread and drops stale answers; manual choices are never replaced.
    fn check_build(&mut self, cx: &mut Context<Self>) {
        if self.build_manual {
            return;
        }
        let Some(repo) = self.repo.as_ref() else {
            return;
        };
        let root = repo.root.clone();
        let Some(hash) = repo.commits.get(self.selected).map(|c| c.hash.clone()) else {
            return;
        };
        self.build_serial = self.build_serial.wrapping_add(1);
        let serial = self.build_serial;
        if let Some(ignored) = cached_outputs_ignored(&root, &hash) {
            self.picks[2] = if ignored { "Yes".into() } else { "No".into() };
            return;
        }
        let (task_root, task_hash) = (root.clone(), hash.clone());
        let task = cx
            .background_executor()
            .spawn(async move { outputs_ignored(&task_root, &task_hash).unwrap_or(false) });
        cx.spawn(async move |this, cx| {
            let ignored = task.await;
            let _ = this.update(cx, |s, cx| {
                if serial != s.build_serial || s.build_manual {
                    return;
                }
                let same = s.repo.as_ref().is_some_and(|r| {
                    r.root == root && r.commits.get(s.selected).is_some_and(|c| c.hash == hash)
                });
                if !same {
                    return;
                }
                s.picks[2] = if ignored { "Yes".into() } else { "No".into() };
                cx.notify();
            });
        })
        .detach();
    }
    fn work(
        &mut self,
        label: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
        job: impl FnOnce() -> Result<Done> + Send + 'static,
    ) {
        self.busy = true;
        self.status = label.into();
        let task = cx.background_executor().spawn(async move { job() });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.busy = false;
                s.status.clear();
                if let Err(e) = result.and_then(|d| s.finish(d, w, cx)) {
                    s.status = format!("{e}");
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn finish(&mut self, d: Done, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        match d {
            Done::Connected => self.status = "Connected. The sheet accepted the team key.".into(),
            Done::Loaded(r) => {
                if let Some(old) = &self.repo {
                    self.drafts.insert(
                        (old.root.clone(), old.reference.clone()),
                        Draft {
                            values: std::array::from_fn(|i| self.val(i, cx)),
                            picks: self.picks.clone(),
                            hash: self
                                .missing_hash
                                .take()
                                .unwrap_or_else(|| old.commits[self.selected].hash.clone()),
                            branch: old.branch.clone(),
                            build_manual: self.build_manual,
                        },
                    );
                }
                if !self.cfg.repos.contains(&r.root) {
                    self.cfg.repos.insert(0, r.root.clone());
                    self.cfg.repos.truncate(10);
                }
                let [project, user, side] =
                    self.cfg.defaults.get(&r.root).cloned().unwrap_or_else(|| {
                        [
                            r.root
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into(),
                            r.user.clone(),
                            String::new(),
                        ]
                    });
                let mut values = [
                    project,
                    r.branch.clone(),
                    user,
                    date("today")?,
                    String::new(),
                ];
                self.picks = Default::default();
                self.build_manual = false;
                self.build_serial = self.build_serial.wrapping_add(1);
                if choices(&self.cfg.sides).any(|v| v == side) {
                    self.picks[1] = side
                }
                self.selected = 0;
                self.missing_hash = None;
                if let Some(d) = self.drafts.remove(&(r.root.clone(), r.reference.clone())) {
                    if d.branch == r.branch {
                        if let Some(index) = r.commits.iter().position(|c| c.hash == d.hash) {
                            self.selected = index;
                        } else {
                            self.missing_hash = Some(d.hash);
                        }
                        {
                            values = d.values;
                            self.picks = d.picks;
                            self.build_manual = d.build_manual;
                            for (i, list) in [&self.cfg.environments, &self.cfg.sides]
                                .into_iter()
                                .enumerate()
                            {
                                if !choices(list).any(|s| s == self.picks[i]) {
                                    self.picks[i].clear()
                                }
                            }
                        }
                    }
                }
                for (i, v) in values.into_iter().enumerate() {
                    self.set(i, v, w, cx)
                }
                if !self.icons.contains_key(&r.root) {
                    self.load_icons(vec![r.root.clone()], cx)
                }
                self.repo = Some(r);
                if !self.build_manual {
                    self.picks[2].clear();
                    self.check_build(cx);
                }
                self.settings = false;
                self.list_page = None;
                self.review = None;
                self.success = None;
                self.cfg.save()?;
                self.sync_notices(cx);
                self.refresh_pending(cx);
            }
            Done::Checked(r) => self.review = Some(r),
            Done::Logged(v) => {
                if v["ok"] == true {
                    self.success = Some(v);
                    self.review = None;
                    self.refresh_pending(cx);
                } else {
                    let d = &v["duplicate"];
                    self.review.as_mut().unwrap().duplicate = Some(format!(
                        "Already logged in {} · row {}. Add another record?",
                        d["sheet"].as_str().unwrap_or("sheet"),
                        d["row"]
                    ))
                }
            }
        }
        Ok(())
    }
    fn act(&mut self, a: Action, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        if matches!(
            a,
            Action::Browse
                | Action::OpenPath
                | Action::Load(_)
                | Action::Branch(_, _)
                | Action::Choose(_)
                | Action::Review
        ) {
            self.list_page = None;
        }
        if self.busy
            || (self.loading.is_some() && !matches!(a, Action::Load(_) | Action::Restart))
            || (matches!(a, Action::Browse | Action::OpenPath)
                && (self.settings || self.review.is_some()))
        {
            return Ok(());
        }
        self.status.clear();
        match a {
            Action::Browse => {
                // GPUI's Windows thread pool uses MTA. The shell dialog needs its own STA.
                self.busy = true;
                self.status = "Choosing folder…".into();
                let picker = rfd::AsyncFileDialog::new()
                    .set_parent(&DialogOwner(w))
                    .set_title("Choose a workspace, repository or subfolder")
                    .pick_folder();
                cx.spawn_in(w, async move |this, cx| {
                    let folder = picker.await;
                    let _ = this.update_in(cx, |s, w, cx| {
                        s.busy = false;
                        s.status.clear();
                        if let Some(folder) = folder {
                            if let Err(e) = s.act(Action::Load(folder.path().to_owned()), w, cx) {
                                s.status = e.to_string();
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            Action::OpenPath => {
                let raw = self.val(10, cx);
                let path = raw.trim_matches('"');
                ensure!(
                    !path.is_empty(),
                    "Paste a repository or subfolder path first."
                );
                return self.act(Action::Load(path.into()), w, cx);
            }
            Action::Load(_) | Action::Branch(_, _) => {
                let (p, reference) = match a {
                    Action::Branch(p, r) => (p, Some(r)),
                    Action::Load(p) => (p, None),
                    _ => unreachable!(),
                };
                if self.success.is_some() {
                    self.start_new_record(w, cx)?;
                }
                self.picking_branch = None;
                let n = self.cfg.count;
                self.serial += 1;
                let serial = self.serial;
                self.build_serial = self.build_serial.wrapping_add(1);
                self.loading = Some(p.clone());
                let task = cx.background_executor().spawn(async move {
                    match reference {
                        Some(r) => open_branch(&p, n, Some(&r)).map(Selection::Repository),
                        None => discover(&p, n),
                    }
                });
                cx.spawn_in(w, async move |this, cx| {
                    let result = task.await;
                    let _ = this.update_in(cx, |s, w, cx| {
                        if serial != s.serial {
                            return;
                        }
                        s.loading = None;
                        let outcome = result.and_then(|selection| match selection {
                            Selection::Repository(r) => s.finish(Done::Loaded(r), w, cx),
                            Selection::Workspace(dir, projects) => {
                                s.load_icons(projects.clone(), cx);
                                s.projects = projects;
                                s.cfg.workspace = Some(dir);
                                s.set(11, String::new(), w, cx);
                                s.cfg.save()?;
                                Ok(())
                            }
                        });
                        if let Err(e) = outcome {
                            s.status = e.to_string()
                        }
                        cx.notify();
                    });
                })
                .detach()
            }
            Action::Choose(i) => {
                if self.success.is_some() {
                    self.start_new_record(w, cx)?;
                }
                self.selected = i;
                self.missing_hash = None;
                if !self.build_manual {
                    self.picks[2].clear();
                    self.check_build(cx);
                }
            }
            Action::Pick(i, v) => {
                if i == 3 {
                    self.review.as_mut().unwrap().install = v
                } else {
                    if i == 2 {
                        self.build_manual = true;
                    }
                    self.picks[i] = v
                }
            }
            Action::Settings => {
                self.picking_branch = None;
                self.review = None;
                self.settings = true;
                // Fresh inputs start unscrolled with the cursor at the start;
                // set_value on a laid-out input leaves long values scrolled off.
                for i in [5, 6, 7, 8, 9, 13, 14, 16] {
                    let value = if matches!(i, 6 | 13) {
                        String::new()
                    } else {
                        Self::field_value(&self.cfg, i)
                    };
                    self.fields[i] = Self::new_field(i, value, w, cx);
                }
                // Focus the Web app URL.
                self.fields[5].update(cx, |f, cx| f.focus(w, cx));
            }
            Action::Back => {
                if !self.settings {
                    self.list_page = None;
                }
                self.settings = false;
                self.review = None;
                self.set(6, String::new(), w, cx)
            }
            Action::Save | Action::Test => {
                let url = self.val(5, cx);
                let key = self.val(6, cx);
                let entry = credential(&url)?;
                let env = self.val(7, cx);
                let sides = self.val(8, cx);
                let n = self.val(9, cx).parse::<usize>().unwrap_or(0);
                let notify_name = self.val(14, cx);
                let handle = self
                    .val(16, cx)
                    .trim()
                    .trim_start_matches('@')
                    .to_lowercase();
                ensure!(
                    handle.is_empty() || DEPLOYERS.iter().any(|d| d.to_lowercase() == handle),
                    "Deployer tag must be khantil, ronak or yash (or blank)."
                );
                ensure!(
                    (5..=200).contains(&n)
                        && choices(&env).next().is_some()
                        && choices(&sides).next().is_some(),
                    "Enter environments, sides and a commit count from 5 to 200."
                );
                if !key.is_empty() {
                    entry.set_password(&key)?
                } else {
                    ensure!(
                        entry.get_password().is_ok(),
                        "Enter a team key for this web app."
                    )
                }
                self.set(6, String::new(), w, cx);
                self.cfg.url = url.clone();
                self.cfg.environments = env;
                self.cfg.sides = sides;
                self.cfg.count = n;
                self.cfg.notify_name = notify_name;
                self.cfg.deployer_handle = handle;
                self.cfg.save()?;
                self.sync_notices(cx);
                self.refresh_pending(cx);
                for (i, list) in [&self.cfg.environments, &self.cfg.sides]
                    .into_iter()
                    .enumerate()
                {
                    if !choices(list).any(|v| v == self.picks[i]) {
                        self.picks[i].clear()
                    }
                }
                if matches!(a, Action::Test) {
                    self.work("Testing connection…", w, cx, move || {
                        last(&url, "", "")?;
                        Ok(Done::Connected)
                    })
                } else {
                    self.settings = false;
                    self.status = "Connection saved.".into()
                }
            }
            Action::Day(s) => self.set(3, date(&s)?, w, cx),
            Action::Review => {
                self.picking_branch = None;
                let r = self.repo.as_ref().unwrap();
                ensure!(
                    self.missing_hash.is_none(),
                    "Choose a commit from the refreshed history."
                );
                let reference = r.reference.clone();
                let c = r.commits[self.selected].clone();
                let root = r.root.clone();
                let project = self.val(0, cx);
                let branch = if r.branch.is_empty() {
                    self.val(1, cx)
                } else {
                    r.branch.clone()
                };
                let user = self.val(2, cx);
                ensure!(
                    !project.is_empty()
                        && !branch.is_empty()
                        && !user.is_empty()
                        && self.picks.iter().all(|v| !v.is_empty()),
                    "Enter project, branch and deployer, then select environment, side and build on server."
                );
                let notes = tagged_notes(&self.tags, &self.val(4, cx));
                ensure!(
                    !tags_in(&notes).is_empty(),
                    "Tag at least one deployer (@khantil, @ronak or @yash)."
                );
                let url = self.cfg.url.clone();

                let record = json!({
                 "project": project,
                 "branch": branch,
                 "deployerName": user,
                 "environment": self.picks[0],
                 "frontendBackend": self.picks[1],
                 "buildRequired": self.picks[2],
                 "commitId": c.short,
                 "additionalComments": notes,
                 "toBeDeployedOn": date(&self.val(3,cx))?,
                 "requestDate": date("today")?
                });
                self.cfg
                    .defaults
                    .insert(root.clone(), [project, user, self.picks[1].clone()]);
                self.cfg.save()?;
                self.work(
                    "Checking remote branches and last sheet record…",
                    w,
                    cx,
                    move || {
                        validate_selection(&root, &reference, &c)?;
                        Ok(Done::Checked(review(root, c, url, record)?))
                    },
                )
            }
            Action::Submit => {
                ensure!(
                    !self.cfg.url.is_empty(),
                    "Choose Edit, then set up Connection."
                );
                let repo = self.repo.as_ref().unwrap();
                let root = repo.root.clone();
                let reference = repo.reference.clone();
                let c = repo.commits[self.selected].clone();
                let url = self.cfg.url.clone();
                let payload = self.review.as_mut().unwrap().submission()?;
                self.work("Writing to Google Sheets…", w, cx, move || {
                    validate_selection(&root, &reference, &c)?;
                    let v = call(&url, payload)
                        .map_err(|e| anyhow::anyhow!("{e}. Check the sheet before retrying."))?;
                    Ok(Done::Logged(v))
                })
            }
            Action::Sheet => {
                let url = self.success.as_ref().unwrap()["url"].as_str().unwrap_or("");
                open_sheet(url, cx)?
            }
            Action::New => {
                self.list_page = None;
                self.start_new_record(w, cx)?
            }
            Action::CheckUpdate => {
                self.check_for_updates(cx);
            }
            Action::Restart => {
                update::restart()?;
                background::begin_quit();
                cx.quit();
            }
            Action::ToggleDeployerMode => self.toggle_deployer_mode(cx),
            Action::ToggleStartAtLogin => self.toggle_start_at_login(cx),
            Action::MarkNotice(key) => self.mark_notice(&key, None, cx),
            Action::DismissNotice(key) => self.dismiss_notice(&key, cx),
            Action::OpenNotices | Action::OpenRequests => {
                self.list_page = Some(if matches!(a, Action::OpenRequests) {
                    ListPage::Requests
                } else {
                    ListPage::Work
                });
                self.settings = false;
                self.review = None;
                self.notices_open = false;
                self.refresh_pending(cx);
            }
            Action::OpenAgents => {
                self.list_page = Some(ListPage::Agents);
                self.settings = false;
                self.review = None;
                self.notices_open = false;
                self.status.clear();
                self.refresh_agents();
            }
            Action::SetAgent(i, on) => {
                let exe = update::running_exe()?;
                let agent = self.agents.get(i).context("Refresh the list.")?.0.clone();
                let result = agents::set(&agent, on.then_some(exe.as_path()));
                self.refresh_agents();
                result?;
                self.status = format!(
                    "{} {}. Restart it to apply.",
                    agent.name,
                    if on { "connected" } else { "disconnected" }
                );
            }
            Action::CopyMcp => {
                let snippet = agents::snippet(&update::running_exe()?);
                cx.write_to_clipboard(ClipboardItem::new_string(snippet));
                self.status = "MCP setup copied.".into();
            }
            Action::RequestTab(mine) => self.requests_mine = mine,
            Action::OpenRow(url) => open_sheet(&url, cx)?,
            Action::Tag(name) => {
                if !self.tags.remove(&name) {
                    self.tags.insert(name);
                }
            }
            Action::NoticeTab(kind) => self.notice_tab = kind,
            Action::RefreshNotices => self.refresh_pending(cx),
            Action::MarkSelected => {
                let kind = self.notice_tab;
                let items: Vec<_> = self
                    .page_rows(kind, cx)
                    .into_iter()
                    .filter(|(key, _)| self.notice_selected.contains(key))
                    .map(|(key, row)| (key, kind, row))
                    .collect();
                let comment = if kind == NoticeKind::Deploy {
                    self.val(15, cx)
                } else {
                    String::new()
                };
                if !items.is_empty() {
                    self.mark_rows(items, comment, cx);
                    if kind == NoticeKind::Deploy {
                        self.set(15, String::new(), w, cx);
                    }
                }
            }
        }
        Ok(())
    }
    fn btn(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        a: Action,
        on: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let icon = match &a {
            Action::Browse => Some(I::FolderOpen),
            Action::Settings => Some(I::Settings2),
            Action::Review => Some(I::ArrowRight),
            Action::Load(_) | Action::Branch(_, _) => Some(I::Redo2),
            Action::Sheet | Action::OpenRow(_) => Some(I::ExternalLink),
            Action::Submit => Some(I::Check),
            Action::Restart => Some(I::ArrowUp),
            Action::CheckUpdate => Some(I::Redo2),
            Action::ToggleDeployerMode => Some(I::Bell),
            Action::ToggleStartAtLogin => Some(I::Check),
            Action::MarkNotice(_) | Action::MarkSelected => Some(I::Check),
            Action::OpenNotices => Some(I::Bell),
            Action::RefreshNotices => Some(I::Redo2),
            Action::DismissNotice(_) | Action::SetAgent(_, false) => Some(I::Close),
            Action::SetAgent(_, true) => Some(I::Check),
            Action::Pick(_, _) | Action::Tag(_) if on => Some(I::Check),
            _ => None,
        };
        let active = on && matches!(a, Action::Pick(_, _) | Action::Tag(_));
        let light = on && !active;
        row()
            .id(id.into())
            .flex_none()
            .justify_center()
            .gap_1p5()
            .h(px(34.))
            .px_3()
            .rounded_md()
            .border_1()
            .border_color(rgb(if light {
                0xfafafa
            } else if active {
                0x65656d
            } else {
                0x343438
            }))
            .text_sm()
            .font_weight(FontWeight::MEDIUM)
            .bg(rgb(if light {
                0xfafafa
            } else if active {
                0x303034
            } else {
                0x151517
            }))
            .text_color(rgb(if light { 0x18181b } else { 0xf4f4f5 }))
            .when(!self.busy && self.loading.is_none(), |b| {
                b.cursor_pointer()
                    .hover(|x| x.bg(rgb(if light { 0xe4e4e7 } else { 0x27272a })))
            })
            .when_some(icon, |b, i| b.child(Icon::new(i).size(px(15.))))
            .child(label.into())
            .on_click(cx.listener(move |s, _, w, cx| {
                if !matches!(
                    &a,
                    Action::MarkNotice(_)
                        | Action::DismissNotice(_)
                        | Action::NoticeTab(_)
                        | Action::MarkSelected
                        | Action::RefreshNotices
                ) {
                    s.notices_open = false;
                }
                if let Err(e) = s.act(a.clone(), w, cx) {
                    s.status = e.to_string()
                }
                cx.notify()
            }))
    }
    fn field(&self, i: usize, name: &str) -> Div {
        col()
            .flex_1()
            .min_w_0()
            .w_full()
            .gap_1()
            .child(caption(name))
            // A definite width keeps the text element from measuring 0px wide,
            // which scrolls every typed character out of view.
            .child(Input::new(&self.fields[i]).w_full().disabled(self.busy))
    }
    fn options(&self, i: usize, title: &str, values: &str, cx: &Context<Self>) -> Div {
        let current = if i == 3 {
            &self.review.as_ref().unwrap().install
        } else {
            &self.picks[i]
        };
        col()
            .gap_2()
            .child(caption(title))
            .child(
                row()
                    .flex_wrap()
                    .children(choices(values).enumerate().map(|(n, v)| {
                        self.btn(
                            format!("opt{i}-{n}"),
                            v.to_owned(),
                            Action::Pick(i, v.into()),
                            v == current,
                            cx,
                        )
                    })),
            )
    }
    fn branch_button(&self, id: &'static str, repo: &Repo, cx: &Context<Self>) -> AnyElement {
        use gpui_component::{button::Button, popover::Popover};
        let trigger = Button::new(id).w_full().h(px(34.)).child(
            row()
                .w_full()
                .child(Icon::new(I::SquareTerminal).size(px(15.)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(branch_label(&repo.reference).to_owned()),
                )
                .child(Icon::new(I::ChevronsUpDown).size(px(14.))),
        );
        if self.settings || self.review.is_some() || self.busy || self.loading.is_some() {
            return trigger.into_any_element();
        }
        let open = self.picking_branch == Some(id);
        let popup = Popover::new(SharedString::from(format!("{id}-popover")))
            .trigger(trigger)
            .anchor(if id == "form-branch" {
                Corner::TopRight
            } else {
                Corner::TopLeft
            })
            .open(open)
            .on_open_change(cx.listener(move |s, shown: &bool, w, cx| {
                if *shown {
                    s.picking_branch = Some(id);
                    s.set(12, String::new(), w, cx);
                } else if s.picking_branch == Some(id) {
                    s.picking_branch = None
                }
                cx.notify();
            }));
        if !open {
            return popup.into_any_element();
        }
        popup.child(self.branch_menu(repo, cx)).into_any_element()
    }
    fn branch_menu(&self, repo: &Repo, cx: &Context<Self>) -> Div {
        let q = self.val(12, cx).to_lowercase();
        let mut list = col()
            .id(SharedString::from(format!("branches-{q}")))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_2()
            .gap_1();
        let mut matches = 0;
        for (i, reference) in repo.branches.iter().enumerate() {
            let title = branch_label(reference);
            if !title.to_lowercase().contains(&q) {
                continue;
            }
            matches += 1;
            let active = reference == &repo.reference;
            let action = Action::Branch(repo.root.clone(), reference.clone());
            let kind = if i == 0 {
                "Current checkout"
            } else if reference.starts_with("refs/remotes/") {
                "Remote"
            } else {
                "Local"
            };
            list = list.child(
                row()
                    .id(("ref", i))
                    .flex_none()
                    .px_2()
                    .py_2()
                    .rounded_md()
                    .bg(rgb(if active { 0x28282d } else { 0x0e0e10 }))
                    .cursor_pointer()
                    .hover(|h| h.bg(rgb(0x252528)))
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .child(caption(title))
                            .child(label(kind).text_xs()),
                    )
                    .when(active, |b| b.child(Icon::new(I::Check).size(px(14.))))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        let _ = s.act(action.clone(), w, cx);
                        cx.notify()
                    })),
            );
        }
        if matches == 0 {
            list = list.child(label("No matching branches").p_2())
        }
        col()
            .w(px(304.))
            .h(px(300.))
            .min_h_0()
            .child(
                div().px_3().pt_3().child(
                    Input::new(&self.fields[12])
                        .prefix(Icon::new(I::Search).size(px(14.)))
                        .cleanable(true),
                ),
            )
            .child(list)
    }
    fn panel(&self, cx: &Context<Self>) -> Div {
        let base = col().gap_4().w_full();
        if self.settings {
            let (check_label, check_action) = match &self.update {
                UpdateState::Ready { version } => {
                    (format!("Restart for v{version}"), Action::Restart)
                }
                UpdateState::Checking => ("Checking…".to_string(), Action::CheckUpdate),
                UpdateState::Installing { version } => {
                    (format!("Installing v{version}…"), Action::CheckUpdate)
                }
                _ => ("Check for updates".to_string(), Action::CheckUpdate),
            };
            return base.child(title("Connection")).child(label("Use your team’s Google Apps Script deployment. The key is stored in your system credential manager."))
 .child(self.field(5,"Web app URL")).child(self.field(6,"Team key")).child(self.field(7,"Environments · comma separated")).child(self.field(8,"Application sides · comma separated")).child(self.field(9,"Recent commits · 5 to 200, applied on refresh"))
 .child(self.field(16,"Your deployer tag · deployer mode"))
 .child(label("Set to khantil, ronak or yash. You are only notified of requests tagged to you; untagged requests, and requests tagged to someone else, notify no one. If blank, you receive no requests."))
 .child(self.field(14,"Your name · check-status notifications"))
 .child(label("Optional. Leave blank to use the Deployer field in the new-deployment form. Rows whose Deployer Name matches get a check reminder once Deployed Status is Done."))
 .when_some(self.pending_error.as_ref(), |b, error| b.child(warn(&format!("Notification sync failed: {error}"))))
 .child(row().child(self.btn("test","Save & test",Action::Test,true,cx)).child(self.btn("save","Save",Action::Save,false,cx)).child(self.btn("back","Back",Action::Back,false,cx)))
 .child(div().h(px(1.)).bg(rgb(LINE)))
 .child(caption("Background"))
 .child(label("Closing the window keeps Deployment Log running in the system tray (menu bar on macOS) so deployer notifications keep arriving. Choose Quit from the tray menu to exit. On Linux the tray needs a desktop that shows tray icons."))
 .child(row().child(self.btn("start-at-login", if self.cfg.start_at_login { "Start at login · On" } else { "Start at login · Off" }, Action::ToggleStartAtLogin, self.cfg.start_at_login, cx)))
 .child(label("Applied by installed release builds."))
 .child(div().h(px(1.)).bg(rgb(LINE)))
 .child(caption(&format!("Application updates · version {}", update::VERSION)))
 .child(label(&self.update_summary()))
 .child(row().child(self.btn("check-updates", check_label, check_action, false, cx)));
        }
        match self.list_page {
            Some(ListPage::Work) => return self.notices_page_view(base, cx),
            Some(ListPage::Requests) => return self.requests_page_view(base, cx),
            Some(ListPage::Agents) => return self.agents_page_view(base, cx),
            None => {}
        }
        if let Some(v) = &self.success {
            return base
                .child(title("Deployment logged"))
                .child(format!(
                    "{}  /  Row {}",
                    v["sheet"].as_str().unwrap_or("Google Sheets"),
                    v["row"]
                ))
                .child(
                    row()
                        .child(self.btn("sheet", "Open sheet", Action::Sheet, true, cx))
                        .child(self.btn("new", "New record", Action::New, false, cx)),
                );
        }
        if let Some(r) = &self.review {
            let mut body = base.child(title("Review deployment"));
            for (k, l) in [
                ("project", "Project"),
                ("branch", "Branch"),
                ("commitId", "Commit"),
                ("deployerName", "Deployer"),
                ("environment", "Environment"),
                ("frontendBackend", "Side"),
                ("buildRequired", "Build on server"),
                ("requestDate", "Requested"),
                ("toBeDeployedOn", "Deploy on"),
                ("additionalComments", "Notes"),
            ] {
                let v = r.record[k].as_str().unwrap_or("");
                if !v.is_empty() {
                    body = body.child(
                        row()
                            .child(label(l).w(px(135.)).flex_none())
                            .child(v.to_owned()),
                    )
                }
            }
            return body
                .child(self.options(3, "Install packages?", "Yes,No", cx))
                .child(label(&r.hint))
                .when(!r.warning.is_empty(), |b| b.child(warn(&r.warning)))
                .when_some(r.duplicate.as_ref(), |b, d| b.child(warn(d)))
                .child(
                    row()
                        .child(self.btn("edit", "Edit", Action::Back, false, cx))
                        .child(self.btn(
                            "submit",
                            if self.cfg.url.is_empty() {
                                "Set up connection"
                            } else if r.duplicate.is_some() {
                                "Add duplicate anyway"
                            } else if !r.warning.is_empty() {
                                "Log anyway"
                            } else {
                                "Log deployment"
                            },
                            if self.cfg.url.is_empty() {
                                Action::Settings
                            } else {
                                Action::Submit
                            },
                            true,
                            cx,
                        )),
                );
        }
        if let Some(repo) = &self.repo {
            let c = &repo.commits[self.selected];
            return base
                .gap_5()
                .child(col().gap_1().child(title("New deployment")).child(label(
                    "Review the details before adding a row to Google Sheets.",
                )))
                .child(
                    row()
                        .p_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(LINE))
                        .bg(rgb(0x161618))
                        .when(self.missing_hash.is_none(), |b|b.child(dot(0x34d399)).child(hash(&c.short)).child(div().flex_1().truncate().child(c.subject.clone())))
                        .when_some(self.missing_hash.as_ref(), |b,id|b.child(warn(&format!("{} left the visible history. Your draft is saved. Choose a commit.",&id[..7])))),
                )
                .child(row().gap_3().child(self.field(0, "Project")).child(
                    if repo.branch.is_empty() {
                        self.field(1, "Branch")
                    } else {
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(caption("Branch"))
                            .child(self.branch_button("form-branch", repo, cx))
                    },
                ))
                .child(self.field(2, "Deployer"))
                .child(div().h(px(1.)).bg(rgb(LINE)))
                .child(self.options(0, "Environment", &self.cfg.environments, cx))
                .child(
                    row()
                        .flex_wrap()
                        .gap_5()
                        .child(self.options(1, "Application side", &self.cfg.sides, cx))
                        .child(self.options(2, "Build on server", "Yes,No", cx)),
                )
                .child(
                    row()
                        .items_end()
                        .child(self.field(3, "Deploy on · optional"))
                        .child(self.btn("today", "Today", Action::Day("today".into()), false, cx))
                        .child(self.btn(
                            "tomorrow",
                            "Tomorrow",
                            Action::Day("tomorrow".into()),
                            false,
                            cx,
                        )),
                )
                .child(self.field(4, "Additional comments · optional"))
                .child(
                    col()
                        .gap_2()
                        .child(caption("Tag deployer · required, only tagged deployers are notified"))
                        .child(row().flex_wrap().children(DEPLOYERS.iter().map(|d| {
                            self.btn(
                                format!("tag-{d}"),
                                format!("@{}", d.to_lowercase()),
                                Action::Tag((*d).to_string()),
                                self.tags.contains(*d),
                                cx,
                            )
                        }))),
                )
                .child(row().justify_end().child(self.btn(
                    "review",
                    "Review deployment",
                    Action::Review,
                    true,
                    cx,
                )));
        }
        let has_projects = !self.projects.is_empty() || !self.cfg.repos.is_empty();
        base.items_center()
            .pt_16()
            .child(
                div()
                    .p_4()
                    .rounded_xl()
                    .bg(rgb(0x202023))
                    .border_1()
                    .border_color(rgb(0x343438))
                    .child(Icon::new(I::FolderOpen).size(px(30.))),
            )
            .child(title(if has_projects {
                "Select a repository"
            } else {
                "Open your projects"
            }))
            .child(
                label(if has_projects {
                    "Choose a project on the left to see its commits and start a deployment."
                } else {
                    "Choose a Git repository or a parent folder containing several projects."
                })
                .max_w(px(370.))
                .text_center(),
            )
            .when(!has_projects, |b| {
                b.child(self.btn("start", "Choose folder", Action::Browse, true, cx))
            })
    }
    fn notification_bell(&self, cx: &Context<Self>) -> Stateful<Div> {
        let count = self.notices.len();
        let open = self.notices_open;
        let has_notices = count > 0;
        row()
            .id("notification-bell")
            .flex_none()
            .relative()
            .items_center()
            .justify_center()
            .h(px(34.))
            .min_w(px(34.))
            .px_2()
            .gap_1p5()
            .rounded_md()
            .border_1()
            .border_color(rgb(if open {
                0x65656d
            } else if has_notices {
                0x4a4331
            } else {
                0x343438
            }))
            .bg(rgb(if open { 0x303034 } else { 0x151517 }))
            .text_color(rgb(if has_notices { 0xfafafa } else { 0xa1a1aa }))
            .cursor_pointer()
            .hover(|x| x.bg(rgb(0x27272a)))
            .child(Icon::new(I::Bell).size(px(16.)))
            .when(has_notices, |b| {
                b.child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(0xfbbf24))
                        .child(if count > 9 {
                            "9+".to_string()
                        } else {
                            count.to_string()
                        }),
                )
            })
            .on_click(cx.listener(|s, _, _, cx| {
                s.notices_open = !s.notices_open;
                cx.notify();
            }))
    }
    fn notifications_overlay(&self, cx: &Context<Self>) -> Div {
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("notifications-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, _, _, cx| {
                            s.notices_open = false;
                            cx.notify();
                        }),
                    ),
            )
            .child(self.notifications_panel(cx))
    }
    fn notifications_panel(&self, cx: &Context<Self>) -> Stateful<Div> {
        let count = self.notices.len();
        let mut list = col()
            .id("notifications-list")
            .p_3()
            .gap_2()
            .max_h(px(440.))
            .overflow_y_scroll();
        if self.notices.is_empty() {
            list = list.child(
                col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .px_4()
                    .py_8()
                    .child(
                        row()
                            .justify_center()
                            .size(px(42.))
                            .rounded_full()
                            .bg(rgb(0x1b1b21))
                            .border_1()
                            .border_color(rgb(0x2e2e37))
                            .child(Icon::new(I::Bell).size(px(18.)).text_color(rgb(0x8b8b98))),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(0xe4e4e7))
                            .child("You're all caught up"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(0x8b8b98))
                            .text_center()
                            .child(
                                "New deployment requests and check reminders will show up here.",
                            ),
                    ),
            );
        } else {
            for notice in &self.notices {
                list = list.child(self.notification_card(notice, cx));
            }
        }
        col()
            .id("notifications-panel")
            .absolute()
            .top(px(66.))
            .right(px(20.))
            .w(px(560.))
            .max_h(px(520.))
            .occlude()
            .overflow_hidden()
            .rounded_xl()
            .bg(rgb(0x121216))
            .border_1()
            .border_color(rgb(0x2e2e37))
            .shadow_lg()
            .child(
                row()
                    .flex_none()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .border_b_1()
                    .border_color(rgb(0x24242a))
                    .child(
                        row()
                            .flex_none()
                            .justify_center()
                            .size(px(26.))
                            .rounded_md()
                            .bg(rgb(0x1c1c22))
                            .border_1()
                            .border_color(rgb(0x2e2e37))
                            .child(Icon::new(I::Bell).size(px(13.)).text_color(rgb(0xe4e4e7))),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(0xfafafa))
                            .child("Notifications"),
                    )
                    .when(count > 0, |b| {
                        b.child(
                            div()
                                .flex_none()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .rounded_full()
                                .px_2()
                                .py_0p5()
                                .bg(rgb(0x24242b))
                                .text_color(rgb(0xc4c4cc))
                                .child(format!("{count} pending")),
                        )
                    })
                    .child(div().flex_1())
                    .child(self.btn(
                        "notices-view-all",
                        "View all",
                        Action::OpenNotices,
                        false,
                        cx,
                    ))
                    .child(
                        row()
                            .id("notifications-close")
                            .flex_none()
                            .justify_center()
                            .size(px(26.))
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|x| x.bg(rgb(0x24242b)))
                            .child(Icon::new(I::Close).size(px(14.)).text_color(rgb(0x8b8b98)))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.notices_open = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(list)
    }
    fn notices_page_view(&self, base: Div, cx: &Context<Self>) -> Div {
        use gpui_component::checkbox::Checkbox;
        let kind = self.notice_tab;
        let rows = self.page_rows(kind, cx);
        let deploy_count = self.page_rows(NoticeKind::Deploy, cx).len();
        let check_count = self.page_rows(NoticeKind::Check, cx).len();
        let selected = rows
            .iter()
            .filter(|(key, _)| self.notice_selected.contains(key))
            .count();
        let all = !rows.is_empty() && selected == rows.len();
        let any_busy = rows.iter().any(|(key, _)| self.notice_busy.contains(key));
        let verb = match kind {
            NoticeKind::Deploy => "deployed",
            NoticeKind::Check => "checked",
        };
        let tab = |id: &'static str, text: String, k: NoticeKind| {
            self.btn(id, text, Action::NoticeTab(k), kind == k, cx)
        };
        let mut list = col().gap_2();
        if rows.is_empty() {
            let hint = match kind {
                NoticeKind::Deploy if !self.cfg.deployer_mode => {
                    "Turn on Deployer mode in the sidebar to see deployments waiting for you."
                }
                NoticeKind::Deploy => "No deployments are waiting.",
                NoticeKind::Check => {
                    "Nothing to confirm. Rows you requested appear here once they are deployed."
                }
            };
            list = list.child(label(hint));
        }
        for (key, pending_row) in &rows {
            let busy = self.notice_busy.contains(key);
            let checked = self.notice_selected.contains(key);
            let toggle_key = key.clone();
            let meta = [
                pending_row.environment.as_str(),
                pending_row.branch.as_str(),
                pending_row.deployer_name.as_str(),
                pending_row.request_date.as_str(),
            ]
            .into_iter()
            .filter(|x| !x.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
            list = list.child(
                row()
                    .items_start()
                    .gap_3()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(if checked { 0x65656d } else { LINE }))
                    .bg(rgb(0x151517))
                    .child(
                        Checkbox::new(SharedString::from(format!("sel-{key}")))
                            .checked(checked)
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if !s.notice_selected.remove(&toggle_key) {
                                    s.notice_selected.insert(toggle_key.clone());
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0xfafafa))
                                    .child(format!(
                                        "{} · {}",
                                        pending_row.project,
                                        if pending_row.commit_id.is_empty() {
                                            "no commit".to_string()
                                        } else {
                                            pending_row.commit_id.chars().take(7).collect()
                                        }
                                    )),
                            )
                            .child(div().text_xs().text_color(rgb(0x8b8b98)).child(format!(
                                "{meta} · {} · Row {}",
                                pending_row.sheet, pending_row.row
                            )))
                            .when(!pending_row.deployer_comments.is_empty(), |b| {
                                b.child(div().text_xs().text_color(rgb(0xa1a1aa)).child(format!(
                                    "Deployer note: {}",
                                    pending_row.deployer_comments
                                )))
                            })
                            .when_some(self.notice_errors.get(key), |b, error| {
                                b.child(warn(error).text_xs())
                            }),
                    )
                    .child(self.notice_button(
                        format!("page-do-{key}"),
                        if busy { "Working…" } else { "Mark" },
                        if busy { I::LoaderCircle } else { I::Check },
                        Action::MarkNotice(key.clone()),
                        0x1c1c22,
                        0x282830,
                        0x30303a,
                        0xf4f4f5,
                        !busy,
                        cx,
                    )),
            );
        }
        base.child(title("Pending work"))
            .child(label(
                "Select one or more rows and mark them together. Your current notifications stay in the bell.",
            ))
            .child(
                row()
                    .gap_2()
                    .flex_wrap()
                    .child(tab("tab-deploy", format!("Pending deployments · {deploy_count}"), NoticeKind::Deploy))
                    .child(tab("tab-check", format!("Pending confirmations · {check_count}"), NoticeKind::Check)),
            )
            .child(
                row()
                    .gap_3()
                    .items_center()
                    .flex_wrap()
                    .child(
                        Checkbox::new("select-all")
                            .label("Select all")
                            .checked(all)
                            .on_click(cx.listener(move |s, _, _, cx| {
                                let on = !all;
                                s.notice_selected.clear();
                                if on {
                                    let keys: Vec<String> = s
                                        .page_rows(s.notice_tab, cx)
                                        .into_iter()
                                        .map(|(key, _)| key)
                                        .collect();
                                    s.notice_selected.extend(keys);
                                }
                                cx.notify();
                            })),
                    )
                    .child(label(&format!("{selected} selected")))
                    .child(div().flex_1())
                    .child(self.btn("notices-refresh", "Refresh", Action::RefreshNotices, false, cx))
                    .child(self.btn("notices-back", "Back", Action::Back, false, cx)),
            )
            .when(kind == NoticeKind::Deploy, |b| {
                b.child(self.field(15, "Deployer comment · optional, added to every selected row"))
            })
            .when_some(self.pending_error.as_ref(), |b, error| {
                b.child(warn(&format!("Notification sync failed: {error}")))
            })
            .child(list)
            .child(row().child(self.btn(
                "notices-mark",
                if any_busy {
                    "Working…".to_string()
                } else {
                    format!("Mark {selected} as {verb}")
                },
                Action::MarkSelected,
                selected > 0 && !any_busy,
                cx,
            )))
    }
    /// Read-only list of every open request, or only the ones this user made.
    fn refresh_agents(&mut self) {
        let exe = update::running_exe().unwrap_or_default();
        self.agents = agents::detect()
            .into_iter()
            .map(|agent| {
                let status = agents::status(&agent, &exe);
                (agent, status)
            })
            .collect();
        self.agent_clients = mcp::recent_clients();
    }
    fn agents_page_view(&self, base: Div, cx: &Context<Self>) -> Div {
        use agents::Status;
        let mut list = col().gap_2();
        // Installed agents first.
        let mut order: Vec<_> = self.agents.iter().enumerate().collect();
        order.sort_by_key(|(_, (agent, _))| !agent.installed);
        for (i, (agent, status)) in order {
            let (text, color) = match status {
                Status::Connected => ("Connected".to_string(), 0x34d399),
                Status::OtherCopy { missing: true } => (
                    "Broken · the registered app file is missing".into(),
                    0xfbbf24,
                ),
                Status::OtherCopy { missing: false } => (
                    "Connected to another copy of Deployment Log".into(),
                    0xfbbf24,
                ),
                Status::Unreadable(error) => (error.clone(), 0xfbbf24),
                Status::NotConnected if agent.installed => ("Not connected".into(), 0xa1a1aa),
                Status::NotConnected => ("Not found on this computer".into(), 0x71717a),
            };
            let button = |id: &str, text: &'static str, on: bool, light: bool| {
                self.btn(
                    format!("{id}-{i}"),
                    text,
                    Action::SetAgent(i, on),
                    light,
                    cx,
                )
            };
            let mut actions = row().flex_none();
            match status {
                Status::Connected => {
                    actions = actions.child(button("off", "Disconnect", false, false))
                }
                Status::OtherCopy { .. } => {
                    actions = actions
                        .child(button("on", "Use this app", true, true))
                        .child(button("off", "Disconnect", false, false))
                }
                Status::NotConnected if agent.installed => {
                    actions = actions.child(button("on", "Connect", true, true))
                }
                _ => {}
            }
            list = list.child(
                row()
                    .gap_3()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(LINE))
                    .bg(rgb(0x151517))
                    .child(dot(color))
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(caption(agent.name))
                            .child(div().text_xs().text_color(rgb(color)).child(text))
                            .child(
                                label(&agent.config.display().to_string())
                                    .text_xs()
                                    .truncate(),
                            ),
                    )
                    .child(actions),
            );
        }
        let mut recent = col().gap_1().child(caption("Recent agent sessions"));
        if self.agent_clients.is_empty() {
            recent = recent.child(label(
                "No agent has started the server yet. Connect one, restart it, then press Refresh.",
            ));
        }
        for (client, seen) in &self.agent_clients {
            recent = recent.child(label(&format!("{client} · {seen}")));
        }
        base.child(title("Agents · MCP"))
            .child(label(
                "Let AI agents log deployments through this app. They use your Connection settings and never build, push or deploy.",
            ))
            .when(self.cfg.url.is_empty(), |b| {
                b.child(warn("Set up Connection first, or agents cannot log anything."))
            })
            .child(
                row()
                    .flex_wrap()
                    .child(self.btn("mcp-copy", "Copy setup", Action::CopyMcp, false, cx))
                    .child(div().flex_1())
                    .child(self.btn("mcp-refresh", "Refresh", Action::OpenAgents, false, cx))
                    .child(self.btn("mcp-back", "Back", Action::Back, false, cx)),
            )
            .child(list)
            .child(recent)
    }
    fn requests_page_view(&self, base: Div, cx: &Context<Self>) -> Div {
        let identity = self.notification_identity(cx);
        let mine_count = self
            .pending
            .iter()
            .filter(|row| requested_by(row, &identity))
            .count();
        let mine = self.requests_mine;
        let rows: Vec<&PendingRow> = self
            .pending
            .iter()
            .filter(|row| !mine || requested_by(row, &identity))
            .collect();
        let tab = |id: &'static str, text: String, value: bool| {
            self.btn(id, text, Action::RequestTab(value), mine == value, cx)
        };
        let mut list = col().gap_2();
        if rows.is_empty() {
            list = list.child(label(if self.cfg.url.is_empty() {
                "Set up Connection to see pending requests."
            } else if mine && identity.trim().is_empty() {
                "Set Your name in Connection to see the requests you made."
            } else if mine {
                "You have no pending requests."
            } else {
                "No pending requests."
            }));
        }
        for (i, pending_row) in rows.into_iter().enumerate() {
            let (status, accent) = if status_done(&pending_row.deployed_status) {
                ("Deployed · awaiting check", 0x34d399)
            } else {
                ("Waiting to deploy", 0xfbbf24)
            };
            let meta = [
                ("", pending_row.environment.as_str()),
                ("", pending_row.branch.as_str()),
                ("By ", pending_row.deployer_name.as_str()),
                ("Requested ", pending_row.request_date.as_str()),
                ("Deploy on ", pending_row.to_be_deployed_on.as_str()),
            ]
            .into_iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(prefix, value)| format!("{prefix}{value}"))
            .collect::<Vec<_>>()
            .join(" · ");
            list =
                list.child(
                    row()
                        .items_start()
                        .gap_3()
                        .p_3()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(LINE))
                        .bg(rgb(0x151517))
                        .child(
                            col()
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(0xfafafa))
                                        .child(format!(
                                            "{} · {}",
                                            pending_row.project,
                                            if pending_row.commit_id.is_empty() {
                                                "no commit".to_string()
                                            } else {
                                                pending_row.commit_id.chars().take(7).collect()
                                            }
                                        )),
                                )
                                .child(div().text_xs().text_color(rgb(accent)).child(status))
                                .child(div().text_xs().text_color(rgb(0x8b8b98)).child(format!(
                                    "{meta} · {} · Row {}",
                                    pending_row.sheet, pending_row.row
                                )))
                                .when(!pending_row.additional_comments.is_empty(), |b| {
                                    b.child(div().text_xs().text_color(rgb(0xa1a1aa)).child(
                                        format!("Notes: {}", pending_row.additional_comments),
                                    ))
                                })
                                .when(!pending_row.deployer_comments.is_empty(), |b| {
                                    b.child(div().text_xs().text_color(rgb(0xa1a1aa)).child(
                                        format!("Deployer note: {}", pending_row.deployer_comments),
                                    ))
                                }),
                        )
                        .when(!pending_row.url.is_empty(), |b| {
                            b.child(self.btn(
                                format!("request-open-{i}"),
                                "Open row",
                                Action::OpenRow(pending_row.url.clone()),
                                false,
                                cx,
                            ))
                        }),
                );
        }
        base.child(title("Pending requests"))
            .child(label(
                "Requests that are not yet both deployed and checked, newest first.",
            ))
            .child(
                row()
                    .gap_2()
                    .flex_wrap()
                    .child(tab("tab-mine", format!("Made by you · {mine_count}"), true))
                    .child(tab(
                        "tab-all",
                        format!("All · {}", self.pending.len()),
                        false,
                    ))
                    .child(div().flex_1())
                    .child(self.btn(
                        "requests-refresh",
                        "Refresh",
                        Action::RefreshNotices,
                        false,
                        cx,
                    ))
                    .child(self.btn("requests-back", "Back", Action::Back, false, cx)),
            )
            .when_some(self.pending_error.as_ref(), |b, error| {
                b.child(warn(&format!("Sync failed: {error}")))
            })
            .child(list)
    }
    fn notification_card(&self, notice: &Notice, cx: &Context<Self>) -> Div {
        let pending_row = &notice.row;
        let busy = self.notice_busy.contains(&notice.key);
        let error = self.notice_errors.get(&notice.key);
        let (accent, badge_bg, badge_border, card_border, badge_icon) = match notice.kind {
            NoticeKind::Deploy => (0xfbbf24, 0x2b2111, 0x5b451b, 0x3a2f1c, I::Bell),
            NoticeKind::Check => (0x34d399, 0x0f2b23, 0x1f5948, 0x1e3a31, I::CircleCheck),
        };
        let (pill, title, action_label) = match notice.kind {
            NoticeKind::Deploy => ("Deployer", "New deployment request", "Mark as deployed"),
            NoticeKind::Check => (
                "Check status",
                "Deployment deployed · check status",
                "Mark check as done",
            ),
        };
        let (action_bg, action_hover, action_text) = match notice.kind {
            NoticeKind::Deploy => (0xfbbf24, 0xfcd34d, 0x241a04),
            NoticeKind::Check => (0x34d399, 0x6ee7b7, 0x04261c),
        };
        let meta = match notice.kind {
            NoticeKind::Deploy => {
                let requested = if pending_row.deployer_name.is_empty() {
                    "Unknown requester".into()
                } else {
                    format!("Requested by {}", pending_row.deployer_name)
                };
                let dates = match (
                    pending_row.to_be_deployed_on.is_empty(),
                    pending_row.request_date.is_empty(),
                ) {
                    (false, _) => format!("Deploy on {}", pending_row.to_be_deployed_on),
                    (true, false) => format!("Requested {}", pending_row.request_date),
                    (true, true) => String::new(),
                };
                if dates.is_empty() {
                    requested
                } else {
                    format!("{requested} · {dates}")
                }
            }
            NoticeKind::Check => "Verify, then mark Check Status Done".to_string(),
        };
        row()
            .items_start()
            .gap_3()
            .p_3()
            .rounded_xl()
            .border_1()
            .border_color(rgb(card_border))
            .bg(rgb(0x17171c))
            .child(
                row()
                    .flex_none()
                    .justify_center()
                    .size(px(34.))
                    .rounded_lg()
                    .bg(rgb(badge_bg))
                    .border_1()
                    .border_color(rgb(badge_border))
                    .child(Icon::new(badge_icon).size(px(17.)).text_color(rgb(accent))),
            )
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .gap_1p5()
                    .child(
                        row()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0xfafafa))
                                    .child(title),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .rounded_full()
                                    .px_2()
                                    .py_0p5()
                                    .bg(rgb(badge_bg))
                                    .text_color(rgb(accent))
                                    .child(pill),
                            ),
                    )
                    .child(
                        row()
                            .flex_wrap()
                            .gap_1p5()
                            .child(
                                div()
                                    .max_w(px(360.))
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(0xe4e4e7))
                                    .child(pending_row.project.clone()),
                            )
                            .when(!pending_row.environment.is_empty(), |b| {
                                b.child(detail_chip(
                                    &pending_row.environment,
                                    0xd4d4d8,
                                    0x24242b,
                                    0x34343d,
                                ))
                            })
                            .when(!pending_row.branch.is_empty(), |b| {
                                b.child(
                                    row()
                                        .gap_1()
                                        .rounded_md()
                                        .bg(rgb(0x1a1a20))
                                        .border_1()
                                        .border_color(rgb(0x2e2e37))
                                        .px_1p5()
                                        .py_0p5()
                                        .child(
                                            Icon::new(I::SquareTerminal)
                                                .size(px(11.))
                                                .text_color(rgb(0x8b8b98)),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(0xc4c4cc))
                                                .child(pending_row.branch.clone()),
                                        ),
                                )
                            })
                            .when(!pending_row.commit_id.is_empty(), |b| {
                                b.child(
                                    div()
                                        .rounded_md()
                                        .bg(rgb(0x201b31))
                                        .border_1()
                                        .border_color(rgb(0x342c53))
                                        .px_1p5()
                                        .py_0p5()
                                        .child(hash(&pending_row.commit_id)),
                                )
                            }),
                    )
                    .child(div().text_xs().text_color(rgb(0x8b8b98)).child(format!(
                        "{meta} · {} · Row {}",
                        pending_row.sheet, pending_row.row
                    )))
                    .when(
                        notice.kind == NoticeKind::Check
                            && !pending_row.deployer_comments.is_empty(),
                        |b| {
                            b.child(
                                div().text_xs().text_color(rgb(0xa1a1aa)).child(format!(
                                    "Deployer note: {}",
                                    pending_row.deployer_comments
                                )),
                            )
                        },
                    )
                    .when_some(error, |b, error| b.child(warn(error).text_xs()))
                    .child(
                        row()
                            .w_full()
                            .justify_end()
                            .gap_1p5()
                            .pt_1()
                            .child(self.notice_button(
                                format!("notice-dismiss-{}", notice.key),
                                "Dismiss",
                                I::Close,
                                Action::DismissNotice(notice.key.clone()),
                                0x1c1c22,
                                0x282830,
                                0x30303a,
                                0xb4b4c0,
                                true,
                                cx,
                            ))
                            .child(self.notice_button(
                                format!("notice-do-{}", notice.key),
                                if busy { "Working…" } else { action_label },
                                if busy { I::LoaderCircle } else { I::Check },
                                Action::MarkNotice(notice.key.clone()),
                                action_bg,
                                action_hover,
                                action_bg,
                                action_text,
                                !busy,
                                cx,
                            )),
                    ),
            )
    }
    #[allow(clippy::too_many_arguments)]
    fn notice_button(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        icon: I,
        a: Action,
        bg: u32,
        bg_hover: u32,
        border: u32,
        text: u32,
        enabled: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        row()
            .id(id.into())
            .flex_none()
            .justify_center()
            .gap_1p5()
            .h(px(32.))
            .px_3()
            .rounded_lg()
            .border_1()
            .border_color(rgb(border))
            .bg(rgb(bg))
            .text_sm()
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(text))
            .when(enabled, |b| {
                b.cursor_pointer().hover(move |x| x.bg(rgb(bg_hover)))
            })
            .when(!enabled, |b| b.opacity(0.55))
            .child(Icon::new(icon).size(px(15.)))
            .child(label.into())
            .on_click(cx.listener(move |s, _, w, cx| {
                if let Err(e) = s.act(a.clone(), w, cx) {
                    s.status = e.to_string()
                }
                cx.notify()
            }))
    }
}
const LINE: u32 = 0x29292d;
fn caption(s: &str) -> Div {
    div()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(0xe4e4e7))
        .child(s.to_string())
}
fn dot(c: u32) -> Div {
    div().flex_none().size(px(7.)).rounded_full().bg(rgb(c))
}
fn detail_chip(text: &str, color: u32, bg: u32, border: u32) -> Div {
    div()
        .rounded_md()
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(border))
        .px_1p5()
        .py_0p5()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(color))
        .child(text.to_owned())
}
fn hash(s: &str) -> Div {
    div()
        .flex_none()
        .font_family(if cfg!(windows) {
            "Consolas"
        } else if cfg!(target_os = "macos") {
            "Menlo"
        } else {
            "DejaVu Sans Mono"
        })
        .text_xs()
        .text_color(rgb(0xc4b5fd))
        .child(s.to_owned())
}
fn col() -> Div {
    div().flex().flex_col()
}
fn row() -> Div {
    div().flex().items_center().gap_2()
}
fn label(s: &str) -> Div {
    div()
        .text_sm()
        .text_color(rgb(0xa1a1aa))
        .child(s.to_owned())
}
fn title(s: &str) -> Div {
    div()
        .text_xl()
        .font_weight(FontWeight::SEMIBOLD)
        .child(s.to_owned())
}
fn warn(s: &str) -> Div {
    label(s).text_color(rgb(0xffce84))
}
fn bone() -> Div {
    div().h(px(12.)).rounded_md().bg(rgb(0x1e1e22))
}
fn skeleton() -> Div {
    let field = |name_w: f32| {
        col()
            .gap_2()
            .flex_1()
            .min_w_0()
            .child(bone().w(px(name_w)).h(px(10.)))
            .child(bone().w_full().h(px(34.)))
    };
    let options = |name_w: f32, buttons: &[f32]| {
        col().gap_2().child(bone().w(px(name_w)).h(px(10.))).child(
            row()
                .gap_2()
                .children(buttons.iter().map(|w| bone().w(px(*w)).h(px(34.)))),
        )
    };
    div().flex_1().min_w_0().min_h_0().overflow_hidden().child(
        row().justify_center().child(
            col()
                .flex_1()
                .min_w_0()
                .max_w(px(740.))
                .p(px(30.))
                .gap_5()
                .child(
                    col()
                        .gap_2()
                        .child(bone().w(px(190.)).h(px(22.)))
                        .child(bone().w(px(310.)).h(px(11.))),
                )
                .child(
                    row()
                        .p_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(LINE))
                        .bg(rgb(0x161618))
                        .child(bone().size(px(8.)).rounded_full())
                        .child(bone().w(px(58.)).h(px(10.)))
                        .child(bone().flex_1().h(px(12.))),
                )
                .child(row().gap_3().child(field(70.)).child(field(70.)))
                .child(field(70.))
                .child(div().h(px(1.)).bg(rgb(LINE)))
                .child(options(96., &[76., 76., 76.]))
                .child(options(112., &[88., 76.]))
                .child(
                    col()
                        .gap_2()
                        .child(bone().w(px(150.)).h(px(10.)))
                        .child(bone().w_full().h(px(34.))),
                )
                .child(
                    col()
                        .gap_2()
                        .child(bone().w(px(170.)).h(px(10.)))
                        .child(bone().w_full().h(px(76.))),
                )
                .child(row().justify_end().child(bone().w(px(156.)).h(px(34.)))),
        ),
    )
}
impl Render for Desk {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locked = self.review.is_some() || self.settings || self.busy;
        let compact = w.viewport_size().width < px(1100.);
        let query = self.val(11, cx).to_lowercase();
        let mut projects = self.projects.clone();
        for p in &self.cfg.repos {
            if !projects.contains(p) {
                projects.push(p.clone())
            }
        }
        let total = projects.len();
        let mut list = col()
            .id("repos")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_1()
            .px_2();
        let mut count = 0;
        for (index, p) in projects.iter().enumerate() {
            let project = if index < self.projects.len() {
                self.cfg
                    .workspace
                    .as_ref()
                    .and_then(|dir| p.strip_prefix(dir).ok())
                    .unwrap_or(p)
                    .to_string_lossy()
                    .into_owned()
            } else {
                name(p)
            };
            if !project.to_lowercase().contains(&query) {
                continue;
            }
            count += 1;
            let active = self.repo.as_ref().is_some_and(|r| r.root == *p);
            let pending = self.loading.as_ref() == Some(p);
            let path = p.clone();
            if index >= self.projects.len()
                && projects[self.projects.len()..index]
                    .iter()
                    .all(|v| !name(v).to_lowercase().contains(&query))
            {
                list = list.child(label("Recent").text_xs().px_2().pt_2().pb_1());
            }
            list = list.child(
                row()
                    .id(("repo", index))
                    .h(px(36.))
                    .flex_none()
                    .px_2()
                    .rounded_md()
                    .bg(rgb(if active { 0x2b2b30 } else { 0x111113 }))
                    .text_color(rgb(if active { 0xfafafa } else { 0xc3c3ca }))
                    .child(if pending {
                        Icon::new(I::LoaderCircle).size(px(18.)).into_any_element()
                    } else {
                        self.project_icon(p)
                    })
                    .child(div().flex_1().min_w_0().truncate().child(project))
                    .when(active, |b| b.child(dot(0x34d399)))
                    .when(!locked, |b| {
                        b.cursor_pointer()
                            .hover(|h| h.bg(rgb(0x262629)))
                            .on_click(cx.listener(move |s, _, w, cx| {
                                let _ = s.act(Action::Load(path.clone()), w, cx);
                                cx.notify();
                            }))
                    }),
            );
        }
        if total == 0 && self.loading.is_some() {
            for _ in 0..7 {
                list = list.child(
                    row()
                        .h(px(36.))
                        .flex_none()
                        .px_2()
                        .gap_2()
                        .child(bone().size(px(18.)))
                        .child(bone().flex_1().h(px(12.))),
                );
            }
        } else if count == 0 {
            list = list.child(
                label(if total == 0 {
                    "No repositories yet"
                } else {
                    "No matching repositories"
                })
                .p_2(),
            )
        }
        let mut side = col()
            .w(px(if compact { 220. } else { 268. }))
            .flex_none()
            .bg(rgb(0x111113))
            .border_r_1()
            .border_color(rgb(LINE))
            .gap_3()
            .child(
                row()
                    .px_4()
                    .pt_4()
                    .justify_between()
                    .child(caption("Repositories"))
                    .child(
                        label(&total.to_string())
                            .text_xs()
                            .rounded_md()
                            .px_2()
                            .py_1()
                            .bg(rgb(0x242428)),
                    ),
            )
            .child(
                div().px_3().child(
                    Input::new(&self.fields[11])
                        .prefix(Icon::new(I::Search).size(px(14.)))
                        .cleanable(true),
                ),
            );
        if let Some(dir) = &self.cfg.workspace {
            side = side.child(
                row()
                    .px_3()
                    .child(label(&name(dir)).flex_1().truncate())
                    .when(!locked, |b| {
                        b.child(self.btn("scan", "Rescan", Action::Load(dir.clone()), false, cx))
                    }),
            );
        }
        side = side.child(list).child(
            col()
                .flex_none()
                .gap_2()
                .p_3()
                .border_t_1()
                .border_color(rgb(LINE))
                .child(self.btn("folder", "Open folder", Action::Browse, false, cx))
                .child(
                    row()
                        .child(div().flex_1().min_w_0().child(Input::new(&self.fields[10])))
                        .child(self.btn("open-path", "Open", Action::OpenPath, false, cx)),
                )
                .when(locked, |b| b.opacity(0.45).occlude()),
        );
        // Inputs size their text area as a percentage of their parent. Taffy
        // resolves that to 0px (or shrink-wraps the box) unless some ancestor
        // has a definite width, which scrolls every typed character out of
        // view. Give the page panel a pixel width from the space left beside
        // the repository and commit columns.
        let side_w = if compact { 220. } else { 268. };
        let commit_w = if self.loading.is_none() && self.repo.is_some() {
            if compact { 225. } else { 294. }
        } else {
            0.
        };
        let panel_w =
            (f32::from(w.viewport_size().width) - side_w - commit_w - 16.).clamp(280., 740.);
        let mut body = div().flex().flex_1().min_h_0().child(side);
        if self.loading.is_some() {
            body = body.child(skeleton());
        } else {
            if let Some(repo) = &self.repo {
                let header =
                    col()
                        .gap_2()
                        .p_4()
                        .border_b_1()
                        .border_color(rgb(LINE))
                        .child(row().justify_between().child(caption("Commits")).when(
                            !locked,
                            |b| {
                                b.child(self.btn(
                                    "refresh",
                                    "Refresh",
                                    Action::Branch(repo.root.clone(), repo.reference.clone()),
                                    false,
                                    cx,
                                ))
                            },
                        ))
                        .child(self.branch_button("branch-select", repo, cx));
                let history = col()
                    .id(SharedString::from(format!(
                        "commits-{}-{}",
                        repo.reference,
                        repo.root.display()
                    )))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_2()
                    .gap_1()
                    .children(repo.commits.iter().enumerate().map(|(i, c)| {
                        let active = self.missing_hash.is_none() && i == self.selected;
                        col()
                            .id(("commit", i))
                            .flex_none()
                            .gap_1p5()
                            .p_3()
                            .rounded_lg()
                            .border_1()
                            .border_color(rgb(if active { 0x44444b } else { 0x0e0e10 }))
                            .bg(rgb(if active { 0x222226 } else { 0x0e0e10 }))
                            .child(
                                row()
                                    .child(hash(&c.short))
                                    .child(div().flex_1())
                                    .when(active, |b| b.child(Icon::new(I::Check).size(px(15.)))),
                            )
                            .child(caption(&c.subject).truncate())
                            .child(label(&c.meta).text_xs().truncate())
                            .when(!locked, |b| {
                                b.cursor_pointer().hover(|h| h.bg(rgb(0x202023))).on_click(
                                    cx.listener(move |s, _, w, cx| {
                                        let _ = s.act(Action::Choose(i), w, cx);
                                        cx.notify()
                                    }),
                                )
                            })
                    }));

                body = body.child(
                    col()
                        .w(px(if compact { 225. } else { 294. }))
                        .flex_none()
                        .bg(rgb(0x0e0e10))
                        .border_r_1()
                        .border_color(rgb(LINE))
                        .child(header)
                        .child(history),
                );
            }
            body = body.child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .id("form")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(
                                row().justify_center().child(
                                    div()
                                        .w(px(panel_w))
                                        .p(if compact { px(18.) } else { px(30.) })
                                        .child(self.panel(cx)),
                                ),
                            ),
                    )
                    .when(!self.status.is_empty(), |b| {
                        b.child(
                            div()
                                .p_3()
                                .border_t_1()
                                .border_color(rgb(LINE))
                                .child(warn(&self.status)),
                        )
                    }),
            );
        }
        col()
            .relative()
            .size_full()
            .bg(rgb(0x09090b))
            .text_color(rgb(0xfafafa))
            .text_sm()
            .child(
                row()
                    .h(px(60.))
                    .flex_none()
                    .px_5()
                    .gap_3()
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .child(
                        row()
                            .justify_center()
                            .size(px(30.))
                            .bg(rgb(0xfafafa))
                            .rounded_lg()
                            .text_color(rgb(0x111113))
                            .child(Icon::new(I::GalleryVerticalEnd).size(px(18.))),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_base()
                            .child("Deployment Log"),
                    )
                    .when_some(
                        self.repo.as_ref().filter(|_| self.loading.is_none()),
                        |b, r| {
                            b.child(label("/"))
                                .child(self.project_icon(&r.root))
                                .child(label(&name(&r.root)).truncate())
                        },
                    )
                    .child(div().flex_1())
                    .when_some(self.loading.as_ref(), |b, p| {
                        b.child(
                            label(&format!("Opening {}…", name(p)))
                                .truncate()
                                .max_w(px(210.)),
                        )
                    })
                    .child(
                        row()
                            .flex_none()
                            .child(dot(if self.cfg.url.is_empty() {
                                0xa1a1aa
                            } else {
                                0x34d399
                            }))
                            .child(
                                label(if self.cfg.url.is_empty() {
                                    "Local preview"
                                } else {
                                    "Google Sheets"
                                })
                                .text_xs(),
                            ),
                    )
                    .when_some(self.update_chip(cx), |b, chip| b.child(chip))
                    .child(self.btn(
                        "deployer-mode",
                        if self.cfg.deployer_mode {
                            "Deployer mode · On"
                        } else {
                            "Deployer mode · Off"
                        },
                        Action::ToggleDeployerMode,
                        self.cfg.deployer_mode,
                        cx,
                    ))
                    .when(!locked, |b| {
                        b.child(self.btn(
                            "requests",
                            "Pending requests",
                            Action::OpenRequests,
                            false,
                            cx,
                        ))
                    })
                    .when(!locked, |b| {
                        b.child(self.btn("agents", "MCP", Action::OpenAgents, false, cx))
                    })
                    .child(self.notification_bell(cx))
                    .when(!locked, |b| {
                        b.child(self.btn("config", "Connection", Action::Settings, false, cx))
                    }),
            )
            .child(body)
            .when(self.notices_open, |b| {
                b.child(self.notifications_overlay(cx))
            })
    }
}
async fn run_update(this: WeakEntity<Desk>, cx: &mut AsyncApp) {
    let result = cx
        .background_executor()
        .spawn(async {
            let tokens = update::token_candidates();
            update::check(&tokens)
        })
        .await;
    let (outcome, token) = match result {
        Ok(checked) => checked,
        Err(e) => {
            let error = e.to_string();
            let _ = this.update(cx, |s, cx| {
                if matches!(s.update, UpdateState::Checking) {
                    s.update = UpdateState::Failed {
                        version: None,
                        page_url: None,
                        error,
                    };
                    cx.notify();
                }
            });
            return;
        }
    };
    match outcome {
        update::CheckOutcome::UpToDate { latest } => {
            let _ = this.update(cx, |s, cx| {
                if matches!(s.update, UpdateState::Checking) {
                    s.update = UpdateState::UpToDate { latest };
                    cx.notify();
                }
            });
        }
        update::CheckOutcome::Available(ready) => {
            let version = ready.version.clone();
            let page_url = ready.page_url.clone();
            if !update::install_enabled() {
                let _ = this.update(cx, |s, cx| {
                    s.update = UpdateState::Available { version, page_url };
                    cx.notify();
                });
                return;
            }
            let v = version.clone();
            let _ = this.update(cx, |s, cx| {
                s.update = UpdateState::Installing { version: v };
                cx.notify();
            });
            let installed = cx
                .background_executor()
                .spawn(async move { update::install(&ready, token.as_deref()) })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.update = match installed {
                    Ok(()) => UpdateState::Ready { version },
                    Err(e) => UpdateState::Failed {
                        version: Some(version),
                        page_url: Some(page_url),
                        error: e.to_string(),
                    },
                };
                cx.notify();
            });
        }
    }
}
/// Opens a row link, only if it points at Google Sheets.
fn open_sheet(url: &str, cx: &App) -> Result<()> {
    ensure!(
        url.starts_with("https://docs.google.com/spreadsheets/"),
        "No Google Sheets link returned."
    );
    cx.open_url(url);
    Ok(())
}
/// The workspace argument, ignoring the launcher flags.
fn launch_target() -> Option<std::ffi::OsString> {
    std::env::args_os()
        .skip(1)
        .find(|a| !matches!(a.to_string_lossy().as_ref(), "--hidden" | "--restarted"))
}
fn has_flag(flag: &str) -> bool {
    std::env::args_os().any(|a| a.to_string_lossy() == flag)
}
fn main() {
    // Agent mode: no window, tray, instance lock or updater.
    if has_flag("--mcp") {
        if let Err(e) = mcp::serve() {
            eprintln!("{e:#}");
            std::process::exit(1);
        }
        return;
    }
    // One instance only: a second launch asks the running one to show itself.
    if !background::acquire_instance(has_flag("--restarted")) {
        return;
    }
    update::cleanup_previous();
    let start_hidden = has_flag("--hidden");
    let app = Application::new().with_assets(gpui_component_assets::Assets);
    // Dock / app-icon click while running in the menu bar.
    app.on_reopen(|cx| background::show_main_window(cx));
    app.run(move |cx| {
        gpui_component::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        let colors = &mut Theme::global_mut(cx).colors;
        colors.background = rgb(0x0c0c0e).into();
        colors.input = rgb(0x38383e).into();
        colors.border = rgb(0x2b2b30).into();
        colors.ring = rgb(0x73737d).into();
        colors.primary = rgb(0xf4f4f5).into();
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        let cfg = match Settings::load() {
            Ok(v) => v,
            Err(e) => {
                rfd::MessageDialog::new()
                    .set_title("Cannot load Deployment Log settings")
                    .set_description(e.to_string())
                    .show();
                cx.quit();
                return;
            }
        };
        // Installed builds keep the login item pointing at the running exe.
        if !cfg!(debug_assertions) {
            let _ = autostart::set(cfg.start_at_login);
        }
        let tray = background::start_tray();
        let hidden = start_hidden && tray;
        let bounds = Bounds::centered(None, size(px(1230.), px(800.)), cx);
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    show: !(hidden && cfg!(windows)),
                    window_min_size: Some(size(px(920.), px(540.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some(
                            if cfg!(debug_assertions) {
                                "Deployment Log · Dev"
                            } else {
                                "Deployment Log"
                            }
                            .into(),
                        ),
                        ..Default::default()
                    }),
                    app_id: Some("deployment-log".into()),
                    ..Default::default()
                },
                |w, cx| {
                    // Closing hides the window while the tray icon exists; only
                    // Quit from the tray menu (or an update restart) really exits.
                    w.on_window_should_close(cx, |w, cx| {
                        if background::quitting() || !background::tray_active() {
                            true
                        } else {
                            background::hide_window(w, cx);
                            false
                        }
                    });
                    let view = cx.new(|cx| Desk::new(cfg, w, cx));
                    view.update(cx, |s, cx| s.load_icons(s.cfg.repos.clone(), cx));
                    if let Some(p) = launch_target().or_else(|| {
                        view.read(cx)
                            .cfg
                            .workspace
                            .clone()
                            .map(|p| p.into_os_string())
                    }) {
                        view.update(cx, |s, cx| {
                            let action = if p == "--browse" {
                                Action::Browse
                            } else {
                                Action::Load(p.into())
                            };
                            let _ = s.act(action, w, cx);
                        })
                    }
                    cx.new(|cx| Root::new(view, w, cx))
                },
            )
            .unwrap();
        if hidden {
            // Started at login: go straight to the tray.
            if !cfg!(windows) {
                let _ = window.update(cx, |_, w, cx| background::hide_window(w, cx));
            }
        } else {
            cx.activate(true);
        }
    });
}
use gpui::prelude::FluentBuilder;

// GPUI 0.2.2 leaves Windows display_handle unimplemented. Win32 uses a stateless display.
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
};
struct DialogOwner<'a>(&'a Window);
impl HasWindowHandle for DialogOwner<'_> {
    fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
        HasWindowHandle::window_handle(self.0)
    }
}
impl HasDisplayHandle for DialogOwner<'_> {
    fn display_handle(&self) -> std::result::Result<DisplayHandle<'_>, HandleError> {
        #[cfg(windows)]
        {
            Ok(DisplayHandle::windows())
        }
        #[cfg(not(windows))]
        {
            HasDisplayHandle::display_handle(self.0)
        }
    }
}
