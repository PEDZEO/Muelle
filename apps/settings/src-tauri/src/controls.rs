//! Quick controls anchored to the menu bar or dock on the selected display.
use muelle_shell::{launcher, status};
use serde_json::{Value, json};
use std::sync::Mutex;
use tauri::{
    AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};
use windows::{
    Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState},
    Win32::{
        Devices::Display::{
            DestroyPhysicalMonitor, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
            GetPhysicalMonitorsFromHMONITOR, PHYSICAL_MONITOR, SetMonitorBrightness,
        },
        Foundation::{POINT, PROPERTYKEY},
        Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint},
        Media::Audio::{
            Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole,
            eRender,
        },
        System::Com::{
            CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
            CoUninitialize, STGM_READ,
            StructuredStorage::{PropVariantClear, PropVariantToStringAlloc},
        },
    },
};

pub fn anchor(args: &[String]) -> Option<(i32, i32, &str)> {
    let i = args.iter().position(|s| s == "--controls")?;
    Some((
        args.get(i + 1)?.parse().ok()?,
        args.get(i + 2)?.parse().ok()?,
        args.get(i + 3).map_or("top", String::as_str),
    ))
}

pub fn toggle(app: &AppHandle, (x, y, edge): (i32, i32, &str)) -> tauri::Result<()> {
    let w = if let Some(w) = app.get_webview_window("controls") {
        w
    } else {
        let w = WebviewWindowBuilder::new(app, "controls", WebviewUrl::App("index.html".into()))
            .title("Muelle · Controls")
            .inner_size(416., 484.)
            .decorations(false)
            .transparent(true)
            .background_color(tauri::window::Color(0, 0, 0, 0))
            .resizable(false)
            .skip_taskbar(true)
            .always_on_top(true)
            .visible(false)
            .focused(false)
            .build()?;
        let hide = w.clone();
        w.on_window_event(move |event| {
            if matches!(event, WindowEvent::Focused(false)) {
                let _ = hide.hide();
            }
        });
        w
    };
    if let Some(m) = w
        .monitor_from_point(x.into(), y.into())?
        .or(w.primary_monitor()?)
    {
        let scale = m.scale_factor();
        let a = m.work_area();
        let gap = (8. * scale).round() as i32;
        let width = ((416. * scale).round() as i32).min((a.size.width as i32 - 2 * gap).max(1));
        let height = ((484. * scale).round() as i32).min((a.size.height as i32 - 2 * gap).max(1));
        let bound = |v: i32, start: i32, len: u32, size: i32| {
            v.clamp(
                start + gap,
                (start + len as i32 - size - gap).max(start + gap),
            )
        };
        let (left, top) = match edge {
            "bottom" => (x - width / 2, y - height - gap),
            "left" => (x + gap, y - height / 2),
            "right" => (x - width - gap, y - height / 2),
            _ => (x - width / 2, y + gap),
        };
        let target = PhysicalPosition::new(
            bound(left, a.position.x, a.size.width, width),
            bound(top, a.position.y, a.size.height, height),
        );
        if w.is_visible()? && w.is_focused()? {
            let current = w.outer_position()?;
            // A second click on the same magnifying icon closes the panel. A click
            // from another edge moves the existing window to the new anchor.
            let tolerance = (48. * scale) as u32;
            if current.x.abs_diff(target.x) <= tolerance
                && current.y.abs_diff(target.y) <= tolerance
            {
                return w.hide();
            }
        }
        w.set_position(target)?;
        w.set_size(PhysicalSize::new(width as u32, height as u32))?;
    }
    w.show()?;
    w.set_focus()
}

static DISPLAY_LOCK: Mutex<()> = Mutex::new(());
fn brightness(point: POINT, value: Option<u8>) -> Option<u32> {
    // DDC/CI can block for a refresh cycle. Serialize reads and writes off the UI thread.
    let _lock = DISPLAY_LOCK.lock().ok()?;
    unsafe {
        let screen = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        let mut count = 0;
        GetNumberOfPhysicalMonitorsFromHMONITOR(screen, &mut count).ok()?;
        if count != 1 {
            return None;
        }
        let mut monitors = [PHYSICAL_MONITOR::default()];
        GetPhysicalMonitorsFromHMONITOR(screen, &mut monitors).ok()?;
        let h = monitors[0].hPhysicalMonitor;
        let (mut low, mut current, mut high) = (0, 0, 0);
        let result = (|| {
            if GetMonitorBrightness(h, &mut low, &mut current, &mut high) == 0 || low >= high {
                return None;
            }
            let span = f64::from(high - low);
            if let Some(percent) = value {
                let raw = low + (span * f64::from(percent) / 100.).round() as u32;
                if SetMonitorBrightness(h, raw) == 0 {
                    return None;
                }
                return Some(u32::from(percent));
            }
            Some((100. * f64::from(current.clamp(low, high) - low) / span).round() as u32)
        })();
        let _ = DestroyPhysicalMonitor(h);
        result
    }
}

