//! Windows notification-area integration for Ion's single GPUI window.
use std::{
    cell::Cell,
    hash::{DefaultHasher, Hash, Hasher},
    mem::size_of,
};
use windows::{
    Win32::{
        Foundation::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, PCWSTR, w},
};

const ICON: u32 = 1;
const EVENT: u32 = WM_APP + 143;
const REOPEN: u32 = WM_APP + 144;
const KEY_SELECT: u32 = NIN_SELECT | 1;
const SHOW: i32 = 1;
const EXIT: i32 = 2;
thread_local! { static EXIT_REQUEST:Cell<bool>=const { Cell::new(false) }; }

pub fn update_launch() -> bool {
    std::env::args_os().any(|s| s == "--update-start" || s == "--update-rollback")
}

// A launch from the shortcut can bring back a hidden window. Test copies,
// rehearsal sessions and the updater must not attach to another installation.
fn marker() -> HSTRING {
    let mut hash = DefaultHasher::new();
    std::env::current_exe().ok().hash(&mut hash);
    crate::storage::rehearsal().hash(&mut hash);
    HSTRING::from(format!("Ion.Main.{:016x}", hash.finish()))
}
pub fn reopen_existing() -> bool {
    if update_launch() {
        return false;
    }
    let key = marker();
    let mut previous = None;
    unsafe {
        while let Ok(hwnd) = FindWindowExW(None, previous, PCWSTR::null(), w!("Ion")) {
            previous = Some(hwnd);
            if GetPropW(hwnd, &key).is_invalid() {
                continue;
            }
            if std::env::args_os().any(|s| s == "--startup") {
                return true;
            }
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let _ = AllowSetForegroundWindow(pid);
            return PostMessageW(Some(hwnd), REOPEN, WPARAM(0), LPARAM(0)).is_ok();
        }
    }
    false
}

fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON,
        ..Default::default()
    }
}

fn register(hwnd: HWND) -> bool {
    let mut n = data(hwnd);
    n.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    n.uCallbackMessage = EVENT;
    for (to, ch) in n.szTip.iter_mut().zip("Ion · GPU monitor".encode_utf16()) {
        *to = ch;
    }
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return false;
        };
        // MAKEINTRESOURCEW(1) encodes the icon resource ID in the pointer.
        let Ok(rocket) = LoadIconW(Some(module.into()), PCWSTR(std::ptr::without_provenance(1)))
        else {
            return false;
        };
        n.hIcon = rocket;
        if Shell_NotifyIconW(NIM_MODIFY, &n).as_bool() {
            return true;
        }
        if !Shell_NotifyIconW(NIM_ADD, &n).as_bool() {
            return false;
        }
        n.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let _ = Shell_NotifyIconW(NIM_SETVERSION, &n);
    }
    true
}

pub fn ensure_access(hwnd: HWND, timed_out: bool) -> bool {
    if unsafe { IsWindowVisible(hwnd).as_bool() } || register(hwnd) {
        return true;
    }
    if timed_out {
        show(hwnd);
    }
    timed_out
}

pub struct Tray(HWND);
impl Tray {
    pub fn install(hwnd: HWND) -> (Option<Self>, bool) {
        unsafe {
            let restart = RegisterWindowMessageW(w!("TaskbarCreated"));
            if !SetWindowSubclass(hwnd, Some(callback), ICON as usize, restart as usize).as_bool() {
                return (None, false);
            }
            let _ = SetPropW(
                hwnd,
                &marker(),
                Some(HANDLE(std::ptr::without_provenance_mut(1))),
            );
            (Some(Self(hwnd)), register(hwnd))
        }
    }
    pub fn hide(&self) -> bool {
        // Recheck Explorer before taking away the taskbar restore affordance.
        if !register(self.0) {
            return false;
        }
        unsafe {
            // WM_SIZE/SIZE_MINIMIZED releases GPUI's full-size render targets.
            if !IsIconic(self.0).as_bool() {
                let _ = ShowWindow(self.0, SW_MINIMIZE);
            }
            let _ = ShowWindow(self.0, SW_HIDE);
        }
        true
    }
}
fn remove(hwnd: HWND) {
    unsafe {
        if RemoveWindowSubclass(hwnd, Some(callback), ICON as usize).as_bool() {
            let _ = Shell_NotifyIconW(NIM_DELETE, &data(hwnd));
            let _ = RemovePropW(hwnd, &marker());
        }
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        remove(self.0)
    }
}

