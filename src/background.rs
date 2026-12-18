//! Running in the background: single instance, tray / menu-bar icon, hiding
//! and showing the main window.
//!
//! Closing the window hides it while the tray icon exists, so the deployer
//! notification loop keeps running. Only "Quit" from the tray menu exits.
//! Windows and macOS use `tray-icon`; Linux uses a StatusNotifierItem
//! (`ksni`), which needs a desktop that shows tray icons (KDE, or GNOME with
//! the AppIndicator extension). Without a tray the window closes normally.

use gpui::{App, Window};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    Open,
    Quit,
}

static EVENTS: LazyLock<Mutex<Vec<TrayEvent>>> = LazyLock::new(|| Mutex::new(Vec::new()));
static TRAY_ACTIVE: AtomicBool = AtomicBool::new(false);
static QUITTING: AtomicBool = AtomicBool::new(false);
static LOCK: OnceLock<std::fs::File> = OnceLock::new();

pub fn push(event: TrayEvent) {
    if let Ok(mut queue) = EVENTS.lock() {
        queue.push(event);
    }
}

/// Pending tray, menu and "second launch" requests.
pub fn drain() -> Vec<TrayEvent> {
    #[cfg(any(windows, target_os = "macos"))]
    native::pump();
    if take_show_request() {
        push(TrayEvent::Open);
    }
    match EVENTS.lock() {
        Ok(mut queue) => std::mem::take(&mut *queue),
        Err(_) => Vec::new(),
    }
}

/// True once a tray icon exists. Only then does closing hide the window.
pub fn tray_active() -> bool {
    TRAY_ACTIVE.load(Ordering::SeqCst)
}

/// Mark the app as really quitting so the close handler lets windows close.
pub fn begin_quit() {
    QUITTING.store(true, Ordering::SeqCst);
}

pub fn quitting() -> bool {
    QUITTING.load(Ordering::SeqCst)
}

fn data_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|dir| dir.join("DeploymentLog"))
}

fn lock_name() -> &'static str {
    if cfg!(debug_assertions) {
        "instance-dev.lock"
    } else {
        "instance.lock"
    }
}

fn show_request_path() -> Option<PathBuf> {
    data_dir().map(|dir| {
        dir.join(if cfg!(debug_assertions) {
            "show-dev.request"
        } else {
            "show.request"
        })
    })
}

fn take_show_request() -> bool {
    show_request_path().is_some_and(|path| std::fs::remove_file(path).is_ok())
}

/// Become the only running instance. A second launch asks the first one to
/// show its window and returns false. After an update restart the previous
/// process may still be exiting, so `wait` retries for a while.
pub fn acquire_instance(wait: bool) -> bool {
    let Some(dir) = data_dir() else { return true };
    if std::fs::create_dir_all(&dir).is_err() {
        return true;
    }
    let Ok(file) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(lock_name()))
    else {
        return true;
    };
    let deadline = Instant::now() + Duration::from_secs(if wait { 20 } else { 0 });
    loop {
        match file.try_lock() {
            Ok(()) => {
                let _ = LOCK.set(file);
                return true;
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    if let Some(path) = show_request_path() {
                        let _ = std::fs::write(path, b"show");
                    }
                    return false;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            // Locking is unsupported here: run anyway rather than refuse to start.
            Err(std::fs::TryLockError::Error(_)) => return true,
        }
    }
}

/// Create the tray icon. It lives until the process exits.
pub fn start_tray() -> bool {
    #[cfg(any(windows, target_os = "macos"))]
    let ok = native::start();
    #[cfg(target_os = "linux")]
    let ok = sni::start();
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    let ok = false;
    TRAY_ACTIVE.store(ok, Ordering::SeqCst);
    ok
}

/// Hide the main window; the app keeps running in the tray.
pub fn hide_window(window: &mut Window, cx: &mut App) {
    #[cfg(windows)]
    {
        let _ = &cx;
        win::show(window, false);
    }
    #[cfg(target_os = "macos")]
    {
        let _ = &window;
        // Menu-bar only: drop the Dock icon, then hide the app.
        set_dock_icon(false);
        cx.hide();
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = &cx;
        // GPUI cannot hide a Linux window, so it is minimized.
        window.minimize_window();
    }
}

/// macOS: show or remove the Dock icon (regular vs. accessory activation).
#[cfg(target_os = "macos")]
fn set_dock_icon(visible: bool) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
    if let Some(mtm) = MainThreadMarker::new() {
        NSApplication::sharedApplication(mtm).setActivationPolicy(if visible {
            NSApplicationActivationPolicy::Regular
        } else {
            NSApplicationActivationPolicy::Accessory
        });
    }
}

pub fn show_window(window: &mut Window, cx: &mut App) {
    #[cfg(target_os = "macos")]
    set_dock_icon(true);
    #[cfg(windows)]
    win::show(window, true);
    window.activate_window();
    cx.activate(true);
}

/// Bring the main window back from the tray.
pub fn show_main_window(cx: &mut App) {
    if let Some(handle) = cx.windows().first().copied() {
        let _ = handle.update(cx, |_, window, cx| show_window(window, cx));
    }
}

/// Decode the app icon to 8-bit RGBA.
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn icon_rgba() -> Option<(Vec<u8>, u32, u32)> {
    const PNG: &[u8] = include_bytes!("../packaging/icon.png");
    let mut decoder = png::Decoder::new(std::io::Cursor::new(PNG));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buffer).ok()?;
    buffer.truncate(info.buffer_size());
    let rgba = match (info.color_type, info.bit_depth) {
        (png::ColorType::Rgba, png::BitDepth::Eight) => buffer,
        (png::ColorType::Rgb, png::BitDepth::Eight) => buffer
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        _ => return None,
    };
    Some((rgba, info.width, info.height))
}

