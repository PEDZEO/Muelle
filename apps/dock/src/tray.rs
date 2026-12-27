//! Promoted Windows notification icons. No taskbar reveal, injection or polling.
//! Windows remains the visibility authority. UIA and registry access run off UI.
#[cfg(test)]
#[path = "tray/fixture.rs"]
mod fixture;
#[path = "tray/native.rs"]
mod native;
pub mod order;

#[path = "tray/registry.rs"]
mod registry;
pub fn registry_path() -> windows::core::PCWSTR {
    registry::PATH
}

use muelle_shell::icons::IconImage;
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicIsize, Ordering},
        mpsc::{self, RecvTimeoutError, SyncSender},
    },
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, RECT, WPARAM},
    System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
    UI::WindowsAndMessaging::PostMessageW,
};

#[derive(Clone)]
pub struct Icon {
    pub id: u64,
    pub name: String,
    pub image: Arc<IconImage>,
    png: Arc<[u8]>,
}
#[derive(Clone, Default)]
pub struct Snapshot(Arc<Vec<Icon>>, pub Arc<Vec<Hidden>>);
pub struct Hidden {
    pub name: String,
    pub image: Option<IconImage>,
    source: Option<u64>,
}
impl Hidden {
    pub fn label(&self) -> &str {
        let line = self.name.trim().lines().next().unwrap_or_default();
        if line.starts_with("Безопасность Windows") {
            "Безопасность"
        } else if line.eq_ignore_ascii_case("fifine Genie") {
            "FIFINE Genie"
        } else if line == "Настройки NVIDIA" {
            "NVIDIA"
        } else {
            line
        }
    }
}
fn hidden_rows(
    buttons: &[native::Button],
    records: &[registry::Record],
    locations: &[(u64, RECT)],
) -> Vec<Hidden> {
    // Descriptions only choose artwork. Actions always target a unique,
    // freshly resolved accessible button, never an executable or a guessed id.
    let sources: Vec<_> = records
        .iter()
        .filter(|r| locations.iter().any(|(id, _)| *id == r.id))
        .map(|r| {
            let exe = r
                .executable
                .as_ref()
                .and_then(|p| p.file_stem())
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase();
            (r.id, exe, registry::tooltip(r.id).unwrap_or_default())
        })
        .collect();
    buttons
        .iter()
        .map(|b| {
            let name = b.name.trim();
            let source = sources
                .iter()
                .find(|(_, exe, tip)| {
                    !name.is_empty()
                        && (tip.trim() == name
                            || exe.eq_ignore_ascii_case(name)
                            || (exe == "securityhealthsystray"
                                && (name.starts_with("Безопасность Windows")
                                    || name.starts_with("Windows Security")))
                            || (exe.contains("nvcontainer") && name.contains("NVIDIA")))
                })
                .map(|s| s.0)
                .or_else(|| {
                    // NVDisplay.Container may run in a different session.
                    // Only use its cached artwork when Explorer has a live
                    // NVIDIA button. Never use a cached path for activation.
                    if !matches!(name, "Настройки NVIDIA" | "NVIDIA Settings") {
                        return None;
                    }
                    records
                        .iter()
                        .find(|r| {
                            r.executable
                                .as_ref()
                                .and_then(|path| path.file_stem())
                                .is_some_and(|stem| {
                                    matches!(
                                        stem.to_string_lossy().to_lowercase().as_str(),
                                        "nvcontainer" | "nvdisplay.container"
                                    )
                                })
                                && registry::tooltip(r.id).as_deref() == Some(name)
                        })
                        .map(|r| r.id)
                });
            Hidden {
                name: b.name.clone(),
                image: source
                    .and_then(registry::snapshot)
                    .and_then(|bytes| decode(&bytes)),
                source,
            }
        })
        .collect()
}
impl Snapshot {
    pub fn icons(&self) -> &[Icon] {
        &self.0
    }
}
impl PartialEq for Snapshot {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
            || (self.0.is_empty() && other.0.is_empty() && self.1.is_empty() && other.1.is_empty())
    }
}

enum Command {
    Refresh,
    Invoke(u64, bool),
    Hidden(String, bool, (i32, i32)),
}

fn live_locations(records: &[registry::Record]) -> Vec<(u64, RECT)> {
    let owners = registry::owners(records);
    records
        .iter()
        .filter_map(|record| registry::location(record, &owners).map(|rect| (record.id, rect)))
        .collect()
}

