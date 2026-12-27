use std::{
    collections::HashSet,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use serde::Serialize;
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, State, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    ICoreWebView2_19,
};
use windows::{
    Win32::{
        Foundation::{PROPERTYKEY, RECT},
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
        UI::{
            Shell::{
                BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItem2,
                KF_FLAG_DEFAULT, SHGetKnownFolderItem, SIGDN_NORMALDISPLAY,
                SIGDN_PARENTRELATIVEPARSING,
            },
            WindowsAndMessaging::{FindWindowW, GetWindowRect},
        },
    },
    core::PWSTR,
};
use windows_core::Interface;

pub const ARG: &str = "--start-panel";
pub const PREPARE_ARG: &str = "--prepare-start-panel";
const PREFIX: &str = "shell:AppsFolder\\";
const PANEL_WIDTH: f64 = 780.0;
const PANEL_HEIGHT: f64 = 620.0;
const KEEP_WARM: Duration = Duration::from_secs(15);
static PANEL_REVISION: AtomicU64 = AtomicU64::new(0);
static READY: AtomicBool = AtomicBool::new(false);
static SHOW_WHEN_READY: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
pub struct StartApps(Mutex<HashSet<String>>);

/// Release the preloaded panel when its feature is turned off in Settings.
pub fn release(app: &AppHandle) {
    PANEL_REVISION.fetch_add(1, Ordering::Relaxed);
    READY.store(false, Ordering::Relaxed);
    SHOW_WHEN_READY.store(false, Ordering::Relaxed);
    if let Some(window) = app.get_webview_window("start-panel") {
        let _ = window.destroy();
    }
}

pub fn toggle(app: &AppHandle) -> tauri::Result<()> {
    let window = prepare(app)?;
    if !READY.load(Ordering::Relaxed) {
        SHOW_WHEN_READY.fetch_xor(true, Ordering::Relaxed);
        return Ok(());
    }
    if window.is_visible()? && window.is_focused()? {
        return hide(&window);
    }
    show(&window)
}

pub fn prepare(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    if let Some(window) = app.get_webview_window("start-panel") {
        return Ok(window);
    }
    READY.store(false, Ordering::Relaxed);
    let window =
        WebviewWindowBuilder::new(app, "start-panel", WebviewUrl::App("index.html".into()))
            .title(muelle_shell::dock_link::START_PANEL_WINDOW_TITLE)
            .inner_size(PANEL_WIDTH, PANEL_HEIGHT)
            .center()
            .decorations(false)
            .transparent(true)
            .background_color(tauri::window::Color(0, 0, 0, 0))
            .resizable(false)
            .skip_taskbar(true)
            .always_on_top(true)
            // WebView2 can request focus even when its parent is hidden.
            .focused(false)
            .focusable(false)
            .visible(false)
            .build()?;
    let _ = window.set_effects(
        tauri::window::EffectsBuilder::new()
            .effect(tauri::window::Effect::Acrylic)
            .build(),
    );
    let dismiss = window.clone();
    let had_focus = AtomicBool::new(false);
    window.on_window_event(move |event| {
        if let WindowEvent::Focused(focused) = event
            && had_focus.swap(*focused, Ordering::Relaxed)
            && !focused
        {
            let _ = hide(&dismiss);
        }
    });
    idle(&window);
    Ok(window)
}

#[tauri::command]
pub fn start_panel_ready(app: AppHandle) -> Result<(), String> {
    let dispatch = app.clone();
    dispatch
        .run_on_main_thread(move || {
            READY.store(true, Ordering::Relaxed);
            if SHOW_WHEN_READY.swap(false, Ordering::Relaxed)
                && let Some(window) = app.get_webview_window("start-panel")
            {
                let _ = show(&window);
            }
        })
        .map_err(|error| error.to_string())
}

fn hide(window: &WebviewWindow) -> tauri::Result<()> {
    if !window.is_visible()? {
        return Ok(());
    }
    window.hide()?;
    window.set_focusable(false)?;
    let _ = window.emit_to(window.label(), "start-panel-hidden", ());
    idle(window);
    Ok(())
}

