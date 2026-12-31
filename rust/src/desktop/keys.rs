//! RegisterHotKey and Shell_NotifyIcon live on one dedicated message thread.
//! The editor receives simple actions even when it is minimized.
mod menu;
mod signals;
use super::handle;
use anyhow::{Context, Result};
pub use signals::{Status, Tray};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::io;
use std::ptr::{null, null_mut};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, Sender},
};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows_sys::Win32::{
    Foundation::{ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::KeyboardAndMouse::*,
        Shell::{
            NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_SETVERSION, NIN_SELECT,
            NINF_KEY, NOTIFYICON_VERSION, NOTIFYICONDATAW, Shell_NotifyIconW,
        },
        WindowsAndMessaging::*,
    },
};
use windows_sys::core::w;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    Select,
    Home,
    ShowReader,
    Start,
    Toggle,
    Previous,
    Next,
    Compare,
    ResumeText,
    Edit,
    Library,
    Settings,
    Refresh,
    Scene,
    Direct,
    Wheel,
    DirectInput,
    WheelUp,
    WheelDown,
    Boss,
    Exit,
    CloseReader,
    Reattach,
    ReattachDone,
    Detached,
    AutoScene,
    Remember,
    Hover,
    Contents,
    Find,
    PrevChapter,
    NextChapter,
    PinToolbar,
    CycleStep,
    OpacityDown,
    OpacityUp,
    OpacityReset,
    Resample,
    Adjust(u8, bool),
}
pub const KEY_COUNT: usize = 14;
impl Action {
    pub const KEYS: [Self; KEY_COUNT] = [
        Self::Select,
        Self::Toggle,
        Self::Previous,
        Self::Next,
        Self::Compare,
        Self::Edit,
        Self::Scene,
        Self::Direct,
        Self::Start,
        Self::Wheel,
        Self::Boss,
        Self::Exit,
        Self::Reattach,
        Self::Home,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Select => "框选区域",
            Self::Home => "唤回主页",
            Self::ShowReader => "打开变色龙",
            Self::Start => "开始阅读",
            Self::Toggle => "隐藏 / 恢复（备用）",
            Self::Previous => "上一页",
            Self::Next => "下一页",
            Self::Compare => "暂看原图",
            Self::ResumeText => "恢复正文",
            Self::Edit => "打开主窗口",
            Self::Library => "书架",
            Self::Settings => "阅读设置",
            Self::Refresh => "重新识别",
            Self::Scene => "恢复场景 / 重吸附",
            Self::Direct => "悬浮调试",
            Self::Wheel => "滚轮阅读",
            Self::DirectInput => "编辑操作",
            Self::WheelUp => "向上滚动",
            Self::WheelDown => "向下滚动",
            Self::Boss => "老板键 · 隐藏 / 恢复",
            Self::Exit => "快速退出",
            Self::CloseReader => "关闭阅读",
            Self::Reattach => "重吸附",
            Self::ReattachDone => "重吸附完成",
            Self::Detached => "等待重新定位",
            Self::AutoScene => "自动恢复",
            Self::Remember => "保存为场景",
            Self::Hover => "移开隐藏",
            Self::Contents => "目录",
            Self::Find => "搜索正文",
            Self::PrevChapter => "上一章",
            Self::NextChapter => "下一章",
            Self::PinToolbar => "固定工具栏",
            Self::CycleStep => "切换翻页方式",
            Self::OpacityDown => "降低不透明度",
            Self::OpacityUp => "提高不透明度",
            Self::OpacityReset => "恢复不透明度",
            Self::Resample => "重采样",
            Self::Adjust(..) => "调整字体",
        }
    }
    pub fn default_key(self) -> &'static str {
        match self {
            Self::Select => "Ctrl+Alt+S",
            Self::Scene => "Ctrl+Alt+R",
            Self::Direct => "Ctrl+Alt+D",
            Self::Boss => "Alt+Z",
            Self::Home => "Ctrl+O",
            Self::Next => "Ctrl+Up",
            Self::Previous => "Ctrl+Down",
            _ => "",
        }
    }
}