fn unique_button<'a>(
    id: u64,
    buttons: &'a [native::Button],
    locations: &[(u64, RECT)],
) -> Option<(&'a native::Button, RECT)> {
    let (_, rect) = locations.iter().find(|(candidate, _)| *candidate == id)?;
    let mut matches = buttons
        .iter()
        .filter(|button| native::contains(button.rect, *rect));
    let button = matches.next()?;
    // A live button and a current registry location must agree one to one.
    if matches.next().is_some()
        || locations
            .iter()
            .filter(|(_, other)| native::contains(button.rect, *other))
            .take(2)
            .count()
            != 1
    {
        return None;
    }
    Some((button, *rect))
}

/// Activates an app's own live tray button when a verified running window
/// cannot reveal itself through ordinary activation. Call only from a shell
/// helper: Explorer interactions run on a private MTA and may take time.
pub fn activate_executable(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    let path = path.to_path_buf();
    std::thread::Builder::new()
        .name("tray-activate".into())
        .spawn(move || {
            struct Apartment;
            impl Drop for Apartment {
                fn drop(&mut self) {
                    // SAFETY: This thread performed the matching initialization.
                    unsafe { CoUninitialize() };
                }
            }

            // SAFETY: This fresh thread owns every UIA interface it creates.
            unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }.ok()?;
            let _apartment = Apartment;
            let records = registry::records();
            let mut candidates = records
                .iter()
                .filter(|record| {
                    record
                        .executable
                        .as_deref()
                        .is_some_and(|record_path| registry::same_executable(record_path, &path))
                })
                .peekable();
            candidates.peek()?;
            let locations = live_locations(&records);
            let mut client = native::Client::new(None).ok()?;
            let buttons = client.buttons().ok()?;
            let mut matched =
                candidates.filter_map(|record| unique_button(record.id, &buttons, &locations));
            let (button, _) = matched.next()?;
            if matched.next().is_some() {
                return None;
            }
            native::Client::invoke(button, false).ok()
        })
        .ok()
        .and_then(|worker| worker.join().ok())
        .flatten()
        .is_some()
}