pub fn take_exit() -> bool {
    EXIT_REQUEST.replace(false)
}
pub fn show(hwnd: HWND) {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else if !IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}
pub fn inactive(hwnd: HWND) -> bool {
    unsafe { IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() }
}

#[derive(Debug, PartialEq)]
enum Event {
    Show,
    Menu,
}
fn decode(wp: WPARAM, lp: LPARAM) -> Option<Event> {
    let id = lp.0 as u32 >> 16;
    let modern = id != 0;
    if (modern && id != ICON) || (!modern && wp.0 != ICON as usize) {
        return None;
    }
    match lp.0 as u16 as u32 {
        NIN_SELECT | KEY_SELECT | WM_LBUTTONDBLCLK => Some(Event::Show),
        WM_CONTEXTMENU => Some(Event::Menu),
        WM_LBUTTONUP if !modern => Some(Event::Show),
        WM_RBUTTONUP if !modern => Some(Event::Menu),
        _ => None,
    }
}
fn menu(hwnd: HWND) -> i32 {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return 0;
        };
        let id = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: hwnd,
            uID: ICON,
            ..Default::default()
        };
        let mut pos = POINT::default();
        if let Ok(rect) = Shell_NotifyIconGetRect(&id) {
            pos.x = (rect.left + rect.right) / 2;
            pos.y = (rect.top + rect.bottom) / 2;
        } else {
            let _ = GetCursorPos(&mut pos);
        }
        let _ = AppendMenuW(menu, MF_STRING, SHOW as usize, w!("Open Ion"));
        let _ = AppendMenuW(menu, MF_STRING, EXIT as usize, w!("Exit Ion"));
        let _ = SetMenuDefaultItem(menu, SHOW as u32, 0);
        let _ = SetForegroundWindow(hwnd);
        let selected = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            pos.x,
            pos.y,
            None,
            hwnd,
            None,
        )
        .0;
        let _ = DestroyMenu(menu);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        if selected == 0 {
            let _ = Shell_NotifyIconW(NIM_SETFOCUS, &data(hwnd));
        }
        selected
    }
}

unsafe extern "system" fn callback(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _: usize,
    restart: usize,
) -> LRESULT {
    unsafe {
        match msg {
            EVENT => {
                let cmd = match decode(wp, lp) {
                    Some(Event::Show) => SHOW,
                    Some(Event::Menu) => menu(hwnd),
                    None => 0,
                };
                match cmd {
                    SHOW => show(hwnd),
                    EXIT => {
                        EXIT_REQUEST.set(true);
                        if PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).is_err() {
                            EXIT_REQUEST.set(false);
                            show(hwnd)
                        }
                    }
                    _ => {}
                }
                return LRESULT(0);
            }
            REOPEN => {
                show(hwnd);
                return LRESULT(0);
            }
            WM_NCDESTROY => remove(hwnd),
            _ if restart != 0
                && msg as usize == restart
                && !register(hwnd)
                && !IsWindowVisible(hwnd).as_bool() =>
            {
                show(hwnd)
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

#[test]
fn notification_events_are_scoped_and_not_duplicated() {
    let modern = |event| decode(WPARAM(0), LPARAM(((ICON << 16) | event) as isize));
    assert_eq!(modern(NIN_SELECT), Some(Event::Show));
    assert_eq!(modern(KEY_SELECT), Some(Event::Show));
    assert_eq!(modern(WM_CONTEXTMENU), Some(Event::Menu));
    assert_eq!(modern(WM_RBUTTONUP), None);
    assert_eq!(
        decode(WPARAM(ICON as usize), LPARAM(WM_LBUTTONUP as isize)),
        Some(Event::Show)
    );
    assert_eq!(
        decode(WPARAM(0), LPARAM(((2u32 << 16) | NIN_SELECT) as isize)),
        None
    );
}