fn parse_key(value: &str) -> Option<(u32, u32)> {
    let upper = value.trim().to_ascii_uppercase();
    let mut parts = upper.split('+').map(str::trim);
    let key = parts.next_back()?;
    let mut mods = 0;
    for part in parts {
        let bit = match part {
            "CTRL" | "CONTROL" => MOD_CONTROL,
            "ALT" => MOD_ALT,
            "SHIFT" => MOD_SHIFT,
            "WIN" | "META" | "SUPER" => MOD_WIN,
            _ => return None,
        };
        if mods & bit != 0 {
            return None;
        }
        mods |= bit;
    }
    let vk = match key {
        "LEFT" | "←" => VK_LEFT,
        "RIGHT" | "→" => VK_RIGHT,
        "UP" | "↑" => VK_UP,
        "DOWN" | "↓" => VK_DOWN,
        "PAGEUP" | "PGUP" => VK_PRIOR,
        "PAGEDOWN" | "PGDN" => VK_NEXT,
        "HOME" => VK_HOME,
        "END" => VK_END,
        "INSERT" | "INS" => VK_INSERT,
        "DELETE" | "DEL" => VK_DELETE,
        "SPACE" | "空格" => VK_SPACE,
        "PAUSE" => VK_PAUSE,
        "ENTER" | "RETURN" => VK_RETURN,
        k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => u16::from(k.as_bytes()[0]),
        k => {
            let n = k.strip_prefix('F')?.parse::<u16>().ok()?;
            if !(1..=24).contains(&n) {
                return None;
            }
            VK_F1 + n - 1
        }
    };
    if mods == 0 && !(VK_F1..=VK_F24).contains(&vk) {
        return None;
    }
    Some((mods | MOD_NOREPEAT, u32::from(vk)))
}

pub fn valid_key(key: &str) -> bool {
    key.trim().is_empty() || parse_key(key).is_some()
}

pub fn duplicate_keys(keys: &[String]) -> bool {
    let mut seen = std::collections::HashSet::new();
    keys.iter()
        .filter_map(|s| parse_key(s))
        .any(|k| !seen.insert(k))
}

const FIRST: i32 = 0x4a70;
const TRAY: u32 = WM_APP + 301;
const CONFIGURE: u32 = WM_APP + 303;
const TOOL_COMMAND: u32 = WM_APP + 305;
const BAR: [Action; 40] = [
    Action::Previous,
    Action::Next,
    Action::Toggle,
    Action::Compare,
    Action::Library,
    Action::Settings,
    Action::Refresh,
    Action::Edit,
    Action::Direct,
    Action::Wheel,
    Action::DirectInput,
    Action::WheelUp,
    Action::WheelDown,
    Action::Reattach,
    Action::ReattachDone,
    Action::Hover,
    Action::Contents,
    Action::Find,
    Action::PrevChapter,
    Action::NextChapter,
    Action::Detached,
    Action::ResumeText,
    Action::Remember,
    Action::PinToolbar,
    Action::CycleStep,
    Action::OpacityDown,
    Action::OpacityUp,
    Action::OpacityReset,
    Action::Resample,
    Action::Adjust(0, false),
    Action::Adjust(0, true),
    Action::Adjust(1, false),
    Action::Adjust(1, true),
    Action::Adjust(2, false),
    Action::Adjust(2, true),
    Action::Adjust(3, false),
    Action::Adjust(3, true),
    Action::Adjust(4, false),
    Action::Adjust(4, true),
    Action::CloseReader,
];
const REQUEST_EDIT: u32 = WM_APP + 304;
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