#[cfg(windows)]
mod win {
    use gpui::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SW_HIDE, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };

    pub(super) fn show(window: &Window, visible: bool) {
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let RawWindowHandle::Win32(raw) = handle.as_raw() else {
            return;
        };
        let hwnd = HWND(raw.hwnd.get() as *mut _);
        unsafe {
            if visible {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            } else {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
mod native {
    use super::{TrayEvent, icon_rgba, push};
    use std::sync::OnceLock;
    use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    static IDS: OnceLock<(MenuId, MenuId)> = OnceLock::new();

    pub(super) fn start() -> bool {
        let open = MenuItem::new("Open Deployment Log", true, None);
        let quit = MenuItem::new("Quit Deployment Log", true, None);
        let menu = Menu::new();
        if menu
            .append_items(&[&open, &PredefinedMenuItem::separator(), &quit])
            .is_err()
        {
            return false;
        }
        let Some((rgba, width, height)) = icon_rgba() else {
            return false;
        };
        let Ok(icon) = Icon::from_rgba(rgba, width, height) else {
            return false;
        };
        let _ = IDS.set((open.id().clone(), quit.id().clone()));
        let built = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Deployment Log")
            .with_icon(icon)
            // Windows: left click opens the window, right click shows the menu.
            .with_menu_on_left_click(cfg!(target_os = "macos"))
            .build();
        match built {
            Ok(tray) => {
                // The tray must outlive every window, so it is never dropped.
                std::mem::forget(tray);
                true
            }
            Err(_) => false,
        }
    }

    pub(super) fn pump() {
        if let Some((open, quit)) = IDS.get() {
            while let Ok(event) = MenuEvent::receiver().try_recv() {
                if &event.id == open {
                    push(TrayEvent::Open);
                } else if &event.id == quit {
                    push(TrayEvent::Quit);
                }
            }
        }
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            if cfg!(windows)
                && matches!(
                    event,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } | TrayIconEvent::DoubleClick {
                        button: MouseButton::Left,
                        ..
                    }
                )
            {
                push(TrayEvent::Open);
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod sni {
    use super::{TrayEvent, icon_rgba, push};
    use ksni::blocking::TrayMethods;

    struct Tray {
        pixmap: Vec<ksni::Icon>,
    }

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "deployment-log".into()
        }
        fn title(&self) -> String {
            "Deployment Log".into()
        }
        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            self.pixmap.clone()
        }
        fn activate(&mut self, _x: i32, _y: i32) {
            push(TrayEvent::Open);
        }
        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::StandardItem;
            vec![
                StandardItem {
                    label: "Open Deployment Log".into(),
                    activate: Box::new(|_| push(TrayEvent::Open)),
                    ..Default::default()
                }
                .into(),
                ksni::MenuItem::Separator,
                StandardItem {
                    label: "Quit Deployment Log".into(),
                    activate: Box::new(|_| push(TrayEvent::Quit)),
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    /// Box-filter the icon down to `target` pixels and convert to ARGB32.
    pub(super) fn argb_icon(rgba: &[u8], width: u32, height: u32, target: u32) -> ksni::Icon {
        let factor = (width / target).max(1);
        let out_w = width / factor;
        let out_h = height / factor;
        let mut data = Vec::with_capacity((out_w * out_h * 4) as usize);
        for y in 0..out_h {
            for x in 0..out_w {
                let mut sum = [0u32; 4];
                for dy in 0..factor {
                    for dx in 0..factor {
                        let i = (((y * factor + dy) * width + x * factor + dx) * 4) as usize;
                        for c in 0..4 {
                            sum[c] += u32::from(rgba[i + c]);
                        }
                    }
                }
                let n = factor * factor;
                let [r, g, b, a] = sum.map(|v| (v / n) as u8);
                data.extend_from_slice(&[a, r, g, b]);
            }
        }
        ksni::Icon {
            width: out_w as i32,
            height: out_h as i32,
            data,
        }
    }

    pub(super) fn start() -> bool {
        let Some((rgba, width, height)) = icon_rgba() else {
            return false;
        };
        let tray = Tray {
            pixmap: vec![argb_icon(&rgba, width, height, 64)],
        };
        match tray.spawn() {
            Ok(handle) => {
                // Dropping the handle would remove the icon.
                std::mem::forget(handle);
                true
            }
            Err(_) => false,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn pixmap_is_argb_and_scaled() {
            // 2x2 opaque red, scaled to 1x1.
            let rgba = [255, 0, 0, 255].repeat(4);
            let icon = argb_icon(&rgba, 2, 2, 1);
            assert_eq!((icon.width, icon.height), (1, 1));
            assert_eq!(icon.data, vec![255, 255, 0, 0]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    fn icon_decodes_to_rgba() {
        let (rgba, width, height) = icon_rgba().expect("icon decodes");
        assert_eq!(rgba.len(), (width * height * 4) as usize);
        assert!(width >= 64 && height >= 64);
    }

    #[test]
    fn show_requests_round_trip_through_the_queue() {
        push(TrayEvent::Open);
        push(TrayEvent::Quit);
        let events = std::mem::take(&mut *EVENTS.lock().unwrap());
        assert!(events.contains(&TrayEvent::Open));
        assert!(events.contains(&TrayEvent::Quit));
    }
}
