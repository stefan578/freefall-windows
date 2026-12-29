use std::sync::mpsc::{self, Receiver};

#[derive(Debug)]
pub enum Event {
    Show,
    Record,
    Stop,
    Settings,
    Quit,
    Error(String),
}

#[cfg(windows)]
pub struct DesktopIntegration {
    pub events: Receiver<Event>,
    window: std::sync::Arc<std::sync::atomic::AtomicIsize>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}
#[cfg(not(windows))]
pub struct DesktopIntegration {
    pub events: Receiver<Event>,
}

impl DesktopIntegration {
    #[cfg(test)]
    pub fn disconnected() -> Self {
        let (_, events) = mpsc::channel();
        Self {
            events,
            #[cfg(windows)]
            window: Default::default(),
            #[cfg(windows)]
            stop: Default::default(),
            #[cfg(windows)]
            worker: None,
        }
    }
    pub fn new() -> Self {
        let (tx, events) = mpsc::channel();
        #[cfg(windows)]
        {
            let window = std::sync::Arc::new(std::sync::atomic::AtomicIsize::new(0));
            let handle = window.clone();
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let stopped = stop.clone();
            let worker = std::thread::spawn(move || {
                if let Err(error) = native::run(tx.clone(), handle, stopped) {
                    let _ = tx.send(Event::Error(error));
                }
            });
            Self {
                events,
                window,
                stop,
                worker: Some(worker),
            }
        }
        #[cfg(not(windows))]
        {
            drop(tx);
            Self { events }
        }
    }
}

#[cfg(windows)]
impl Drop for DesktopIntegration {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
        self.stop.store(true, Ordering::Release);
        let window = self.window.load(Ordering::Acquire);
        if window != 0 {
            // SAFETY: the message is posted to the worker-owned window; no borrowed data crosses threads.
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(window as *mut _)),
                    WM_CLOSE,
                    Default::default(),
                    Default::default(),
                );
            }
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(windows)]
mod native {
    use super::Event;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicIsize, Ordering},
        mpsc::Sender,
    };
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_SPACE,
    };
    use windows::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
    };
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;

    const TRAY: u32 = WM_APP + 11;
    struct State {
        tx: Sender<Event>,
        icon: NOTIFYICONDATAW,
    }

    pub fn run(
        tx: Sender<Event>,
        window: Arc<AtomicIsize>,
        stop: Arc<AtomicBool>,
    ) -> Result<(), String> {
        // SAFETY: all HWND and menu resources are created and destroyed by this thread.
        unsafe {
            let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
            let class = w!("FreefallRustDesktopEvents");
            let wc = WNDCLASSW {
                hInstance: instance.into(),
                lpszClassName: class,
                lpfnWndProc: Some(procedure),
                ..Default::default()
            };
            if RegisterClassW(&wc) == 0 {
                return Err("cannot register the Freefall tray window".into());
            }
            let mut state = Box::new(State {
                tx,
                icon: NOTIFYICONDATAW::default(),
            });
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                w!("Freefall Rust controller"),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance.into()),
                Some((&mut *state as *mut State).cast()),
            )
            .map_err(|e| format!("tray window: {e}"))?;
            state.icon.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            state.icon.hWnd = hwnd;
            state.icon.uID = 1;
            state.icon.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
            state.icon.uCallbackMessage = TRAY;
            if let Ok(icon) = LoadIconW(None, IDI_APPLICATION) {
                state.icon.hIcon = icon;
            }
            let tooltip: Vec<u16> = "Freefall - native Rust"
                .encode_utf16()
                .chain(Some(0))
                .collect();
            state.icon.szTip[..tooltip.len()].copy_from_slice(&tooltip);
            if !Shell_NotifyIconW(NIM_ADD, &state.icon).as_bool() {
                let _ = state
                    .tx
                    .send(Event::Error("Windows could not add the tray icon".into()));
            }
            if RegisterHotKey(
                Some(hwnd),
                1,
                MOD_CONTROL | MOD_NOREPEAT,
                u32::from(VK_SPACE.0),
            )
            .is_err()
            {
                let _=state.tx.send(Event::Error("Ctrl+Space is already registered by another app. The Record button still works.".into()));
            }
            window.store(hwnd.0 as isize, Ordering::Release);
            if stop.load(Ordering::Acquire) {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            let mut message = MSG::default();
            loop {
                let result = GetMessageW(&mut message, None, 0, 0).0;
                if result <= 0 {
                    break;
                }
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            window.store(0, Ordering::Release);
            let _ = Shell_NotifyIconW(NIM_DELETE, &state.icon);
            let _ = UnregisterHotKey(Some(hwnd), 1);
            let _ = UnregisterClassW(class, Some(instance.into()));
            Ok(())
        }
    }

    unsafe extern "system" fn procedure(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: CREATESTRUCTW points to the stable boxed State until the owning message loop exits.
        unsafe {
            if message == WM_NCCREATE {
                let create = &*(lparam.0 as *const CREATESTRUCTW);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
            }
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
            if !ptr.is_null() {
                let state = &mut *ptr;
                match message {
                    WM_HOTKEY => {
                        let _ = state.tx.send(Event::Record);
                        return LRESULT(0);
                    }
                    TRAY => {
                        match lparam.0 as u32 {
                            WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                                let _ = state.tx.send(Event::Show);
                            }
                            WM_RBUTTONUP => menu(hwnd),
                            _ => {}
                        }
                        return LRESULT(0);
                    }
                    WM_COMMAND => {
                        let event = match wparam.0 & 0xffff {
                            1 => Some(Event::Show),
                            2 => Some(Event::Record),
                            3 => Some(Event::Stop),
                            4 => Some(Event::Settings),
                            5 => Some(Event::Quit),
                            _ => None,
                        };
                        if let Some(event) = event {
                            let _ = state.tx.send(event);
                        }
                        return LRESULT(0);
                    }
                    WM_CLOSE => {
                        let _ = DestroyWindow(hwnd);
                        return LRESULT(0);
                    }
                    WM_DESTROY => {
                        PostQuitMessage(0);
                        return LRESULT(0);
                    }
                    _ => {}
                }
            }
            DefWindowProcW(hwnd, message, wparam, lparam)
        }
    }

    unsafe fn menu(hwnd: HWND) {
        // SAFETY: the popup exists only during this call and is always destroyed afterwards.
        unsafe {
            if let Ok(menu) = CreatePopupMenu() {
                let _ = AppendMenuW(menu, MF_STRING, 1, w!("Open Freefall"));
                let _ = AppendMenuW(menu, MF_STRING, 2, w!("Record / finish voice (Ctrl+Space)"));
                let _ = AppendMenuW(menu, MF_STRING, 3, w!("Stop everything"));
                let _ = AppendMenuW(menu, MF_STRING, 4, w!("Settings"));
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
                let _ = AppendMenuW(menu, MF_STRING, 5, w!("Quit Freefall"));
                let mut cursor = POINT::default();
                if GetCursorPos(&mut cursor).is_ok() {
                    let _ = SetForegroundWindow(hwnd);
                    let _ =
                        TrackPopupMenu(menu, TPM_RIGHTBUTTON, cursor.x, cursor.y, None, hwnd, None);
                }
                let _ = DestroyMenu(menu);
            }
        }
    }
}