fn idle(window: &WebviewWindow) {
    let revision = PANEL_REVISION.fetch_add(1, Ordering::Relaxed) + 1;
    let app = window.app_handle().clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(KEEP_WARM).await;
        let dispatch = app.clone();
        let _ = dispatch.run_on_main_thread(move || {
            if PANEL_REVISION.load(Ordering::Relaxed) == revision
                && let Some(window) = app.get_webview_window("start-panel")
                && window.is_visible().is_ok_and(|visible| !visible)
            {
                set_memory_target(&window, true);
            }
        });
    });
}

fn set_memory_target(window: &WebviewWindow, low: bool) {
    let _ = window.with_webview(move |view| {
        // WebView2 retains the loaded page and can shed caches while hidden.
        unsafe {
            if let Ok(webview) = view.controller().CoreWebView2()
                && let Ok(memory) = webview.cast::<ICoreWebView2_19>()
            {
                let target = if low {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                } else {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                };
                let _ = memory.SetMemoryUsageTargetLevel(target);
            }
        }
    });
}

#[tauri::command]
pub fn hide_start_panel(app: AppHandle) -> Result<(), String> {
    let dispatch = app.clone();
    dispatch
        .run_on_main_thread(move || {
            if let Some(window) = app.get_webview_window("start-panel") {
                let _ = hide(&window);
            }
        })
        .map_err(|error| error.to_string())
}

fn show(window: &WebviewWindow) -> tauri::Result<()> {
    PANEL_REVISION.fetch_add(1, Ordering::Relaxed);
    set_memory_target(window, false);
    if let Some(anchor) = dock_rect() {
        let config = super::get_config();
        let center_x = anchor.left + (anchor.right - anchor.left) / 2;
        let center_y = anchor.top + (anchor.bottom - anchor.top) / 2;
        let monitor = window
            .monitor_from_point(f64::from(center_x), f64::from(center_y))?
            .or(window.primary_monitor()?);
        if let Some(monitor) = monitor {
            use muelle_config::DockPosition;
            let area = monitor.work_area();
            let scale = monitor.scale_factor();
            let gap = (8.0 * scale).round() as i32;
            let left = area.position.x;
            let top = area.position.y;
            let right = left + area.size.width as i32;
            let bottom = top + area.size.height as i32;
            let reserved =
                (f64::from(config.icon_size + config.dock_edge_gap + 14) * scale).round() as i32;
            // Size in the target monitor's pixels, leaving room for the dock
            // even when its hit area is expanded by magnification.
            let (available_width, available_height) = match config.dock_position {
                DockPosition::Bottom => (right - left, anchor.top.min(bottom - reserved) - top),
                DockPosition::Left => (right - anchor.right.max(left + reserved), bottom - top),
                DockPosition::Right => (anchor.left.min(right - reserved) - left, bottom - top),
            };
            let width =
                ((PANEL_WIDTH * scale).round() as i32).min((available_width - 2 * gap).max(1));
            let height =
                ((PANEL_HEIGHT * scale).round() as i32).min((available_height - 2 * gap).max(1));
            let (x, y) = match config.dock_position {
                DockPosition::Bottom => (
                    center_x - width / 2,
                    anchor.top.min(bottom - reserved) - height - gap,
                ),
                DockPosition::Left => (
                    anchor.right.max(left + reserved) + gap,
                    center_y - height / 2,
                ),
                DockPosition::Right => (
                    anchor.left.min(right - reserved) - width - gap,
                    center_y - height / 2,
                ),
            };
            let position = PhysicalPosition::new(
                x.clamp(left, (right - width).max(left)),
                y.clamp(top, (bottom - height).max(top)),
            );
            if window.outer_position()? != position {
                window.set_position(position)?;
            }
            let size = tauri::PhysicalSize::new(width as u32, height as u32);
            if window.inner_size()? != size {
                window.set_size(size)?;
            }
        }
    }
    window.set_focusable(true)?;
    window.show()?;
    window.set_focus()
}