/// Send the same editor request as a tray click to a verified running instance.
pub(crate) fn request_edit(hwnd: isize) -> bool {
    hwnd != 0 && unsafe { PostMessageW(hwnd as HWND, REQUEST_EDIT, 0, 0) != 0 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Signal {
    Edit,
    Menu,
    Hotkey(usize),
    Bar(Action),
    Configure,
    Readd,
    Status,
    Tick,
}

// Each Host has its own thread. A popup runs a nested message loop, and a
// SendMessage notification bypasses GetMessage's return value altogether.
// Keep signals until the outer loop can safely invoke the application.
thread_local! {
    static PENDING: RefCell<VecDeque<Signal>> = const { RefCell::new(VecDeque::new()) };
    static IN_MENU: Cell<bool> = const { Cell::new(false) };
    static MENU_DIRTY: Cell<bool> = const { Cell::new(false) };
}

fn tray_signal(param: LPARAM) -> Option<Signal> {
    match (param as u32) & 0xffff {
        WM_LBUTTONUP | WM_LBUTTONDBLCLK | NIN_SELECT | NIN_KEYSELECT => Some(Signal::Edit),
        WM_RBUTTONUP | WM_CONTEXTMENU => Some(Signal::Menu),
        _ => None,
    }
}

fn menu_actions(reading: bool, tray: &Tray) -> Vec<(Action, &'static str)> {
    use Action::*;
    let state = tray.status();
    let mut items = match state {
        Status::Hidden => return vec![(Boss, "恢复"), (Home, "唤回主页"), (Exit, "退出变色龙")],
        Status::Waiting => vec![
            (Edit, "打开变色龙"),
            (Scene, if reading { "重吸附" } else { "重新定位" }),
            (Select, "重新框选"),
            (Settings, "设置"),
        ],
        Status::Selecting | Status::Measuring => vec![(Edit, "返回主窗口")],
        Status::Editing => vec![(Edit, "打开变色龙"), (Direct, "完成微调")],
        _ if reading => vec![
            (Edit, "打开工作台"),
            (Direct, "框内微调"),
            (Select, "重新框选"),
            (Remember, "保存为场景"),
            (Hover, "移开隐藏"),
            (Wheel, "滚轮翻页"),
            (Previous, "上一页"),
            (Next, "下一页"),
            (Contents, "书架与目录"),
            (Settings, "设置"),
        ],
        _ => vec![
            (Edit, "打开变色龙"),
            (Start, "继续阅读"),
            (Select, "框选屏幕"),
            (Scene, "恢复场景"),
            (Library, "书架"),
            (Settings, "设置"),
        ],
    };
    if reading && state != Status::Editing {
        items.push((CloseReader, "关闭阅读"));
    }
    if state != Status::Editing {
        items.push((Home, "唤回主页"));
    }
    tray.personalize(&mut items);
    items.extend([(Boss, "隐藏"), (Exit, "退出变色龙")]);
    items
}

fn group_start(cmd: Action) -> bool {
    matches!(
        cmd,
        Action::Hover | Action::Contents | Action::Library | Action::Boss
    )
}

struct Host(HWND);
impl Host {
    fn new() -> Result<Self> {
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(tray_proc),
                hInstance: GetModuleHandleW(null()),
                lpszClassName: w!("Chameleon.Shortcuts"),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(io::Error::last_os_error()).context("无法注册快捷键窗口");
            }
            // A hidden top-level window receives TaskbarCreated after Explorer
            // restarts. A message-only window would miss the broadcast.
            let hwnd = handle(
                CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    class.lpszClassName,
                    w!("变色龙 · 托盘"),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    null_mut(),
                    null_mut(),
                    class.hInstance,
                    null(),
                ),
                "无法创建快捷键窗口",
            )?;
            let taskbar = RegisterWindowMessageW(w!("TaskbarCreated"));
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, taskbar as isize);
            Ok(Self(hwnd))
        }
    }

    fn add_icon(&self) -> bool {
        if cfg!(test) {
            // Native dispatch tests send shell messages directly to this hidden
            // window. Keep test icons off the user's notification area.
            return false;
        }
        unsafe {
            let mut info = self.icon_info();
            let instance = GetModuleHandleW(null());
            for resource in [1usize, 32512] {
                info.hIcon = LoadImageW(
                    instance,
                    resource as _,
                    IMAGE_ICON,
                    GetSystemMetrics(SM_CXSMICON),
                    GetSystemMetrics(SM_CYSMICON),
                    LR_SHARED,
                );
                if !info.hIcon.is_null() {
                    break;
                }
            }
            if info.hIcon.is_null() {
                info.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
            }
            info.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            info.uCallbackMessage = TRAY;
            for (slot, code) in info
                .szTip
                .iter_mut()
                .zip("变色龙 · 点击打开".encode_utf16())
            {
                *slot = code;
            }
            if Shell_NotifyIconW(NIM_ADD, &info) == 0 {
                return false;
            }
            // Request keyboard selection notifications after each icon add.
            // The fallback shell still sends ordinary mouse messages.
            info.Anonymous.uVersion = NOTIFYICON_VERSION;
            Shell_NotifyIconW(NIM_SETVERSION, &info);
            true
        }
    }

    fn sync_icon(&self, status: &Tray, installed: &AtomicBool) {
        if status.show_icon() {
            if !installed.load(Ordering::Acquire) {
                installed.store(self.add_icon(), Ordering::Release);
            }
        } else if installed.swap(false, Ordering::AcqRel) {
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &self.icon_info());
            }
        }
        status.changed(self);
    }

    fn icon_info(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.0,
            uID: 1,
            ..Default::default()
        }
    }

    fn uninstall(&self) {
        for index in 0..Action::KEYS.len() {
            unsafe {
                UnregisterHotKey(self.0, FIRST + index as i32);
            }
        }
    }

    fn register(&self, idx: usize, key: &str) -> bool {
        key.trim().is_empty()
            || parse_key(key).is_some_and(|(mods, vk)| unsafe {
                RegisterHotKey(self.0, FIRST + idx as i32, mods, vk) != 0
            })
    }
    fn install(&self, keys: &[String; KEY_COUNT]) -> Vec<Action> {
        self.uninstall();
        keys.iter()
            .enumerate()
            .filter_map(|(i, key)| (!self.register(i, key)).then_some(Action::KEYS[i]))
            .collect()
    }

    fn menu(&self, reading: bool, tray: &Tray, keys: &[String; KEY_COUNT]) -> Option<Action> {
        let actions = menu_actions(reading, tray);
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return None;
            }
            for (idx, (action, label)) in actions.iter().enumerate() {
                if idx != 0 && group_start(*action) {
                    AppendMenuW(menu, MF_SEPARATOR, 0, null());
                }
                let title = menu::title(*action, label, keys);
                AppendMenuW(menu, MF_STRING, idx + 1, title.as_ptr());
            }
            let mut pos = POINT::default();
            GetCursorPos(&mut pos);
            SetForegroundWindow(self.0);
            IN_MENU.set(true);
            let choice = TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                pos.x,
                pos.y,
                0,
                self.0,
                null(),
            );
            IN_MENU.set(false);
            // A bottom-layer change may have put the reader on hold while
            // the shell was inside its menu loop. Flush deferred status.
            if MENU_DIRTY.replace(false) {
                PostMessageW(self.0, signals::CHANGED, 0, 0);
            }
            PostMessageW(self.0, WM_NULL, 0, 0);
            DestroyMenu(menu);
            choice
                .checked_sub(1)
                .and_then(|i| actions.get(i as usize))
                .map(|&(action, _)| action)
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.uninstall();
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &self.icon_info());
            DestroyWindow(self.0);
        }
    }
}

