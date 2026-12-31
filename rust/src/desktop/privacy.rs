//! Windows capture preferences for windows created by this process. The
//! operating system controls which capture paths honour these preferences.
pub mod probe;
use super::pid;
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, AtomicU8, Ordering},
};
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Dwm::{DwmIsCompositionEnabled, DwmSetWindowAttribute},
    System::{
        StationsAndDesktops::{GetThreadDesktop, GetUserObjectInformationW, UOI_IO},
        SystemInformation::OSVERSIONINFOW,
        Threading::GetCurrentThreadId,
    },
    UI::WindowsAndMessaging::{
        GetWindowDisplayAffinity, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CaptureState {
    Pending = 0,
    Disabled,
    Unsupported,
    Failed,
    Requested,
    Verified,
}
impl CaptureState {
    fn from_raw(v: u8) -> Self {
        match v {
            1 => Self::Disabled,
            2 => Self::Unsupported,
            3 => Self::Failed,
            4 => Self::Requested,
            5 => Self::Verified,
            _ => Self::Pending,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "等待读取窗口状态",
            Self::Disabled => "已关闭",
            Self::Unsupported => "此系统不支持排除窗口",
            Self::Failed => "系统未能应用保护",
            Self::Requested => "系统已接受，未能回读",
            Self::Verified => "系统已确认",
        }
    }
    pub fn applied(self) -> bool {
        matches!(self, Self::Requested | Self::Verified)
    }
}

// The preference changes only while the editor is in front and the previous
// reader has been dismissed. All auxiliary windows inherit it at creation.
static REQUESTED: AtomicBool = AtomicBool::new(true);
static EDITOR: AtomicU8 = AtomicU8::new(0);
static READER: AtomicU8 = AtomicU8::new(0);
static AUX_FAILED: AtomicBool = AtomicBool::new(false);

fn build() -> u32 {
    static BUILD: OnceLock<u32> = OnceLock::new();
    *BUILD.get_or_init(|| {
        #[link(name = "ntdll")]
        unsafe extern "system" {
            fn RtlGetVersion(version: *mut OSVERSIONINFOW) -> i32;
        }
        let mut v = OSVERSIONINFOW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        // SAFETY: RtlGetVersion writes exactly the version structure size.
        if unsafe { RtlGetVersion(&mut v) } >= 0 && v.dwMajorVersion >= 10 {
            v.dwBuildNumber
        } else {
            0
        }
    })
}

pub fn system_dark() -> bool {
    use windows_sys::{
        Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
        core::w,
    };
    let mut light: u32 = 1;
    let mut size = size_of::<u32>() as u32;
    // Read the per-user app theme. Never change system preferences.
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut light as *mut u32).cast(),
            &mut size,
        )
    };
    ok == 0 && light == 0
}
pub fn supported() -> bool {
    let mut composed = 0;
    build() >= 19041 && unsafe { DwmIsCompositionEnabled(&mut composed) >= 0 } && composed != 0
}

/// Is this thread on the actual input desktop? Never sample pixels or
/// install a wheel listener from a disconnected or inactive test desktop.
pub fn input_desktop() -> bool {
    let mut active = 0i32;
    // SAFETY: GetThreadDesktop returns a borrowed desktop handle.
    unsafe {
        let h = GetThreadDesktop(GetCurrentThreadId());
        !h.is_null()
            && GetUserObjectInformationW(
                h,
                UOI_IO,
                (&mut active as *mut i32).cast(),
                size_of::<i32>() as u32,
                std::ptr::null_mut(),
            ) != 0
            && active != 0
    }
}