fn dock_rect() -> Option<RECT> {
    let mut rect = RECT::default();
    unsafe {
        let hwnd = FindWindowW(muelle_shell::dock_link::DOCK_WINDOW_CLASS, None).ok()?;
        GetWindowRect(hwnd, &mut rect).ok()?;
    }
    Some(rect)
}

#[derive(Serialize)]
pub struct AppEntry {
    name: String,
    id: String,
    exe: Option<String>,
}

// PKEY_Link_TargetParsingPath. Only expose the filename for search. Launch
// still goes through checked_id and the original AppsFolder identity.
fn executable(item: &IShellItem, id: &str) -> Option<String> {
    fn filename(path: &str) -> Option<String> {
        let path = Path::new(path);
        path.extension()?
            .eq_ignore_ascii_case("exe")
            .then_some(())?;
        Some(path.file_name()?.to_str()?.to_owned())
    }
    if let Some(name) = filename(id) {
        return Some(name);
    }
    const TARGET: PROPERTYKEY = PROPERTYKEY {
        fmtid: windows_core::GUID::from_u128(0xb9b4b3fc_2b51_4a42_b5d8_324146afcf25),
        pid: 2,
    };
    let shell = item.cast::<IShellItem2>().ok()?;
    unsafe {
        let target = shell.GetString(&TARGET).ok()?;
        let path = target.to_string();
        CoTaskMemFree(Some(target.0.cast()));
        filename(&path.ok()?)
    }
}

struct Apartment;

impl Apartment {
    fn enter() -> windows::core::Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

fn display_name(
    item: &IShellItem,
    kind: windows::Win32::UI::Shell::SIGDN,
) -> windows::core::Result<String> {
    unsafe {
        let name: PWSTR = item.GetDisplayName(kind)?;
        let result = name.to_string();
        CoTaskMemFree(Some(name.0.cast()));
        Ok(result?)
    }
}

fn catalog() -> windows::core::Result<Vec<AppEntry>> {
    let _apartment = Apartment::enter()?;
    let folder: IShellItem =
        unsafe { SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)? };
    let items: IEnumShellItems = unsafe { folder.BindToHandler(None, &BHID_EnumItems)? };
    let mut apps = Vec::new();
    loop {
        let mut batch = [None];
        unsafe {
            items.Next(&mut batch, None)?;
        }
        let [Some(item)] = batch else { break };
        if let (Ok(name), Ok(id)) = (
            display_name(&item, SIGDN_NORMALDISPLAY),
            display_name(&item, SIGDN_PARENTRELATIVEPARSING),
        ) && !name.is_empty()
            && !id.is_empty()
        {
            let id = if Path::new(&id).is_absolute() {
                id
            } else if id.starts_with("::{") {
                format!("shell:{id}")
            } else {
                format!("{PREFIX}{id}")
            };
            let exe = executable(&item, &id);
            apps.push(AppEntry { name, id, exe });
        }
    }
    apps.sort_by_cached_key(|app| app.name.to_lowercase());
    let mut seen = HashSet::new();
    apps.retain(|app| seen.insert(app.id.clone()));
    Ok(apps)
}

#[tauri::command]
pub async fn start_apps(state: State<'_, StartApps>) -> Result<Vec<AppEntry>, String> {
    let apps = tauri::async_runtime::spawn_blocking(catalog)
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    *state.0.lock().map_err(|error| error.to_string())? =
        apps.iter().map(|app| app.id.clone()).collect();
    Ok(apps)
}

fn checked_id<'a>(state: &StartApps, id: &'a str) -> Result<&'a str, String> {
    if state
        .0
        .lock()
        .map_err(|error| error.to_string())?
        .contains(id)
    {
        Ok(id)
    } else {
        Err("Application is no longer in Start".into())
    }
}

#[tauri::command]
pub async fn start_icon(state: State<'_, StartApps>, id: String) -> Result<Option<String>, String> {
    checked_id(&state, &id)?;
    Ok(tauri::async_runtime::spawn_blocking(move || {
        let _apartment = Apartment::enter().ok()?;
        super::data_uri(muelle_shell::icons::load_icon(&id, 64).ok()?)
    })
    .await
    .ok()
    .flatten())
}