unsafe extern "system" fn tray_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let signal = match msg {
            WM_FONTCHANGE => {
                crate::font_index::fonts_changed();
                return 0;
            }
            WM_CLOSE => {
                PostQuitMessage(0);
                return 0;
            }
            TRAY => tray_signal(lp),
            TOOL_COMMAND => BAR.get(wp).copied().map(Signal::Bar),
            REQUEST_EDIT => Some(Signal::Edit),
            signals::CHANGED => Some(Signal::Status),
            WM_TIMER if wp == signals::TICK && !IN_MENU.get() => Some(Signal::Tick),
            CONFIGURE => Some(Signal::Configure),
            WM_HOTKEY => Some(Signal::Hotkey(wp.wrapping_sub(FIRST as usize))),
            n if n >= 0xc000 && n as isize == GetWindowLongPtrW(hwnd, GWLP_USERDATA) => {
                Some(Signal::Readd)
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        };
        if let Some(signal) = signal {
            if IN_MENU.get() {
                if signal == Signal::Status {
                    MENU_DIRTY.set(true);
                    return 0;
                }
                if matches!(signal, Signal::Menu | Signal::Tick) {
                    return 0;
                }
                EndMenu();
            }
            PENDING.with_borrow_mut(|events| events.push_back(signal));
            // When sent synchronously, GetMessage can remain asleep until a
            // *posted* message arrives. The posted no-op wakes it safely.
            if InSendMessageEx(null()) != ISMEX_NOSEND {
                PostMessageW(hwnd, WM_NULL, 0, 0);
            }
        }
        0
    }
}

