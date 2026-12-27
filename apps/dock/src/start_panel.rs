use std::{
    cell::Cell,
    env,
    process::Command,
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
            SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
        },
        WindowsAndMessaging::{
            CallNextHookEx, FindWindowW, GetForegroundWindow, HHOOK, IsWindowVisible,
            KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLKHF_UP, PostMessageW, SetWindowsHookExW,
            UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_APP,
        },
    },
};

pub(crate) const OPEN: u32 = WM_APP + 119;

thread_local! {
    static TARGET: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static SOLO: Cell<Option<u32>> = const { Cell::new(None) };
    static WIN_HELD: Cell<u8> = const { Cell::new(0) };
    static OPENING_UNTIL: Cell<Option<Instant>> = const { Cell::new(None) };
}

pub(crate) fn focused() -> bool {
    let focused = is_foreground();
    if focused {
        OPENING_UNTIL.set(None);
    }
    focused
}

pub(crate) fn opening_delay() -> Option<Duration> {
    OPENING_UNTIL.get()?.checked_duration_since(Instant::now())
}

pub(crate) fn is_foreground() -> bool {
    // The launcher belongs to Muelle and should not be treated as a new app
    // covering the dock or weather while it has keyboard focus.
    unsafe {
        FindWindowW(None, muelle_shell::dock_link::START_PANEL_TITLE).is_ok_and(|window| {
            window == GetForegroundWindow() && IsWindowVisible(window).as_bool()
        })
    }
}

pub(crate) fn open() -> std::io::Result<()> {
    let settings = env::current_exe()?.with_file_name("muelle-settings.exe");
    Command::new(settings).arg("--start-panel").spawn()?;
    OPENING_UNTIL.set(Some(Instant::now() + Duration::from_millis(1200)));
    Ok(())
}

pub(crate) fn prepare_after_startup() {
    let _ = std::thread::Builder::new()
        .name("start-panel-preload".into())
        .spawn(|| {
            // Give the dock and Explorer priority during sign-in.
            std::thread::sleep(Duration::from_secs(2));
            if muelle_config::load(&muelle_config::default_path())
                .ok()
                .flatten()
                .unwrap_or_default()
                .start_panel
                && let Ok(exe) = env::current_exe()
            {
                let _ = Command::new(exe.with_file_name("muelle-settings.exe"))
                    .arg("--prepare-start-panel")
                    .spawn();
            }
        });
}

struct WinHook(HHOOK);

pub(crate) fn sync_hook(window: HWND, enabled: bool) {
    thread_local! {
        static HOOK: Cell<Option<WinHook>> = const { Cell::new(None) };
    }
    let current = HOOK.take();
    if enabled {
        HOOK.set(current.or_else(|| WinHook::install(window).ok()));
    } else {
        drop(current);
        SOLO.set(None);
        WIN_HELD.set(0);
    }
}

impl WinHook {
    pub(crate) fn install(window: HWND) -> windows::core::Result<Self> {
        TARGET.set(window);
        // The low-level hook is delivered on this message-loop thread.
        unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), None, 0) }.map(Self)
    }
}

impl Drop for WinHook {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWindowsHookEx(self.0);
        }
    }
}

unsafe extern "system" fn keyboard(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == 0 {
        let key = unsafe { &*(l.0 as *const KBDLLHOOKSTRUCT) };
        if !key.flags.contains(LLKHF_INJECTED) && handle_key(key) {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

fn handle_key(key: &KBDLLHOOKSTRUCT) -> bool {
    let up = key.flags.contains(LLKHF_UP);
    let bit = match VIRTUAL_KEY(key.vkCode as u16) {
        VK_LWIN => 1,
        VK_RWIN => 2,
        _ => {
            if !up {
                SOLO.set(None);
            }
            return false;
        }
    };
    let held = WIN_HELD.get();
    if !up {
        if held & bit == 0 {
            let modifiers = [VK_CONTROL, VK_MENU, VK_SHIFT];
            let alone = held == 0
                && modifiers
                    .iter()
                    .all(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) >= 0 });
            SOLO.set(alone.then_some(key.vkCode));
            WIN_HELD.set(held | bit);
        }
        return false;
    }

    WIN_HELD.set(held & !bit);
    if SOLO.take() != Some(key.vkCode) || !crate::app::start_panel_win_enabled() {
        return false;
    }

    // Mark the key as used before Windows receives its physical key-up.
    // All shortcut input passes through the hook as delivered by Windows.
    let input = |virtual_key, flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(virtual_key),
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let keys = [
        input(0xff, Default::default()),
        input(0xff, KEYEVENTF_KEYUP),
        input(
            key.vkCode as u16,
            KEYEVENTF_KEYUP | windows::Win32::UI::Input::KeyboardAndMouse::KEYEVENTF_EXTENDEDKEY,
        ),
    ];
    if unsafe { SendInput(&keys, size_of::<INPUT>() as i32) } == keys.len() as u32 {
        unsafe {
            let _ = PostMessageW(Some(TARGET.get()), OPEN, WPARAM(0), LPARAM(0));
        }
        return true;
    }
    false
}
