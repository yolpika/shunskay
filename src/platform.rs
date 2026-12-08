#[derive(Debug)]
pub(crate) enum VisibilityEvent {
    Show,
    Toggle,
    HotkeyUnavailable(String),
}

#[cfg(windows)]
mod windows {
    use super::VisibilityEvent;
    use std::{
        ffi::OsStr,
        io,
        os::windows::{ffi::OsStrExt, process::CommandExt},
        process::Command,
        ptr::{null, null_mut},
        sync::{
            atomic::{AtomicBool, AtomicIsize, Ordering},
            mpsc::{self, Receiver, Sender},
            Arc,
        },
        thread::{self, JoinHandle},
    };
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_FAILED, WAIT_OBJECT_0,
        },
        System::{
            Console::{
                GetConsoleWindow, SetConsoleCtrlHandler, CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT,
                CTRL_SHUTDOWN_EVENT,
            },
            Threading::{
                CreateEventW, CreateMutexW, ReleaseMutex, SetEvent, WaitForSingleObject,
                CREATE_NEW_CONSOLE,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{
                RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, VK_SPACE,
            },
            WindowsAndMessaging::{
                IsIconic, IsWindowVisible, MsgWaitForMultipleObjectsEx, PeekMessageW,
                SetForegroundWindow, ShowWindow, MSG, MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT,
                SW_HIDE, SW_RESTORE, WM_HOTKEY,
            },
        },
    };

    const MUTEX_NAME: &str = "Local\\Shunskay.Resident";
    const ACTIVATE_EVENT_NAME: &str = "Local\\Shunskay.Activate";
    const HOTKEY_ID: i32 = 1;
    const WAIT_INTERVAL_MS: u32 = 100;
    const CLOSE_CLEANUP_TIMEOUT_MS: u32 = 4_500;
    const INTERNAL_RESIDENT_ARGUMENT: &str = "--resident";

    static CLOSE_REQUESTED: AtomicBool = AtomicBool::new(false);
    static CLOSE_CLEANUP_EVENT: AtomicIsize = AtomicIsize::new(0);

    struct OwnedHandle(HANDLE);

    impl OwnedHandle {
        fn new(handle: HANDLE) -> io::Result<Self> {
            if handle.is_null() {
                Err(io::Error::last_os_error())
            } else {
                Ok(Self(handle))
            }
        }
    }

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    struct OwnedMutex {
        handle: OwnedHandle,
        owns_mutex: bool,
    }

    impl Drop for OwnedMutex {
        fn drop(&mut self) {
            if self.owns_mutex {
                unsafe {
                    ReleaseMutex(self.handle.0);
                }
            }
        }
    }

    fn wide_null(value: &str) -> Vec<u16> {
        OsStr::new(value).encode_wide().chain(Some(0)).collect()
    }

    fn create_activation_event() -> io::Result<OwnedHandle> {
        let name = wide_null(ACTIVATE_EVENT_NAME);
        let handle = unsafe { CreateEventW(null(), 0, 0, name.as_ptr()) };
        OwnedHandle::new(handle)
    }

    fn signal_activation_event(event: &OwnedHandle) -> io::Result<()> {
        if unsafe { SetEvent(event.0) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    fn create_mutex(initial_owner: bool) -> io::Result<(OwnedMutex, bool)> {
        let name = wide_null(MUTEX_NAME);
        let handle = unsafe { CreateMutexW(null(), i32::from(initial_owner), name.as_ptr()) };
        let handle = OwnedHandle::new(handle)?;
        let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        Ok((
            OwnedMutex {
                handle,
                owns_mutex: initial_owner && !already_exists,
            },
            already_exists,
        ))
    }

    pub(crate) fn launch_or_activate() -> io::Result<()> {
        let activation_event = create_activation_event()?;
        let (mutex, already_exists) = create_mutex(false)?;

        if already_exists {
            return signal_activation_event(&activation_event);
        }

        drop(mutex);
        let executable = std::env::current_exe()?;
        let mut command = Command::new(executable);
        command
            .arg(INTERNAL_RESIDENT_ARGUMENT)
            .creation_flags(CREATE_NEW_CONSOLE);
        command.spawn().map(|_| ())
    }

    unsafe extern "system" fn console_control_handler(control_type: u32) -> i32 {
        match control_type {
            CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT => {
                CLOSE_REQUESTED.store(true, Ordering::Release);
                let event = CLOSE_CLEANUP_EVENT.load(Ordering::Acquire);
                if event != 0 {
                    WaitForSingleObject(event as HANDLE, CLOSE_CLEANUP_TIMEOUT_MS);
                }
                1
            }
            _ => 0,
        }
    }

    pub(crate) struct ResidentSession {
        _mutex: OwnedMutex,
        _activation_event: OwnedHandle,
        close_cleanup_event: OwnedHandle,
        console_window: windows_sys::Win32::Foundation::HWND,
        events: Receiver<VisibilityEvent>,
        shutdown: Arc<AtomicBool>,
        listener: Option<JoinHandle<()>>,
        control_handler_registered: bool,
    }

    impl ResidentSession {
        pub(crate) fn start() -> io::Result<Option<Self>> {
            CLOSE_REQUESTED.store(false, Ordering::Release);
            let (mutex, already_exists) = create_mutex(true)?;
            let activation_event = create_activation_event()?;

            if already_exists {
                signal_activation_event(&activation_event)?;
                return Ok(None);
            }

            let console_window = unsafe { GetConsoleWindow() };
            if console_window.is_null() {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "the resident process has no console window",
                ));
            }

            let close_cleanup_event =
                OwnedHandle::new(unsafe { CreateEventW(null(), 1, 0, null()) })?;
            CLOSE_CLEANUP_EVENT.store(close_cleanup_event.0 as isize, Ordering::Release);
            let control_handler_registered =
                unsafe { SetConsoleCtrlHandler(Some(console_control_handler), 1) } != 0;
            if !control_handler_registered {
                CLOSE_CLEANUP_EVENT.store(0, Ordering::Release);
                return Err(io::Error::last_os_error());
            }

            let (sender, events) = mpsc::channel();
            let shutdown = Arc::new(AtomicBool::new(false));
            let listener = match start_visibility_listener(
                activation_event.0,
                sender,
                Arc::clone(&shutdown),
            ) {
                Ok(listener) => listener,
                Err(error) => {
                    unsafe {
                        SetConsoleCtrlHandler(Some(console_control_handler), 0);
                    }
                    CLOSE_CLEANUP_EVENT.store(0, Ordering::Release);
                    return Err(error);
                }
            };
            let session = Self {
                _mutex: mutex,
                _activation_event: activation_event,
                close_cleanup_event,
                console_window,
                events,
                shutdown,
                listener: Some(listener),
                control_handler_registered,
            };
            Ok(Some(session))
        }

        pub(crate) fn try_recv(&self) -> Option<VisibilityEvent> {
            self.events.try_recv().ok()
        }

        pub(crate) fn show(&self) {
            unsafe {
                ShowWindow(self.console_window, SW_RESTORE);
                SetForegroundWindow(self.console_window);
            }
        }

        pub(crate) fn hide(&self) {
            unsafe {
                ShowWindow(self.console_window, SW_HIDE);
            }
        }

        pub(crate) fn toggle(&self) -> bool {
            let visible = unsafe { IsWindowVisible(self.console_window) != 0 };
            let minimized = unsafe { IsIconic(self.console_window) != 0 };
            if visible && !minimized {
                self.hide();
                false
            } else {
                self.show();
                true
            }
        }

        pub(crate) fn close_requested(&self) -> bool {
            CLOSE_REQUESTED.load(Ordering::Acquire)
        }

        pub(crate) fn acknowledge_close(&self) -> io::Result<()> {
            if unsafe { SetEvent(self.close_cleanup_event.0) } == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        }
    }

    impl Drop for ResidentSession {
        fn drop(&mut self) {
            if self.close_requested() {
                let _ = self.acknowledge_close();
            }
            CLOSE_CLEANUP_EVENT.store(0, Ordering::Release);
            if self.control_handler_registered {
                unsafe {
                    SetConsoleCtrlHandler(Some(console_control_handler), 0);
                }
            }
            self.shutdown.store(true, Ordering::Release);
            if let Some(listener) = self.listener.take() {
                if listener.join().is_err() {
                    eprintln!("Warning: visibility listener thread panicked");
                }
            }
        }
    }

    fn start_visibility_listener(
        activation_event: HANDLE,
        sender: Sender<VisibilityEvent>,
        shutdown: Arc<AtomicBool>,
    ) -> io::Result<JoinHandle<()>> {
        let event_handle = activation_event as usize;
        thread::Builder::new()
            .name("shunskay-hotkey".to_string())
            .spawn(move || {
                let registered = unsafe {
                    RegisterHotKey(
                        null_mut(),
                        HOTKEY_ID,
                        MOD_CONTROL | MOD_ALT,
                        VK_SPACE as u32,
                    )
                } != 0;
                if !registered {
                    let error = io::Error::last_os_error();
                    let _ = sender.send(VisibilityEvent::HotkeyUnavailable(error.to_string()));
                }

                let event_handle = event_handle as HANDLE;
                while !shutdown.load(Ordering::Acquire) {
                    let result = unsafe {
                        MsgWaitForMultipleObjectsEx(
                            1,
                            &event_handle,
                            WAIT_INTERVAL_MS,
                            QS_ALLINPUT,
                            MWMO_INPUTAVAILABLE,
                        )
                    };

                    if result == WAIT_OBJECT_0 {
                        let _ = sender.send(VisibilityEvent::Show);
                    } else if result == WAIT_OBJECT_0 + 1 {
                        let mut message: MSG = unsafe { std::mem::zeroed() };
                        while unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) }
                            != 0
                        {
                            if message.message == WM_HOTKEY && message.wParam == HOTKEY_ID as usize
                            {
                                let _ = sender.send(VisibilityEvent::Toggle);
                            }
                        }
                    } else if result == WAIT_FAILED {
                        let error = io::Error::last_os_error();
                        let _ = sender.send(VisibilityEvent::HotkeyUnavailable(error.to_string()));
                        break;
                    }
                }

                if registered {
                    unsafe {
                        UnregisterHotKey(null_mut(), HOTKEY_ID);
                    }
                }
            })
    }

    pub(crate) use ResidentSession as Session;

    pub(crate) fn launch() -> io::Result<()> {
        launch_or_activate()
    }
}

#[cfg(windows)]
pub(crate) use windows::{launch, Session as ResidentSession};

#[cfg(not(windows))]
use std::io;

#[cfg(not(windows))]
pub(crate) struct ResidentSession;

#[cfg(not(windows))]
impl ResidentSession {
    pub(crate) fn start() -> io::Result<Option<Self>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "shunskay's resident console is only supported on Windows",
        ))
    }

    pub(crate) fn try_recv(&self) -> Option<VisibilityEvent> {
        None
    }

    pub(crate) fn show(&self) {}

    pub(crate) fn hide(&self) {}

    pub(crate) fn toggle(&self) -> bool {
        true
    }

    pub(crate) fn close_requested(&self) -> bool {
        false
    }

    pub(crate) fn acknowledge_close(&self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(not(windows))]
pub(crate) fn launch() -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "shunskay's resident console is only supported on Windows",
    ))
}