struct Request {
    keys: Option<[String; KEY_COUNT]>,
    reply: Sender<Vec<Action>>,
}

fn scoped_chord(action: Action, key: &str, reading: bool, free: bool, status: Status) -> bool {
    if reading && matches!(action, Action::Scene | Action::Reattach) {
        return status == Status::Waiting;
    }
    if matches!(action, Action::Next | Action::Previous)
        && key.eq_ignore_ascii_case(action.default_key())
    {
        return (reading || free) && status != Status::Hidden;
    }
    true
}
pub struct Hotkeys {
    hwnd: isize,
    rx: Receiver<Action>,
    tx: Sender<Request>,
    tray: Arc<AtomicBool>,
    reading: Arc<AtomicBool>,
    free: Arc<AtomicBool>,
    scope_errors: Receiver<Vec<Action>>,
    failed: Vec<Action>,
    pending_retry: Option<Receiver<Vec<Action>>>,
    thread: Option<JoinHandle<()>>,
}
impl Hotkeys {
    pub fn new(keys: [String; KEY_COUNT], wake: impl Fn(Action) + Send + 'static) -> Result<Self> {
        Self::with_tray(keys, Tray::default(), wake)
    }
    pub fn with_tray(
        keys: [String; KEY_COUNT],
        status: Tray,
        wake: impl Fn(Action) + Send + 'static,
    ) -> Result<Self> {
        let (event_tx, rx) = mpsc::sync_channel(128);
        let (tx, requests) = mpsc::channel::<Request>();
        let (ready, started) = mpsc::channel();
        let tray = Arc::new(AtomicBool::new(false));
        let installed = tray.clone();
        let reading = Arc::new(AtomicBool::new(false));
        let active = reading.clone();
        let free = Arc::new(AtomicBool::new(false));
        let floating = free.clone();
        let (changed, scope_errors) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("chameleon-shortcuts".into())
            .spawn(move || {
                let host = match Host::new() {
                    Ok(host) => host,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                status.bind(host.0);
                host.sync_icon(&status, &installed);
                let mut pulse = signals::Pulse::default();
                let effective = |keys: &[String; KEY_COUNT]| -> [String; KEY_COUNT] {
                    std::array::from_fn(|i| {
                        if scoped_chord(
                            Action::KEYS[i],
                            &keys[i],
                            active.load(Ordering::Acquire),
                            floating.load(Ordering::Acquire),
                            status.status(),
                        ) {
                            keys[i].clone()
                        } else {
                            String::new()
                        }
                    })
                };
                let mut configured = keys;
                let mut current = effective(&configured);
                let mut failed = host.install(&current);
                if ready.send(Ok((host.0 as isize, failed.clone()))).is_err() {
                    return;
                }
                let mut msg = MSG::default();
                'messages: while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
                    unsafe {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    while let Some(signal) = PENDING.with_borrow_mut(VecDeque::pop_front) {
                        let event = match signal {
                            Signal::Hotkey(id) => Action::KEYS
                                .get(id)
                                .copied()
                                .filter(|a| !failed.contains(a) && !current[id].trim().is_empty()),
                            Signal::Bar(a) => active.load(Ordering::Acquire).then_some(a),
                            Signal::Edit => Some(if active.load(Ordering::Acquire) {
                                Action::ShowReader
                            } else {
                                Action::Edit
                            }),
                            Signal::Tick => pulse.tick(&status),
                            Signal::Status => {
                                let desired = effective(&configured);
                                if current != desired {
                                    for (i, key) in desired.iter().enumerate() {
                                        if current[i] == *key {
                                            continue;
                                        }
                                        unsafe {
                                            UnregisterHotKey(host.0, FIRST + i as i32);
                                        }
                                        let action = Action::KEYS[i];
                                        failed.retain(|a| *a != action);
                                        if !host.register(i, key) {
                                            failed.push(action);
                                        }
                                    }
                                    current = desired;
                                    let _ = changed.send(failed.clone());
                                }
                                host.sync_icon(&status, &installed);
                                None
                            }
                            Signal::Menu => {
                                let mut enabled = current.clone();
                                for (i, action) in Action::KEYS.iter().enumerate() {
                                    if failed.contains(action) {
                                        enabled[i].clear();
                                    }
                                }
                                host.menu(active.load(Ordering::Acquire), &status, &enabled)
                            }
                            Signal::Configure => {
                                while let Ok(req) = requests.try_recv() {
                                    if let Some(keys) = req.keys {
                                        configured = keys;
                                        current = effective(&configured);
                                        failed = host.install(&current);
                                    } else {
                                        // Retry only occupied chords. An external window switch
                                        // must not tear down unrelated, working shortcuts.
                                        for (i, key) in current.iter().enumerate() {
                                            let action = Action::KEYS[i];
                                            if failed.contains(&action) && host.register(i, key) {
                                                failed.retain(|a| *a != action);
                                            }
                                        }
                                    }
                                    let _ = req.reply.send(failed.clone());
                                }
                                None
                            }
                            Signal::Readd => {
                                installed.store(false, Ordering::Release);
                                host.sync_icon(&status, &installed);
                                None
                            }
                        };
                        if let Some(action) = event {
                            // The owner may be minimized for hours. This optional
                            // observer must not block or accumulate drag events.
                            if let Err(mpsc::TrySendError::Disconnected(_)) =
                                event_tx.try_send(action)
                            {
                                break 'messages;
                            }
                            wake(action);
                        }
                    }
                }
                status.bind(null_mut());
                installed.store(false, Ordering::Release);
            })?;
        let (hwnd, failed) = started.recv().context("快捷键线程无法初始化")??;
        Ok(Self {
            hwnd,
            rx,
            tx,
            tray,
            reading,
            free,
            scope_errors,
            failed,
            pending_retry: None,
            thread: Some(thread),
        })
    }

    pub fn poll(&self) -> Option<Action> {
        self.rx.try_recv().ok()
    }
    pub fn failed(&self) -> &[Action] {
        &self.failed
    }
    pub fn tray(&self) -> bool {
        self.tray.load(Ordering::Acquire)
    }
    pub fn native_handle(&self) -> isize {
        self.hwnd
    }
    pub fn poster(&self) -> impl Fn(Action) + Send + 'static {
        let handle = self.hwnd;
        move |action| {
            if let Some(i) = BAR.iter().position(|a| *a == action) {
                unsafe {
                    PostMessageW(handle as HWND, TOOL_COMMAND, i, 0);
                }
            }
        }
    }
    pub fn set_reading(&self, reading: bool) {
        if self.reading.swap(reading, Ordering::AcqRel) != reading {
            self.update_scope();
        }
    }
    pub fn set_free_reading(&self, on: bool) {
        if self.free.swap(on, Ordering::AcqRel) != on {
            self.update_scope();
        }
    }
    fn update_scope(&self) {
        unsafe {
            PostMessageW(self.hwnd as HWND, signals::CHANGED, 0, 0);
        }
    }
    pub fn poll_scope(&mut self) {
        while let Ok(failed) = self.scope_errors.try_recv() {
            self.failed = failed;
        }
    }

