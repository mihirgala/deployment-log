#![windows_subsystem = "windows"]
mod core;
mod icons;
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
use anyhow::{Result, ensure};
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
}
fn choices(s: &str) -> impl Iterator<Item = &str> {
    s.split(',').map(str::trim).filter(|x| !x.is_empty())
}
impl Desk {
    fn new(cfg: Settings, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let fields: Vec<_> = [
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
        ]
        .into_iter()
        .enumerate()
        .map(|(i, h)| {
            let value = match i {
                5 => cfg.url.clone(),
                7 => cfg.environments.clone(),
                8 => cfg.sides.clone(),
                9 => cfg.count.to_string(),
                _ => String::new(),
            };
            cx.new(|cx| {
                InputState::new(w, cx)
                    .placeholder(h)
                    .masked(i == 6)
                    .default_value(value)
            })
        })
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
        Self {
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
            build_manual: false,
            build_serial: 0,
        }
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
                self.review = None;
                self.success = None;
                self.cfg.save()?;
            }
            Done::Checked(r) => self.review = Some(r),
            Done::Logged(v) => {
                if v["ok"] == true {
                    self.success = Some(v);
                    self.review = None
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
        if self.busy
            || (self.loading.is_some() && !matches!(a, Action::Load(_)))
            || (matches!(a, Action::Browse | Action::OpenPath)
                && (self.settings || self.success.is_some() || self.review.is_some()))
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
                for (i, v) in [
                    self.cfg.url.clone(),
                    String::new(),
                    self.cfg.environments.clone(),
                    self.cfg.sides.clone(),
                    self.cfg.count.to_string(),
                ]
                .into_iter()
                .enumerate()
                {
                    self.set(i + 5, v, w, cx)
                }
            }
            Action::Back => {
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
                self.cfg.save()?;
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
                let url = self.cfg.url.clone();

                let record = json!({
                 "project": project,
                 "branch": branch,
                 "deployerName": user,
                 "environment": self.picks[0],
                 "frontendBackend": self.picks[1],
                 "buildRequired": self.picks[2],
                 "commitId": c.short,
                 "additionalComments": self.val(4,cx),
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
                ensure!(
                    url.starts_with("https://docs.google.com/spreadsheets/"),
                    "No Google Sheets link returned."
                );
                cx.open_url(url)
            }
            Action::New => {
                self.success = None;
                self.picks[0].clear();
                self.picks[2].clear();
                self.build_manual = false;
                self.set(3, date("today")?, w, cx);
                self.set(4, String::new(), w, cx);
                self.check_build(cx);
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
            Action::Sheet => Some(I::ExternalLink),
            Action::Submit => Some(I::Check),
            Action::Pick(_, _) if on => Some(I::Check),
            _ => None,
        };
        let active = on && matches!(a, Action::Pick(_, _));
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
            .gap_1()
            .child(caption(name))
            .child(Input::new(&self.fields[i]).disabled(self.busy))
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
        if self.settings
            || self.review.is_some()
            || self.success.is_some()
            || self.busy
            || self.loading.is_some()
        {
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
            return base.child(title("Connection")).child(label("Use your team’s Google Apps Script deployment. The key is stored in your system credential manager."))
 .child(self.field(5,"Web app URL")).child(self.field(6,"Team key")).child(self.field(7,"Environments · comma separated")).child(self.field(8,"Application sides · comma separated")).child(self.field(9,"Recent commits · 5 to 200, applied on refresh"))
 .child(row().child(self.btn("test","Save & test",Action::Test,true,cx)).child(self.btn("save","Save",Action::Save,false,cx)).child(self.btn("back","Back",Action::Back,false,cx)));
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
        let locked = self.review.is_some() || self.settings || self.success.is_some() || self.busy;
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
                                        .flex_1()
                                        .min_w_0()
                                        .max_w(px(740.))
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
                    .when(!locked, |b| {
                        b.child(self.btn("config", "Connection", Action::Settings, false, cx))
                    }),
            )
            .child(body)
    }
}
fn main() {
    Application::new()
        .with_assets(gpui_component_assets::Assets)
        .run(|cx| {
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
            let bounds = Bounds::centered(None, size(px(1230.), px(800.)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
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
                    let view = cx.new(|cx| Desk::new(cfg, w, cx));
                    view.update(cx, |s, cx| s.load_icons(s.cfg.repos.clone(), cx));
                    if let Some(p) = std::env::args_os().nth(1).or_else(|| {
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
            cx.activate(true);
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