#[derive(Clone)]
struct Signal {
    sender: SyncSender<Command>,
    pending: Arc<AtomicBool>,
}
impl Signal {
    fn refresh(&self) {
        if !self.pending.swap(true, Ordering::AcqRel)
            && self.sender.try_send(Command::Refresh).is_err()
        {
            self.pending.store(false, Ordering::Release);
        }
    }
}
pub struct Watch {
    signal: Signal,
    snapshot: Arc<Mutex<Snapshot>>,
    target: Arc<AtomicIsize>,
    stopped: Arc<AtomicBool>,
}
impl Watch {
    pub fn new(hwnd: isize, message: u32) -> Option<Self> {
        let (sender, receiver) = mpsc::sync_channel(16);
        let snapshot = Arc::new(Mutex::new(Snapshot::default()));
        let target = Arc::new(AtomicIsize::new(hwnd));
        let stopped = Arc::new(AtomicBool::new(false));
        let output = snapshot.clone();
        let window = target.clone();
        let stop = stopped.clone();
        let signal = Signal {
            sender,
            pending: Arc::new(AtomicBool::new(false)),
        };
        let events = signal.clone();
        let pending = signal.pending.clone();
        std::thread::Builder::new()
            .name("tray-icons".into())
            .spawn(move || {
                // SAFETY: The worker owns the MTA and all UIA interfaces, destroyed
                // before CoUninitialize; no UI thread waits for a provider.
                if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }.is_err() {
                    return;
                }
                if let Ok(mut client) = native::Client::new(Some(events)) {
                    let mut last_scan = Instant::now() - Duration::from_secs(1);
                    let mut retry = None;
                    while !stop.load(Ordering::Acquire) {
                        let mut command = match retry {
                            Some(delay) => match receiver.recv_timeout(delay) {
                                Ok(command) => command,
                                Err(RecvTimeoutError::Timeout) => Command::Refresh,
                                Err(RecvTimeoutError::Disconnected) => break,
                            },
                            None => match receiver.recv() {
                                Ok(command) => command,
                                Err(_) => break,
                            },
                        };
                        if stop.load(Ordering::Acquire) {
                            break;
                        }
                        // Coalesce provider bursts without delaying user actions.
                        if matches!(command, Command::Refresh) {
                            let wait =
                                Duration::from_millis(250).saturating_sub(last_scan.elapsed());
                            let until = Instant::now() + wait;
                            while Instant::now() < until {
                                match receiver
                                    .recv_timeout(until.saturating_duration_since(Instant::now()))
                                {
                                    Ok(next @ (Command::Invoke(_, _) | Command::Hidden(..))) => {
                                        command = next;
                                        break;
                                    }
                                    Ok(Command::Refresh) => {}
                                    Err(_) => break,
                                }
                            }
                            pending.store(false, Ordering::Release);
                        }
                        if stop.load(Ordering::Acquire) {
                            break;
                        }
                        if let Command::Hidden(ref name, context, anchor) = command {
                            let buttons = client.overflow();
                            let mut matched = buttons.iter().filter(|b| b.name == *name);
                            if !matched.next().is_some_and(|b| {
                                matched.next().is_none()
                                    && native::Client::invoke(b, context).is_ok()
                            }) {
                                muelle_shell::launcher::toggle_hidden_icons(anchor);
                            }
                            continue;
                        }
                        let records = registry::records();
                        let buttons = if records.is_empty() {
                            Vec::new()
                        } else {
                            client.buttons().unwrap_or_default()
                        };
                        // Retry only a failed attachment (startup/Explorer restart).
                        // An attached, idle tray blocks on events without polling.
                        retry = if !records.is_empty() && !client.connected() {
                            Some(retry.map_or(Duration::from_secs(1), |d: Duration| {
                                (d * 2).min(Duration::from_secs(30))
                            }))
                        } else {
                            None
                        };
                        let old = output.lock().map(|s| s.clone()).unwrap_or_default();
                        let locations = live_locations(&records);
                        let hidden = hidden_rows(&client.overflow(), &records, &locations);
                        let mut icons = Vec::new();
                        for record in records {
                            let Some((button, rect)) =
                                unique_button(record.id, &buttons, &locations)
                            else {
                                continue;
                            };
                            if let Command::Invoke(id, context) = command
                                && id == record.id
                                && let Err(error) = native::Client::invoke(button, context)
                            {
                                muelle_shell::log::line(&format!(
                                    "bandeja: acción no disponible ({:?})",
                                    error.code()
                                ));
                            }
                            let Some(png) = registry::snapshot(record.id) else {
                                continue;
                            };
                            let previous = old
                                .icons()
                                .iter()
                                .find(|i| i.id == record.id && i.png.as_ref() == png);
                            let image = previous.map(|i| i.image.clone()).or_else(|| {
                                // Windows can keep a blank picture of an
                                // icon: the app's own stands in (#340).
                                decode(&png)
                                    .filter(is_visible)
                                    .or_else(|| app_icon(record.executable.as_deref()?))
                                    .map(Arc::new)
                            });
                            let Some(image) = image else {
                                continue;
                            };
                            icons.push((
                                rect.left,
                                Icon {
                                    id: record.id,
                                    name: button.name.clone(),
                                    image,
                                    png: previous.map_or_else(|| Arc::from(png), |i| i.png.clone()),
                                },
                            ));
                        }
                        icons.sort_by_key(|(left, _)| *left);
                        let icons: Vec<_> = icons.into_iter().map(|(_, i)| i).collect();
                        let changed = hidden.len() != old.1.len()
                            || hidden
                                .iter()
                                .zip(old.1.iter())
                                .any(|(a, b)| a.name != b.name || a.source != b.source)
                            || icons.len() != old.icons().len()
                            || icons.iter().zip(old.icons()).any(|(a, b)| {
                                a.id != b.id || a.name != b.name || !Arc::ptr_eq(&a.image, &b.image)
                            });
                        if changed {
                            if let Ok(mut state) = output.lock() {
                                *state = Snapshot(Arc::new(icons), Arc::new(hidden));
                            }
                            let hwnd = window.load(Ordering::Acquire);
                            if hwnd != 0 {
                                // SAFETY: Target is cleared before Watch drops. Posting
                                // only; never wait on the UI thread from a provider.
                                unsafe {
                                    let _ = PostMessageW(
                                        Some(HWND(hwnd as _)),
                                        message,
                                        WPARAM(0),
                                        LPARAM(0),
                                    );
                                }
                            }
                        }
                        last_scan = Instant::now();
                        // Refresh signals are interchangeable; leave action commands
                        // ordered rather than draining and losing a click.
                    }
                }
                unsafe {
                    CoUninitialize();
                }
            })
            .ok()?;
        let watch = Self {
            signal,
            snapshot,
            target,
            stopped,
        };
        watch.refresh();
        Some(watch)
    }
    pub fn snapshot(&self) -> Snapshot {
        self.snapshot.lock().map(|s| s.clone()).unwrap_or_default()
    }
    pub fn refresh(&self) {
        self.signal.refresh();
    }
    pub fn invoke_hidden(&self, name: String, context: bool, anchor: (i32, i32)) {
        let _ = self
            .signal
            .sender
            .try_send(Command::Hidden(name, context, anchor));
    }
    pub fn invoke(&self, id: u64, context: bool) {
        let _ = self.signal.sender.try_send(Command::Invoke(id, context));
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        self.target.store(0, Ordering::Release);
        self.stopped.store(true, Ordering::Release);
        let _ = self.signal.sender.try_send(Command::Refresh);
        // No join on UI: bounded UIA transactions and COM teardown stay on worker.
    }
}