    fn request(&self, keys: Option<[String; KEY_COUNT]>) -> Result<Receiver<Vec<Action>>> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(Request { keys, reply })
            .map_err(|_| anyhow::anyhow!("快捷键线程已退出"))?;
        super::checked(
            unsafe { PostMessageW(self.hwnd as HWND, CONFIGURE, 0, 0) },
            "更新快捷键失败",
        )?;
        Ok(rx)
    }

    /// A tray menu can keep its message thread occupied until the user dismisses
    /// it. Never wait on that thread as part of a paint or focus change.
    pub fn retry_failed(&mut self) {
        if !self.failed.is_empty() && self.pending_retry.is_none() {
            self.pending_retry = self.request(None).ok();
        }
    }

    pub fn retry_pending(&mut self) -> bool {
        let Some(rx) = &self.pending_retry else {
            return false;
        };
        match rx.try_recv() {
            Ok(failed) => self.failed = failed,
            Err(mpsc::TryRecvError::Empty) => return true,
            Err(mpsc::TryRecvError::Disconnected) => {}
        }
        self.pending_retry = None;
        false
    }

    pub fn configure(&mut self, keys: [String; KEY_COUNT]) -> Result<()> {
        self.pending_retry = None;
        self.poll_scope();
        self.failed = self
            .request(Some(keys))?
            .recv_timeout(Duration::from_secs(3))
            .context("未收到快捷键注册结果")?;
        Ok(())
    }
}
impl Drop for Hotkeys {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            if !thread.is_finished() {
                unsafe {
                    PostMessageW(self.hwnd as HWND, WM_CANCELMODE, 0, 0);
                    PostMessageW(self.hwnd as HWND, WM_CLOSE, 0, 0);
                }
            }
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tray_actions_follow_reading_state() {
        let tray = Tray::default();
        assert!(
            !menu_actions(false, &tray)
                .iter()
                .any(|(a, _)| *a == Action::Start)
        );
        tray.set_resumable(true);
        assert_eq!(menu_actions(false, &tray)[1], (Action::Start, "继续阅读"));
        tray.set(Status::Reading);
        tray.show_actions(true, true, true);
        let active = menu_actions(true, &tray);
        assert!(active.contains(&(Action::Remember, "保存为场景")));
        assert!(active.contains(&(Action::CloseReader, "关闭阅读")));
        assert!(active.contains(&(Action::Hover, "关闭移开隐藏")));
        assert!(
            !active
                .iter()
                .any(|(a, _)| matches!(a, Action::Previous | Action::Next))
        );
        tray.show_actions(false, false, false);
        assert!(menu_actions(true, &tray).contains(&(Action::Previous, "上一页")));
        tray.set(Status::Editing);
        let edit = menu_actions(true, &tray);
        assert_eq!(edit[1], (Action::Direct, "完成微调"));
        assert!(edit.len() <= 4);
        assert!(active.contains(&(Action::Home, "唤回主页")));
        tray.set(Status::Hidden);
        assert_eq!(menu_actions(true, &tray)[0], (Action::Boss, "恢复"));
        tray.set(Status::Waiting);
        assert_eq!(menu_actions(true, &tray)[1], (Action::Scene, "重吸附"));
        assert_eq!(active[0], (Action::Edit, "打开工作台"));
        assert!(!active.iter().any(|(a, _)| *a == Action::Reattach));
        assert_eq!(Action::KEYS[8], Action::Start);
        assert!(Action::Start.default_key().is_empty());
        assert_eq!(tray_signal(WM_RBUTTONUP as _), Some(Signal::Menu));
        assert_eq!(tray_signal(WM_CONTEXTMENU as _), Some(Signal::Menu));
        assert_eq!(tray_signal(WM_MOUSEMOVE as _), None);
    }