#[tauri::command]
pub async fn launch_start_app(state: State<'_, StartApps>, id: String) -> Result<(), String> {
    checked_id(&state, &id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _apartment = Apartment::enter().map_err(|error| error.to_string())?;
        muelle_shell::launcher::open(&id).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub fn start_profile_name() -> String {
    std::env::var("USERNAME").unwrap_or_default()
}

#[tauri::command]
pub async fn start_system_action(app: AppHandle, action: String) -> Result<(), String> {
    match action.as_str() {
        "settings" => app
            .clone()
            .run_on_main_thread(move || super::show_window(&app, None))
            .map_err(|error| error.to_string()),
        "windows-settings" => {
            muelle_shell::launcher::open("ms-settings:").map_err(|error| error.to_string())
        }
        "profile" => {
            muelle_shell::launcher::open("ms-settings:yourinfo").map_err(|error| error.to_string())
        }
        "lock" => {
            // LockWorkStation is only available in the interactive session.
            unsafe { windows::Win32::System::Shutdown::LockWorkStation() }
                .map_err(|error| error.to_string())
        }
        "sleep" => tauri::async_runtime::spawn_blocking(suspend)
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string()),
        "shutdown" | "restart" | "sign-out" => {
            use windows::Win32::System::Shutdown::{
                EWX_LOGOFF, EWX_POWEROFF, EWX_REBOOT, ExitWindowsEx, SHTDN_REASON_FLAG_PLANNED,
                SHTDN_REASON_MAJOR_APPLICATION,
            };
            let flags = match action.as_str() {
                "shutdown" => EWX_POWEROFF,
                "restart" => EWX_REBOOT,
                _ => EWX_LOGOFF,
            };
            tauri::async_runtime::spawn_blocking(move || {
                // Let Windows give apps a chance to save their work.
                let exit = || unsafe {
                    ExitWindowsEx(
                        flags,
                        SHTDN_REASON_MAJOR_APPLICATION | SHTDN_REASON_FLAG_PLANNED,
                    )
                };
                if flags == EWX_LOGOFF {
                    exit()
                } else {
                    with_shutdown_privilege(exit)
                }
            })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
        }
        _ => Err("Unknown Start menu action".into()),
    }
}

fn suspend() -> windows::core::Result<()> {
    use windows::{
        Win32::{
            Foundation::{E_ACCESSDENIED, GetLastError},
            System::Power::SetSuspendState,
        },
        core::HRESULT,
    };
    with_shutdown_privilege(|| unsafe {
        if SetSuspendState(false, false, false) {
            return Ok(());
        }
        let error = HRESULT::from_win32(GetLastError().0);
        Err(if error.is_ok() { E_ACCESSDENIED } else { error }.into())
    })
}

fn with_shutdown_privilege(
    action: impl FnOnce() -> windows::core::Result<()>,
) -> windows::core::Result<()> {
    static SHUTDOWN_PRIVILEGE: Mutex<()> = Mutex::new(());
    use windows::Win32::{
        Foundation::{E_ACCESSDENIED, ERROR_NOT_ALL_ASSIGNED, GetLastError, HANDLE},
        Security::{
            AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW,
            SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
            TOKEN_QUERY,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    use windows::core::Owned;

    // Temporarily enable the shutdown privilege already assigned to this account.
    let _guard = SHUTDOWN_PRIVILEGE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )?;
        let token = Owned::new(token);
        let mut luid = Default::default();
        LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut luid)?;
        let requested = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        let mut previous = TOKEN_PRIVILEGES::default();
        let mut length = 0;
        AdjustTokenPrivileges(
            *token,
            false,
            Some(&requested),
            size_of::<TOKEN_PRIVILEGES>() as u32,
            Some(&mut previous),
            Some(&mut length),
        )?;
        if GetLastError() == ERROR_NOT_ALL_ASSIGNED {
            return Err(E_ACCESSDENIED.into());
        }
        let result = action();
        let restore = AdjustTokenPrivileges(*token, false, Some(&previous), 0, None, None);
        result.and(restore)
    }
}