use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, EDataFlow, ERole, IMMDevice, eCapture, eMultimedia,
};
use windows_core::{GUID, HRESULT, IUnknown, IUnknown_Vtbl, PCWSTR};

// Windows' PolicyConfig COM interface. Preserve the ten slots preceding SetDefaultEndpoint.
// Only the system playback/recording defaults change. Leave the separate communications role alone.
#[windows_core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    fn unused_mix_format(&self) -> HRESULT;
    fn unused_device_format(&self) -> HRESULT;
    fn unused_reset_format(&self) -> HRESULT;
    fn unused_set_format(&self) -> HRESULT;
    fn unused_processing_period(&self) -> HRESULT;
    fn unused_set_period(&self) -> HRESULT;
    fn unused_share_mode(&self) -> HRESULT;
    fn unused_set_share_mode(&self) -> HRESULT;
    fn unused_property_value(&self) -> HRESULT;
    fn unused_set_property(&self) -> HRESULT;
    fn set_default_endpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
}
fn device_name(device: &IMMDevice) -> Option<String> {
    unsafe {
        let key = PROPERTYKEY {
            fmtid: windows_core::GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
            pid: 14,
        };
        let mut p = device
            .OpenPropertyStore(STGM_READ)
            .ok()?
            .GetValue(&key)
            .ok()?;
        let text = PropVariantToStringAlloc(&p);
        let _ = PropVariantClear(&mut p);
        let raw = text.ok()?;
        let name = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        name
    }
}

fn device_id(device: &IMMDevice) -> Option<String> {
    unsafe {
        let raw = device.GetId().ok()?;
        let id = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        id
    }
}
fn endpoints(flow: EDataFlow, requested: Option<&str>) -> Option<Value> {
    unsafe {
        let api: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let default = |role| device_id(&api.GetDefaultAudioEndpoint(flow, role).ok()?);
        let list = api.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE).ok()?;
        let mut items = Vec::new();
        for i in 0..list.GetCount().ok()? {
            let Ok(device) = list.Item(i) else { continue };
            if let (Some(id), Some(name)) = (device_id(&device), device_name(&device)) {
                items.push(json!({"id":id,"name":name}));
            }
        }
        if let Some(id) = requested {
            if !items.iter().any(|entry| entry["id"] == id) {
                return None;
            }
            let policy: IPolicyConfig = CoCreateInstance(
                &GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9),
                None,
                CLSCTX_ALL,
            )
            .ok()?;
            let wide = windows_core::HSTRING::from(id);
            for role in [eConsole, eMultimedia] {
                if default(role).as_deref() != Some(id) {
                    policy
                        .set_default_endpoint(PCWSTR(wide.as_ptr()), role)
                        .ok()
                        .ok()?;
                }
            }
            if default(eConsole).as_deref() != Some(id) {
                return None;
            }
        }
        Some(json!({"items":items,"current":default(eConsole)}))
    }
}

fn sound(value: Option<u8>, mute: bool) -> windows::core::Result<Value> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let endpoint: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
        if let Some(percent) = value {
            endpoint.SetMasterVolumeLevelScalar(f32::from(percent) / 100., std::ptr::null())?;
            if percent > 0 && endpoint.GetMute()?.as_bool() {
                endpoint.SetMute(false, std::ptr::null())?;
            }
        }
        if mute {
            endpoint.SetMute(!endpoint.GetMute()?.as_bool(), std::ptr::null())?;
        }
        let name = if value.is_none() && !mute {
            device_name(&device)
        } else {
            None
        };
        Ok(
            json!({"level":(endpoint.GetMasterVolumeLevelScalar()?*100.).round() as u32,"muted":endpoint.GetMute()?.as_bool(),"name":name}),
        )
    }
}