fn is_visible(image: &IconImage) -> bool {
    image
        .bgra
        .as_chunks::<4>()
        .0
        .iter()
        .any(|pixel| pixel[3] != 0)
}

fn app_icon(executable: &std::path::Path) -> Option<IconImage> {
    muelle_shell::icons::load_icon(executable.to_str()?, 32).ok()
}

fn decode(bytes: &[u8]) -> Option<IconImage> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_limits(png::Limits { bytes: 1024 * 1024 });
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    if reader.info().width > 256 || reader.info().height > 256 {
        return None;
    }
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut pixels).ok()?;
    let channels = match frame.color_type {
        png::ColorType::Rgba => 4,
        png::ColorType::Rgb => 3,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Grayscale => 1,
        _ => return None,
    };
    let mut bgra = Vec::with_capacity(frame.width as usize * frame.height as usize * 4);
    for pixel in pixels[..frame.buffer_size()].chunks_exact(channels) {
        let alpha = match channels {
            4 => pixel[3],
            2 => pixel[1],
            _ => 255,
        };
        let rgb = if channels <= 2 {
            [pixel[0]; 3]
        } else {
            [pixel[2], pixel[1], pixel[0]]
        };
        for c in rgb {
            bgra.push((u16::from(c) * u16::from(alpha) / 255) as u8);
        }
        bgra.push(alpha);
    }
    Some(IconImage {
        width: frame.width,
        height: frame.height,
        bgra,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_snapshots_do_not_force_menu_bar_redraws() {
        assert!(Snapshot::default() == Snapshot::default());
    }

    #[test]
    fn rejects_invalid_icon_image() {
        assert!(decode(b"not a PNG icon").is_none());
    }

    #[test]
    fn a_blank_picture_gives_way_to_the_icon_of_the_app() -> anyhow::Result<()> {
        let image = |alpha| IconImage {
            width: 2,
            height: 1,
            bgra: vec![0, 0, 0, 0, 0, 0, 0, alpha],
        };
        assert!(!is_visible(&image(0)));
        assert!(is_visible(&image(1)));
        let program = std::path::PathBuf::from(std::env::var("WINDIR")?).join("regedit.exe");
        assert!(app_icon(&program).is_some_and(|icon| is_visible(&icon)));
        Ok(())
    }

    #[test]
    fn grayscale_icons_keep_their_opacity_in_premultiplied_bgra() -> anyhow::Result<()> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
        encoder.set_color(png::ColorType::GrayscaleAlpha);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header()?.write_image_data(&[200, 128])?;
        let icon = decode(&bytes).ok_or_else(|| anyhow::anyhow!("PNG decode failed"))?;
        assert_eq!(icon.bgra, [100, 100, 100, 128]);
        Ok(())
    }

    #[test]
    #[ignore = "read-only probe against the signed-in Windows desktop"]
    fn live_hidden_taskbar_icons() -> anyhow::Result<()> {
        let watch = Watch::new(0, 0).ok_or_else(|| anyhow::anyhow!("worker could not start"))?;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(8) {
            let snapshot = watch.snapshot();
            if !snapshot.icons().is_empty() {
                println!(
                    "{} live promoted icons; decoded image sizes: {:?}",
                    snapshot.icons().len(),
                    snapshot
                        .icons()
                        .iter()
                        .map(|i| (i.image.width, i.image.height))
                        .collect::<Vec<_>>()
                );
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        anyhow::bail!("no promoted icon bound to a live accessible button")
    }
}
