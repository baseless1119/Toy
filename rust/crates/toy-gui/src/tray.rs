// 窗口隐藏后 egui 不再渲染，托盘只能用 Win32 直接显示/隐藏窗口，这是唯一需要 unsafe 的文件。
#![allow(unsafe_code)]

#[cfg(target_os = "windows")]
mod platform {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use eframe::egui::{self, ViewportCommand};
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    };
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindow, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible,
        SetForegroundWindow, ShowWindow, GW_OWNER, SW_HIDE, SW_RESTORE, SW_SHOW,
    };

    struct FindTarget {
        visible: HWND,
        any: HWND,
    }

    unsafe extern "system" fn find_proc(hwnd: HWND, param: LPARAM) -> BOOL {
        let target = unsafe { &mut *(param as *mut FindTarget) };
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, &raw mut pid);
        }
        if pid != std::process::id()
            || !unsafe { GetWindow(hwnd, GW_OWNER) }.is_null()
            || unsafe { GetWindowTextLengthW(hwnd) } <= 0
        {
            return 1;
        }
        if unsafe { IsWindowVisible(hwnd) } != 0 {
            target.visible = hwnd;
            return 0;
        }
        if target.any.is_null() {
            target.any = hwnd;
        }
        1
    }

    /// 找到本进程的主窗口（有标题、无 owner 的顶层窗口）。
    fn main_window() -> Option<HWND> {
        let mut target = FindTarget {
            visible: std::ptr::null_mut(),
            any: std::ptr::null_mut(),
        };
        unsafe {
            EnumWindows(Some(find_proc), &raw mut target as LPARAM);
        }
        let hwnd = if target.visible.is_null() {
            target.any
        } else {
            target.visible
        };
        if hwnd.is_null() {
            None
        } else {
            Some(hwnd)
        }
    }

    /// 直接用 Win32 显示主窗口。
    ///
    /// egui 的 `Visible` 指令要等下一帧才会生效，而隐藏后的窗口收不到 `WM_PAINT`，
    /// 渲染循环会完全停下，托盘里的“显示/退出”就永远没反应，这里绕过渲染直接操作窗口。
    pub fn show_main_window() {
        if let Some(hwnd) = main_window() {
            unsafe {
                ShowWindow(hwnd, SW_RESTORE);
                ShowWindow(hwnd, SW_SHOW);
                SetForegroundWindow(hwnd);
            }
        }
    }

    pub fn hide_main_window() {
        if let Some(hwnd) = main_window() {
            unsafe {
                ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    pub struct TrayState {
        _tray: TrayIcon,
        quit: Arc<AtomicBool>,
    }

    impl TrayState {
        /// 托盘事件在独立线程中轮询：窗口隐藏后 egui 不再刷新，
        /// 只剩这个线程还能响应托盘点击。
        pub fn new(ctx: &egui::Context) -> Option<Self> {
            let (rgba, width, height) = crate::icon::load_tray_rgba();
            let icon = Icon::from_rgba(rgba, width, height).ok()?;

            let menu = Menu::new();
            let show = MenuItem::new("显示 Toy", true, None);
            let hide = MenuItem::new("隐藏到托盘", true, None);
            let quit = MenuItem::new("退出", true, None);
            menu.append(&show).ok()?;
            menu.append(&hide).ok()?;
            menu.append(&quit).ok()?;

            let tray = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip("Toy")
                .with_icon(icon)
                .build()
                .ok()?;

            let show_id = show.id().clone();
            let hide_id = hide.id().clone();
            let quit_id = quit.id().clone();
            let quit_flag = Arc::new(AtomicBool::new(false));
            let thread_quit = quit_flag.clone();
            let thread_ctx = ctx.clone();
            std::thread::spawn(move || loop {
                let mut show = false;
                let mut hide = false;
                let mut quit = false;
                while let Ok(event) = TrayIconEvent::receiver().try_recv() {
                    match event {
                        TrayIconEvent::DoubleClick { .. }
                        | TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } => show = true,
                        _ => {}
                    }
                }
                while let Ok(event) = MenuEvent::receiver().try_recv() {
                    if event.id == show_id {
                        show = true;
                    } else if event.id == hide_id {
                        hide = true;
                    } else if event.id == quit_id {
                        quit = true;
                    }
                }
                if show {
                    show_main_window();
                    thread_ctx.send_viewport_cmd(ViewportCommand::Focus);
                    thread_ctx.request_repaint();
                }
                if hide {
                    hide_main_window();
                }
                if quit {
                    // 先把窗口恢复出来，egui 才会继续跑帧并处理后面的关闭请求。
                    show_main_window();
                    thread_quit.store(true, Ordering::Relaxed);
                    thread_ctx.send_viewport_cmd(ViewportCommand::Close);
                    thread_ctx.request_repaint();
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(120));
            });

            Some(Self {
                _tray: tray,
                quit: quit_flag,
            })
        }

        // Keep the same instance API as the non-Windows adapter.
        #[allow(clippy::unused_self)]
        pub fn poll(&mut self, _ctx: &egui::Context) {}

        pub fn take_quit(&mut self) -> bool {
            self.quit.swap(false, Ordering::Relaxed)
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod platform {
    pub struct TrayState;

    impl TrayState {
        pub fn new(_ctx: &eframe::egui::Context) -> Option<Self> {
            None
        }

        #[allow(clippy::unused_self)]
        pub fn poll(&mut self, _ctx: &eframe::egui::Context) {}

        #[allow(clippy::unused_self)]
        pub fn take_quit(&mut self) -> bool {
            false
        }
    }

    pub fn hide_main_window() {}
}

pub use platform::{hide_main_window, TrayState};
