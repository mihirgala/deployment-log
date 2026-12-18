//! Persistent deployment notifications.
//!
//! On Windows this raises reminder toasts (they stay on screen / in Action
//! Center until the user acts or dismisses them) with action buttons. The
//! callback thread queues events that the UI polls, so GPUI state is only ever
//! touched on the foreground thread. Linux uses freedesktop notifications
//! (resident, no timeout, with action buttons) and macOS uses the user
//! notification center (alert style shows the buttons). The in-app bell is
//! always the source of truth.

use std::sync::{LazyLock, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastAction {
    Deploy,
    Check,
}

#[derive(Clone, Debug)]
pub struct ToastContent {
    pub key: String,
    pub title: String,
    pub line1: String,
    pub line2: String,
    pub action_label: String,
    pub action: ToastAction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToastEvent {
    Action { key: String, action: ToastAction },
    Dismissed { key: String },
    Opened { key: String },
    Failed { key: String, error: String },
}

static EVENTS: LazyLock<Mutex<Vec<ToastEvent>>> = LazyLock::new(|| Mutex::new(Vec::new()));

pub fn drain() -> Vec<ToastEvent> {
    match EVENTS.lock() {
        Ok(mut queue) => std::mem::take(&mut *queue),
        Err(_) => Vec::new(),
    }
}

pub fn supported() -> bool {
    cfg!(any(windows, target_os = "linux", target_os = "macos"))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn body_text(content: &ToastContent) -> String {
    if content.line2.is_empty() {
        content.line1.clone()
    } else {
        format!("{}\n{}", content.line1, content.line2)
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn push_event(event: ToastEvent) {
    if let Ok(mut queue) = EVENTS.lock() {
        queue.push(event);
    }
}

#[cfg(target_os = "linux")]
mod linux_toast {
    use super::{ToastAction, ToastContent, ToastEvent, body_text, push_event};
    use notify_rust::{Hint, Notification, Timeout, Urgency};
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex};

    static ACTIVE: LazyLock<Mutex<HashMap<String, u32>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    pub(super) fn show(content: ToastContent) {
        let _ = std::thread::Builder::new()
            .name("deployment-toast".into())
            .spawn(move || run(content));
    }

    fn run(content: ToastContent) {
        let action_id = match content.action {
            ToastAction::Deploy => "deploy",
            ToastAction::Check => "check",
        };
        let body = body_text(&content);
        let mut notification = Notification::new();
        notification
            .appname("Deployment Log")
            .summary(&content.title)
            .body(&body)
            .urgency(Urgency::Critical)
            .timeout(Timeout::Never)
            .hint(Hint::Resident(true))
            .action(action_id, &content.action_label)
            .action("dismiss", "Dismiss");
        match notification.show() {
            Ok(handle) => {
                if let Ok(mut active) = ACTIVE.lock() {
                    active.insert(content.key.clone(), handle.id());
                }
                let key = content.key.clone();
                let action = content.action;
                handle.wait_for_action(move |chosen| match chosen {
                    "deploy" | "check" => push_event(ToastEvent::Action { key, action }),
                    "default" => push_event(ToastEvent::Opened { key }),
                    _ => push_event(ToastEvent::Dismissed { key }),
                });
            }
            Err(error) => push_event(ToastEvent::Failed {
                key: content.key,
                error: error.to_string(),
            }),
        }
    }

    /// Replace the notification with an instantly expiring one, which closes it.
    pub(super) fn remove(key: &str) {
        let id = ACTIVE.lock().ok().and_then(|mut active| active.remove(key));
        if let Some(id) = id {
            let _ = std::thread::Builder::new()
                .name("deployment-toast-close".into())
                .spawn(move || {
                    let _ = Notification::new()
                        .appname("Deployment Log")
                        .summary("Deployment Log")
                        .id(id)
                        .timeout(Timeout::Milliseconds(1))
                        .show();
                });
        }
    }
}

#[cfg(target_os = "macos")]
mod macos_toast {
    use super::{ToastAction, ToastContent, ToastEvent, body_text, push_event};
    use mac_notification_sys::{MainButton, Notification, NotificationResponse, set_application};

    pub(super) fn show(content: ToastContent) {
        let _ = std::thread::Builder::new()
            .name("deployment-toast".into())
            .spawn(move || run(content));
    }

    fn run(content: ToastContent) {
        // The bundle identifier is only known when running from the .app; a
        // failure here just falls back to the default sender.
        let _ = set_application("com.mihirgala.deployment-log");
        let body = body_text(&content);
        let mut notification = Notification::new();
        notification
            .title(&content.title)
            .message(&body)
            .main_button(MainButton::SingleAction(&content.action_label))
            .close_button("Dismiss")
            .wait_for_click(true);
        let key = content.key.clone();
        let action: ToastAction = content.action;
        match notification.send() {
            Ok(NotificationResponse::ActionButton(_)) => {
                push_event(ToastEvent::Action { key, action })
            }
            Ok(NotificationResponse::CloseButton(_)) => push_event(ToastEvent::Dismissed { key }),
            Ok(NotificationResponse::Click) => push_event(ToastEvent::Opened { key }),
            Ok(_) => {}
            Err(error) => push_event(ToastEvent::Failed {
                key,
                error: error.to_string(),
            }),
        }
    }
}

#[cfg(windows)]
mod windows_toast {
    use super::{EVENTS, ToastAction, ToastContent, ToastEvent};
    use std::collections::HashMap;
    use std::sync::mpsc::{self, Sender};
    use std::sync::{LazyLock, Mutex};
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{
        ToastActivatedEventArgs, ToastDismissalReason, ToastDismissedEventArgs, ToastNotification,
        ToastNotificationManager,
    };
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    use windows::core::{HSTRING, IInspectable, Interface};
    use windows_registry::CURRENT_USER;

    const APP_ID: &str = "MihirGala.DeploymentLog";
    const GROUP: &str = "deploylog";

    pub(super) enum Command {
        Show(ToastContent),
        Remove(String),
        Reset,
    }

    static WORKER: LazyLock<Mutex<Option<Sender<Command>>>> = LazyLock::new(|| Mutex::new(None));

    fn push(event: ToastEvent) {
        if let Ok(mut queue) = EVENTS.lock() {
            queue.push(event);
        }
    }

    fn ensure_worker() -> Option<Sender<Command>> {
        let mut slot = WORKER.lock().ok()?;
        if let Some(tx) = slot.as_ref() {
            return Some(tx.clone());
        }
        let (tx, rx) = mpsc::channel::<Command>();
        std::thread::Builder::new()
            .name("deployment-toasts".into())
            .spawn(move || worker(rx))
            .ok()?;
        *slot = Some(tx.clone());
        Some(tx)
    }

    pub(super) fn send(command: Command) {
        if let Some(tx) = ensure_worker() {
            let _ = tx.send(command);
        }
    }

    fn register_app_id() {
        let _ = (|| -> windows_registry::Result<()> {
            let key = CURRENT_USER.create(format!(r"SOFTWARE\Classes\AppUserModelId\{APP_ID}"))?;
            key.set_string("DisplayName", "Deployment Log")?;
            key.set_string("IconBackgroundColor", "0")?;
            if let Some(dir) = dirs::data_local_dir() {
                let dir = dir.join("DeploymentLog");
                let icon = dir.join("notification-icon.png");
                const ICON: &[u8] = include_bytes!("../packaging/icon.png");
                if std::fs::read(&icon).ok().as_deref() != Some(ICON) {
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::fs::write(&icon, ICON);
                }
                if icon.exists() {
                    let _ = key.set_hstring("IconUri", &icon.as_path().into());
                }
            }
            Ok(())
        })();
    }

    fn fnv1a(value: &str) -> u64 {
        let mut hash = 0xcbf29ce484222325u64;
        for byte in value.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash
    }

    fn tag_for(key: &str) -> String {
        format!("{:016x}", fnv1a(key))
    }

    fn escape_xml(value: &str) -> String {
        value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    }

    fn build_xml(content: &ToastContent) -> String {
        let mut xml = format!(
            r#"<toast scenario="reminder"><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text>"#,
            escape_xml(&content.title),
            escape_xml(&content.line1)
        );
        if !content.line2.is_empty() {
            xml.push_str(&format!("<text>{}</text>", escape_xml(&content.line2)));
        }
        let argument = match content.action {
            ToastAction::Deploy => "deploy",
            ToastAction::Check => "check",
        };
        xml.push_str(&format!(
            r#"</binding></visual><actions><action content="{}" arguments="{}" activationType="foreground"/><action content="Dismiss" arguments="dismiss" activationType="foreground"/></actions></toast>"#,
            escape_xml(&content.action_label),
            argument
        ));
        xml
    }

    fn worker(rx: mpsc::Receiver<Command>) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        register_app_id();
        let mut active: HashMap<String, ToastNotification> = HashMap::new();
        while let Ok(command) = rx.recv() {
            match command {
                Command::Reset => {
                    active.clear();
                    if let Ok(history) = ToastNotificationManager::History() {
                        let _ = history.ClearWithId(&HSTRING::from(APP_ID));
                    }
                }
                Command::Remove(key) => {
                    if let Some(toast) = active.remove(&key)
                        && let Ok(notifier) = ToastNotificationManager::CreateToastNotifierWithId(
                            &HSTRING::from(APP_ID),
                        )
                    {
                        let _ = notifier.Hide(&toast);
                    }
                    if let Ok(history) = ToastNotificationManager::History() {
                        let _ = history.RemoveGroupedTagWithId(
                            &HSTRING::from(tag_for(&key)),
                            &HSTRING::from(GROUP),
                            &HSTRING::from(APP_ID),
                        );
                    }
                }
                Command::Show(content) => {
                    if active.contains_key(&content.key) {
                        continue;
                    }
                    match show_one(&content) {
                        Ok(toast) => {
                            active.insert(content.key.clone(), toast);
                        }
                        Err(error) => push(ToastEvent::Failed {
                            key: content.key,
                            error,
                        }),
                    }
                }
            }
        }
    }

    fn show_one(content: &ToastContent) -> Result<ToastNotification, String> {
        let xml = build_xml(content);
        let doc = XmlDocument::new().map_err(|e| e.to_string())?;
        doc.LoadXml(&HSTRING::from(xml))
            .map_err(|e| e.to_string())?;
        let toast = ToastNotification::CreateToastNotification(&doc).map_err(|e| e.to_string())?;
        toast
            .SetTag(&HSTRING::from(tag_for(&content.key)))
            .map_err(|e| e.to_string())?;
        toast
            .SetGroup(&HSTRING::from(GROUP))
            .map_err(|e| e.to_string())?;

        let action_key = content.key.clone();
        toast
            .Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
                move |_, args| {
                    let argument = args
                        .as_ref()
                        .and_then(|value| value.cast::<ToastActivatedEventArgs>().ok())
                        .and_then(|args| args.Arguments().ok())
                        .map(|value| value.to_string_lossy())
                        .unwrap_or_default();
                    let event = match argument.as_str() {
                        "deploy" => ToastEvent::Action {
                            key: action_key.clone(),
                            action: ToastAction::Deploy,
                        },
                        "check" => ToastEvent::Action {
                            key: action_key.clone(),
                            action: ToastAction::Check,
                        },
                        "dismiss" => ToastEvent::Dismissed {
                            key: action_key.clone(),
                        },
                        _ => ToastEvent::Opened {
                            key: action_key.clone(),
                        },
                    };
                    push(event);
                    Ok(())
                },
            ))
            .map_err(|e| e.to_string())?;

        let dismiss_key = content.key.clone();
        toast
            .Dismissed(&TypedEventHandler::<
                ToastNotification,
                ToastDismissedEventArgs,
            >::new(move |_, args| {
                let reason = args.as_ref().and_then(|args| args.Reason().ok());
                if matches!(reason, Some(ToastDismissalReason::UserCanceled)) {
                    push(ToastEvent::Dismissed {
                        key: dismiss_key.clone(),
                    });
                }
                Ok(())
            }))
            .map_err(|e| e.to_string())?;

        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))
            .map_err(|e| e.to_string())?;
        notifier.Show(&toast).map_err(|e| e.to_string())?;
        Ok(toast)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn content(action: ToastAction, action_label: &str) -> ToastContent {
            ToastContent {
                key: "deploy:Dec'26:2:abc1234".into(),
                title: "New deployment request".into(),
                line1: "Web & API <stage>".into(),
                line2: String::new(),
                action_label: action_label.into(),
                action,
            }
        }

        #[test]
        fn reminder_xml_has_persistent_scenario_and_action_buttons() {
            let deploy = build_xml(&content(ToastAction::Deploy, "Mark \"deployed\" & done"));
            assert!(deploy.contains(r#"<toast scenario="reminder">"#));
            assert!(deploy.contains("<text>New deployment request</text>"));
            assert!(deploy.contains("<text>Web &amp; API &lt;stage&gt;</text>"));
            assert!(!deploy.contains("<text></text>"));
            assert!(deploy.contains(
                r#"<action content="Mark &quot;deployed&quot; &amp; done" arguments="deploy" activationType="foreground"/>"#
            ));
            assert!(deploy.contains(r#"<action content="Dismiss" arguments="dismiss""#));
            assert!(deploy.ends_with("</toast>"));

            let check = build_xml(&content(ToastAction::Check, "Mark check as done"));
            assert!(check.contains(r#"arguments="check""#));
        }

        #[test]
        fn toast_tags_are_stable_and_distinct() {
            let first = tag_for("deploy:Dec'26:2:abc1234");
            assert_eq!(first.len(), 16);
            assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
            assert_eq!(first, tag_for("deploy:Dec'26:2:abc1234"));
            assert_ne!(first, tag_for("check:Dec'26:2:abc1234"));
            assert_ne!(first, tag_for("deploy:Dec'26:3:abc1234"));
        }
    }
}

/// Clear notifications left in the OS center by an earlier run. The next poll
/// re-raises the still-pending ones.
pub fn reset() {
    #[cfg(windows)]
    windows_toast::send(windows_toast::Command::Reset);
}

/// Show (or refresh) a persistent system toast. Returns whether it was queued.
pub fn show(content: ToastContent) -> bool {
    #[cfg(windows)]
    {
        windows_toast::send(windows_toast::Command::Show(content));
        true
    }
    #[cfg(target_os = "linux")]
    {
        linux_toast::show(content);
        true
    }
    #[cfg(target_os = "macos")]
    {
        macos_toast::show(content);
        true
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = content;
        false
    }
}

pub fn remove(key: &str) {
    #[cfg(windows)]
    windows_toast::send(windows_toast::Command::Remove(key.to_string()));
    #[cfg(target_os = "linux")]
    linux_toast::remove(key);
    // macOS toasts block until answered and cannot be withdrawn; the in-app
    // bell is updated either way.
    #[cfg(not(any(windows, target_os = "linux")))]
    let _ = key;
}