fn radio(kind: RadioKind, set: Option<u8>) -> Option<bool> {
    let radios = Radio::GetRadiosAsync().ok()?.join().ok()?;
    let mut found = None;
    for i in 0..radios.Size().ok()? {
        let r = radios.GetAt(i).ok()?;
        if r.Kind().ok()? != kind {
            continue;
        }
        if let Some(v) = set {
            let target = if v > 0 {
                RadioState::On
            } else {
                RadioState::Off
            };
            if r.SetStateAsync(target).ok()?.join().ok()? != RadioAccessStatus::Allowed {
                return None;
            }
        }
        found = Some(found.unwrap_or(false) || r.State().ok()? == RadioState::On);
    }
    found
}

#[tauri::command]
pub async fn control_action(
    window: WebviewWindow,
    action: String,
    value: Option<u8>,
    device: Option<String>,
) -> Result<Value, String> {
    if window.label() != "controls" || value.is_some_and(|v| v > 100) {
        return Err("Invalid control".into());
    }
    let pos = window.outer_position().map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        let result = match action.as_str() {
            "brightness" => brightness(
                POINT {
                    x: pos.x + 24,
                    y: pos.y + 24,
                },
                value,
            )
            .map(Value::from),
            "outputs" => endpoints(eRender, device.as_deref()),
            "inputs" => endpoints(eCapture, device.as_deref()),
            "sound" | "mute" => sound(value, action == "mute").ok(),
            "wifi" => radio(RadioKind::WiFi, value).map(Value::from),
            "bt" => radio(RadioKind::Bluetooth, value).map(Value::from),
            "network" => Some(json!(match status::network() {
                status::Network::Ethernet => "Ethernet",
                status::Network::Wifi { .. } => "Wi-Fi",
                status::Network::Airplane | status::Network::Offline => "offline",
            })),
            "native" => {
                launcher::open_quick_settings();
                Some(Value::Null)
            }
            _ => {
                let uri = match action.as_str() {
                    "windows" => "ms-settings:",
                    "wifi-page" => "ms-settings:network-wifi",
                    "bt-page" => "ms-settings:bluetooth",
                    "hotspot" => "ms-settings:network-mobilehotspot",
                    "airplane" => "ms-settings:network-airplanemode",
                    "display" => "ms-settings:display",
                    "output" => "ms-settings:sound",
                    "internet" => "ms-settings:network-status",
                    _ => "",
                };
                (!uri.is_empty() && launcher::open(uri).is_ok()).then_some(Value::Null)
            }
        };
        if com {
            unsafe { CoUninitialize() };
        }
        result.ok_or_else(|| "Unavailable".to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_arguments() {
        for edge in ["top", "bottom", "left", "right"] {
            let args = ["muelle-settings", "--controls", "-100", "1200", edge].map(String::from);
            assert_eq!(anchor(&args), Some((-100, 1200, edge)));
            assert_eq!(anchor(&args[..4]), Some((-100, 1200, "top")));
            assert_eq!(anchor(&args[..3]), None);
        }
    }

    #[test]
    #[ignore = "Interactive Windows endpoint check: reselects the existing default for each role"]
    fn verify_audio_endpoints() -> windows_core::Result<()> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            {
                let api: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let policy: IPolicyConfig = CoCreateInstance(
                    &GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9),
                    None,
                    CLSCTX_ALL,
                )?;
                for flow in [eRender, eCapture] {
                    let list = endpoints(flow, None).ok_or_else(windows_core::Error::empty)?;
                    assert!(endpoints(flow, Some("unknown device")).is_none());
                    for role in [eConsole, eMultimedia] {
                        let id = device_id(&api.GetDefaultAudioEndpoint(flow, role)?)
                            .ok_or_else(windows_core::Error::empty)?;
                        let entry = list["items"]
                            .as_array()
                            .ok_or_else(windows_core::Error::empty)?
                            .iter()
                            .find(|item| item["id"] == id)
                            .ok_or_else(windows_core::Error::empty)?;
                        println!(
                            "{} active, default {}",
                            list["items"]
                                .as_array()
                                .ok_or_else(windows_core::Error::empty)?
                                .len(),
                            entry["name"]
                        );
                        let wide = windows_core::HSTRING::from(&id);
                        policy
                            .set_default_endpoint(PCWSTR(wide.as_ptr()), role)
                            .ok()?;
                        assert_eq!(
                            device_id(&api.GetDefaultAudioEndpoint(flow, role)?),
                            Some(id)
                        );
                    }
                }
            }
            CoUninitialize();
        }
        Ok(())
    }
}