    #[test]
    fn tray_handles_sent_posted_and_keyboard_notifications() {
        let (tx, rx) = mpsc::channel();
        let mut keys = Hotkeys::new(Default::default(), move |action| {
            let _ = tx.send(action);
        })
        .unwrap();
        let hwnd = keys.native_handle() as HWND;
        for code in [WM_LBUTTONUP, WM_LBUTTONDBLCLK, NIN_SELECT, NIN_KEYSELECT] {
            // Even a synchronous shell callback must wake an otherwise idle
            // message loop. Wait for each action before sending another.
            assert_ne!(
                unsafe {
                    SendMessageTimeoutW(
                        hwnd,
                        TRAY,
                        1,
                        code as _,
                        SMTO_ABORTIFHUNG,
                        2000,
                        null_mut(),
                    )
                },
                0
            );
            assert_eq!(
                rx.recv_timeout(Duration::from_secs(2)).unwrap(),
                Action::Edit
            );
            assert_eq!(keys.poll(), Some(Action::Edit));
        }
        assert_ne!(unsafe { PostMessageW(hwnd, TRAY, 1, WM_LBUTTONUP as _) }, 0);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            Action::Edit
        );
        assert!(request_edit(keys.native_handle()));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            Action::Edit
        );
        keys.configure(Default::default()).unwrap();
        assert!(rx.try_recv().is_err());
        keys.set_reading(true);
        assert_ne!(unsafe { PostMessageW(hwnd, TRAY, 1, WM_LBUTTONUP as _) }, 0);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            Action::ShowReader
        );
        let dispatch = keys.poster();
        for event in BAR {
            dispatch(event);
            assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), event);
        }
        keys.set_reading(false);
        dispatch(Action::Edit);
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn hidden_shell_choices_are_independent() {
        let tray = Tray::default();
        assert!(tray.show_icon());
        for visible in [false, true, false, true] {
            tray.options(false, false, visible);
            assert_eq!(tray.show_icon(), visible);
            tray.set(Status::Hidden);
            assert!(
                menu_actions(false, &tray)
                    .iter()
                    .any(|(a, _)| *a == Action::Home)
            );
        }
    }
    #[test]
    fn arrow_defaults_belong_to_readers_and_manual_alignment_only_to_waiting() {
        assert_eq!(Action::Next.default_key(), "Ctrl+Up");
        assert_eq!(Action::Previous.default_key(), "Ctrl+Down");
        for a in [Action::Previous, Action::Next] {
            assert!(!scoped_chord(
                a,
                a.default_key(),
                false,
                false,
                Status::Ready
            ));
            assert!(scoped_chord(
                a,
                a.default_key(),
                true,
                false,
                Status::Reading
            ));
            assert!(scoped_chord(a, a.default_key(), false, true, Status::Ready));
            assert!(!scoped_chord(
                a,
                a.default_key(),
                true,
                false,
                Status::Hidden
            ));
        }
        for a in [Action::Reattach, Action::Scene] {
            assert!(!scoped_chord(a, "Ctrl+Alt+R", true, false, Status::Reading));
            assert!(scoped_chord(a, "Ctrl+Alt+R", true, false, Status::Waiting));
        }
    }
    #[test]
    fn parses_configurable_keys() {
        assert_eq!(
            Action::KEYS
                .into_iter()
                .filter(|a| !a.default_key().is_empty())
                .collect::<Vec<_>>(),
            vec![
                Action::Select,
                Action::Previous,
                Action::Next,
                Action::Scene,
                Action::Direct,
                Action::Boss,
                Action::Home
            ]
        );
        for action in Action::KEYS {
            assert!(valid_key(action.default_key()));
        }
        assert_eq!(
            parse_key("Ctrl + Alt + ←"),
            Some((MOD_NOREPEAT | MOD_CONTROL | MOD_ALT, VK_LEFT as u32))
        );
        assert!(valid_key(""));
        assert!(valid_key("F11"));
        assert!(!valid_key("S"));
        assert!(!valid_key("Ctrl+Ctrl+H"));
        assert!(!valid_key("Ctrl+F30"));
        assert!(!valid_key("Ctrl+X, Ctrl+E"));
    }
}