fn set(hwnd: HWND, on: bool) -> CaptureState {
    if hwnd.is_null() || pid(hwnd) != std::process::id() {
        return CaptureState::Failed;
    }
    // Pre-2004 Windows interprets 0x11 as black fill. Do not silently
    // substitute that behaviour for "show the underlying application".
    if on && !supported() {
        return CaptureState::Unsupported;
    }
    let want = if on { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
    // SAFETY: these are top-level HWNDs owned by this process.
    if unsafe { SetWindowDisplayAffinity(hwnd, want) } == 0 {
        return CaptureState::Failed;
    }
    let mut actual = 0u32;
    if unsafe { GetWindowDisplayAffinity(hwnd, &mut actual) } != 0 {
        if actual != want {
            return CaptureState::Failed;
        }
        if on {
            CaptureState::Verified
        } else {
            CaptureState::Disabled
        }
    } else if on {
        CaptureState::Requested
    } else {
        CaptureState::Disabled
    }
}
pub fn configure(hwnd: isize, on: bool) {
    if REQUESTED.swap(on, Ordering::AcqRel) != on {
        READER.store(0, Ordering::Release);
        AUX_FAILED.store(false, Ordering::Release);
    }
    if hwnd != 0 {
        EDITOR.store(set(hwnd as HWND, on) as u8, Ordering::Release);
    }
}
pub(super) fn reader(h: HWND) -> bool {
    let status = set(h, REQUESTED.load(Ordering::Acquire));
    READER.store(status as u8, Ordering::Release);
    status == CaptureState::Verified
}
pub(super) fn own_transparent_excluded(h: HWND) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, WS_EX_TRANSPARENT,
    };
    if h.is_null() || pid(h) != std::process::id() {
        return false;
    }
    let mut mode = 0;
    unsafe {
        GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT != 0
            && GetWindowDisplayAffinity(h, &mut mode) != 0
            && mode == WDA_EXCLUDEFROMCAPTURE
    }
}
pub fn auxiliary(h: HWND) {
    if REQUESTED.load(Ordering::Acquire) && !set(h, true).applied() {
        AUX_FAILED.store(true, Ordering::Release);
    }
}
// File pickers run their own modal message loop. The native owner handles
// minimize and restore, but the shell does not inherit display affinity.
// Stop the observer on return from the synchronous dialog, even on unwind.
pub(super) struct Modal {
    _until_closed: std::sync::mpsc::Sender<()>,
}
impl Modal {
    pub(super) fn start(owner: HWND) -> Option<Self> {
        let protect = REQUESTED.load(Ordering::Acquire) && supported();
        let (until_closed, rx) = std::sync::mpsc::channel::<()>();
        let owner = owner as isize;
        let spawned = std::thread::Builder::new()
            .name("chameleon-dialog".into())
            .spawn(move || {
                use std::sync::mpsc::RecvTimeoutError;
                use std::time::Duration;
                use windows_sys::Win32::UI::WindowsAndMessaging::*;
                let main = owner as HWND;
                let mut ms = 4;
                let mut suspended = false;
                while matches!(
                    rx.recv_timeout(Duration::from_millis(ms)),
                    Err(RecvTimeoutError::Timeout)
                ) {
                    if pid(main) != std::process::id() {
                        break;
                    }
                    // Windows can clear affinity when an owned modal is
                    // minimized. Re-check on restoration before backing off.
                    ms = 8;
                    // SAFETY: attributes are read only from a popup owned by
                    // this process and rooted in the active editor.
                    unsafe {
                        let Some(h) = super::editor_popup(owner) else {
                            continue;
                        };
                        // A shell picker can finish opening just after a hide
                        // request. Follow the owner's actual state until close.
                        if IsWindowVisible(main) == 0 || IsIconic(main) != 0 {
                            if IsWindowVisible(h) != 0 {
                                ShowWindowAsync(h, SW_HIDE);
                                suspended = true;
                            }
                            continue;
                        }
                        if suspended {
                            suspended = false;
                            ShowWindowAsync(h, SW_SHOW);
                        }
                        if !protect || IsWindowVisible(h) == 0 {
                            continue;
                        }
                        let mut flags = 0;
                        if GetWindowDisplayAffinity(h, &mut flags) == 0
                            || flags != WDA_EXCLUDEFROMCAPTURE
                        {
                            let state = set(h, true);
                            if !state.applied()
                                && IsWindowVisible(h) != 0
                                && pid(h) == std::process::id()
                            {
                                AUX_FAILED.store(true, Ordering::Release);
                            }
                        }
                        ms = 36;
                    }
                }
            });
        if spawned.is_err() {
            AUX_FAILED.store(true, Ordering::Release);
            return None;
        }
        Some(Self {
            _until_closed: until_closed,
        })
    }
}
pub fn state() -> (CaptureState, CaptureState, bool) {
    (
        CaptureState::from_raw(EDITOR.load(Ordering::Acquire)),
        CaptureState::from_raw(READER.load(Ordering::Acquire)),
        AUX_FAILED.load(Ordering::Acquire),
    )
}

/// Apply the system frame only to the main top-level window. An unsupported
/// attribute simply leaves the ordinary Win32 frame in place.
pub fn frame(hwnd: isize, dark: bool) {
    super::chrome::set_dark(dark);
    let h = hwnd as HWND;
    if h.is_null() || pid(h) != std::process::id() {
        return;
    }
    let set_attr = |id: u32, value: i32| {
        // SAFETY: each selected DWMWINDOWATTRIBUTE takes a 32-bit value.
        unsafe {
            DwmSetWindowAttribute(
                h,
                id,
                (&value as *const i32).cast(),
                size_of::<i32>() as u32,
            );
        }
    };
    if build() >= 17763 {
        set_attr(if build() >= 18985 { 20 } else { 19 }, i32::from(dark));
    }
    if build() >= 22000 {
        set_attr(33, 2)
    }
    if build() >= 22621 {
        set_attr(38, 2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn affinity_round_trip_on_an_unshown_own_layer() {
        assert_eq!(set(std::ptr::null_mut(), true), CaptureState::Failed);
        let overlay = super::super::Overlay::new().unwrap();
        let observed = set(overlay.hwnd, true);
        if supported() {
            assert!(observed.applied(), "display affinity {observed:?}");
            assert_eq!(set(overlay.hwnd, false), CaptureState::Disabled);
            assert!(set(overlay.hwnd, true).applied());
        } else {
            assert_eq!(observed, CaptureState::Unsupported)
        }
        assert!(!overlay.visible);
    }
}
