use std::sync::Arc;

use crate::core::AppState;

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;
    use std::sync::Mutex;
    use std::thread::JoinHandle;

    use serde_json::json;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::Console::{GetConsoleProcessList, GetConsoleWindow};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO,
        NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        DispatchMessageW, GetCursorPos, GetMessageW, GetWindowLongPtrW, LoadIconW, LoadImageW,
        MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow,
        SetWindowLongPtrW, ShowWindow, TrackPopupMenu, TranslateMessage, GWLP_USERDATA,
        IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, MB_ICONERROR, MB_OK, MF_SEPARATOR,
        MF_STRING, MSG, SW_HIDE, SW_SHOWNORMAL, TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_CLOSE,
        WM_COMMAND, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WM_USER, WNDCLASSW,
    };

    use crate::serial::{start_simulator, stop_simulator};

    const WM_TRAY_ICON: u32 = WM_USER + 1;
    const CMD_OPEN_LAUNCHER: usize = 1000;
    const CMD_OPEN_UI: usize = 1001;
    const CMD_OPEN_SCOREBUG: usize = 1002;
    const CMD_OPEN_PROTOCOL: usize = 1003;
    const CMD_TOGGLE_BUG: usize = 1004;
    const CMD_TOGGLE_SIM: usize = 1005;
    const CMD_GOAL_DEMO: usize = 1006;
    const CMD_OPEN_REMOTE: usize = 1007;
    const CMD_REPORT_ISSUE: usize = 1008;
    const CMD_QUIT: usize = 1099;

    struct TrayContext {
        app: Arc<AppState>,
        port: u16,
    }

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn open_app_window(url: &str) {
        let mut candidates: Vec<std::path::PathBuf> = vec![
            std::path::PathBuf::from(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
            std::path::PathBuf::from(r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"),
            std::path::PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
        ];
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let b = std::path::PathBuf::from(local);
            candidates.push(b.join(r"Google\Chrome\Application\chrome.exe"));
            candidates.push(b.join(r"Microsoft\Edge\Application\msedge.exe"));
        }
        let app_arg = format!("--app={}", url);
        for bin in candidates {
            if bin.is_file() {
                if std::process::Command::new(&bin)
                    .args([app_arg.as_str(), "--window-size=1380,880"])
                    .spawn()
                    .is_ok()
                {
                    return;
                }
            }
        }
        open_url(url);
    }

    pub fn open_browser_url(url: &str) {
        open_app_window(url);
    }

    pub fn show_error_dialog(title: &str, message: &str) {
        let t_w = to_wide(title);
        let m_w = to_wide(message);
        unsafe {
            MessageBoxW(0, m_w.as_ptr(), t_w.as_ptr(), MB_OK | MB_ICONERROR);
        }
    }

    pub fn launched_by_double_click() -> bool {
        let mut pids = [0u32; 4];
        unsafe {
            let count = GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32);
            count <= 1
        }
    }

    fn open_url(url: &str) {
        let op = to_wide("open");
        let target = to_wide(url);
        unsafe {
            ShellExecuteW(
                0,
                op.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            );
        }
    }

    unsafe fn ctx_from_hwnd(hwnd: HWND) -> Option<&'static TrayContext> {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const TrayContext;
        if ptr.is_null() {
            None
        } else {
            Some(&*ptr)
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_TRAY_ICON => {
                let ev = (lparam & 0xffff) as u32;
                if ev == WM_LBUTTONUP || ev == WM_LBUTTONDBLCLK {
                    if let Some(ctx) = ctx_from_hwnd(hwnd) {
                        open_app_window(&format!("http://127.0.0.1:{}", ctx.port));
                    }
                } else if ev == WM_RBUTTONUP {
                    if let Some(ctx) = ctx_from_hwnd(hwnd) {
                        show_menu(hwnd, ctx);
                    }
                }
                0
            }
            WM_COMMAND => {
                let cmd = wparam & 0xffff;
                if let Some(ctx) = ctx_from_hwnd(hwnd) {
                    handle_command(hwnd, ctx, cmd);
                }
                0
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
                nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
                nid.hWnd = hwnd;
                nid.uID = 1;
                Shell_NotifyIconW(NIM_DELETE, &nid);
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe fn show_menu(hwnd: HWND, ctx: &TrayContext) {
        let hmenu = CreatePopupMenu();
        if hmenu == 0 {
            return;
        }
        let bug_on = ctx.app.system.read().unwrap().bug_visible;
        let sim_on = ctx.app.system.read().unwrap().simulator_running;

        let open_launcher = to_wide("Open SLAP Launcher / Updates");
        let open_ui = to_wide("Open Control Room");
        let open_remote = to_wide("Open Phone Remote");
        let open_bug = to_wide("Open Scorebug Overlay");
        let open_proto = to_wide("Open Protocol Lab");
        let tog_bug = to_wide(if bug_on { "Hide Scorebug" } else { "Show Scorebug" });
        let tog_sim = to_wide(if sim_on { "Stop Simulator" } else { "Start Simulator" });
        let goal_demo = to_wide("Trigger Test Goal Fanfare");
        let report_issue = to_wide("Report an Issue");
        let quit_lbl = to_wide("Quit SLAP");

        AppendMenuW(hmenu, MF_STRING, CMD_OPEN_LAUNCHER, open_launcher.as_ptr());
        AppendMenuW(hmenu, MF_SEPARATOR, 0, null_mut());
        AppendMenuW(hmenu, MF_STRING, CMD_OPEN_UI, open_ui.as_ptr());
        AppendMenuW(hmenu, MF_STRING, CMD_OPEN_REMOTE, open_remote.as_ptr());
        AppendMenuW(hmenu, MF_STRING, CMD_OPEN_SCOREBUG, open_bug.as_ptr());
        AppendMenuW(hmenu, MF_STRING, CMD_OPEN_PROTOCOL, open_proto.as_ptr());
        AppendMenuW(hmenu, MF_SEPARATOR, 0, null_mut());
        AppendMenuW(hmenu, MF_STRING, CMD_TOGGLE_BUG, tog_bug.as_ptr());
        AppendMenuW(hmenu, MF_STRING, CMD_TOGGLE_SIM, tog_sim.as_ptr());
        AppendMenuW(hmenu, MF_STRING, CMD_GOAL_DEMO, goal_demo.as_ptr());
        AppendMenuW(hmenu, MF_SEPARATOR, 0, null_mut());
        AppendMenuW(hmenu, MF_STRING, CMD_REPORT_ISSUE, report_issue.as_ptr());
        AppendMenuW(hmenu, MF_STRING, CMD_QUIT, quit_lbl.as_ptr());

        let mut pt: POINT = std::mem::zeroed();
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        TrackPopupMenu(hmenu, TPM_LEFTALIGN | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, null_mut());
        DestroyMenu(hmenu);
    }

    unsafe fn handle_command(hwnd: HWND, ctx: &TrayContext, cmd: usize) {
        match cmd {
            CMD_OPEN_LAUNCHER => {
                if let Ok(cur) = std::env::current_exe() {
                    if let Some(dir) = cur.parent() {
                        let launcher = dir.join("slap-launcher.exe");
                        if launcher.is_file() {
                            let _ = std::process::Command::new(&launcher).spawn();
                            return;
                        }
                    }
                }
                open_url("https://github.com/sworrl/SLAP/releases");
            }
            CMD_OPEN_UI => open_app_window(&format!("http://127.0.0.1:{}", ctx.port)),
            CMD_OPEN_REMOTE => open_app_window(&format!("http://127.0.0.1:{}/remote", ctx.port)),
            CMD_OPEN_SCOREBUG => open_url(&format!("http://127.0.0.1:{}/scorebug", ctx.port)),
            CMD_OPEN_PROTOCOL => open_app_window(&format!("http://127.0.0.1:{}/#protocol", ctx.port)),
            CMD_REPORT_ISSUE => open_app_window(&format!("http://127.0.0.1:{}/?desktop=1&report=1", ctx.port)),
            CMD_TOGGLE_BUG => {
                {
                    let mut sys = ctx.app.system.write().unwrap();
                    sys.bug_visible = !sys.bug_visible;
                }
                ctx.app.broadcast_state();
            }
            CMD_TOGGLE_SIM => {
                let running = ctx.app.system.read().unwrap().simulator_running;
                if running {
                    stop_simulator(&ctx.app);
                } else {
                    let speed = ctx.app.config.read().unwrap().simulator.speed_multiplier;
                    start_simulator(ctx.app.clone(), speed);
                }
            }
            CMD_GOAL_DEMO => {
                let (period, clock) = {
                    let sys = ctx.app.system.read().unwrap();
                    (sys.game.period.clone(), sys.game.clock.clone())
                };
                ctx.app.emit(
                    "goal",
                    json!({
                        "team": "home",
                        "number": "19",
                        "name": "HOME SCORER",
                        "assists": ["#24"],
                        "period": period,
                        "time": clock,
                        "duration": 5000
                    }),
                );
                ctx.app.emit("horn", json!({ "kind": "goal", "team": "home" }));
            }
            CMD_QUIT => {
                ctx.app.request_shutdown();
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
            _ => {}
        }
    }

    pub struct TrayHandle {
        hwnd: isize,
        join: Mutex<Option<JoinHandle<()>>>,
    }

    impl TrayHandle {
        pub fn close(&self) {
            if self.hwnd != 0 {
                unsafe {
                    PostMessageW(self.hwnd as HWND, WM_CLOSE, 0, 0);
                }
            }
            if let Some(j) = self.join.lock().unwrap().take() {
                let _ = j.join();
            }
        }
    }

    pub fn start_tray(
        app: Arc<AppState>,
        port: u16,
        hide_console: bool,
    ) -> Result<TrayHandle, String> {
        if hide_console {
            unsafe {
                let con = GetConsoleWindow();
                if con != 0 {
                    ShowWindow(con, SW_HIDE);
                }
            }
        }

        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<isize, String>>();

        let join = std::thread::Builder::new()
            .name("slap-tray".to_string())
            .spawn(move || unsafe {
                let hinst = GetModuleHandleW(std::ptr::null());
                let class_name = to_wide("SlapTrayWindowClass");
                let wc = WNDCLASSW {
                    style: 0,
                    lpfnWndProc: Some(wnd_proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinst,
                    hIcon: 0,
                    hCursor: 0,
                    hbrBackground: 0,
                    lpszMenuName: std::ptr::null(),
                    lpszClassName: class_name.as_ptr(),
                };
                RegisterClassW(&wc);

                let win_title = to_wide("SLAP Tray");
                let hwnd = CreateWindowExW(
                    0,
                    class_name.as_ptr(),
                    win_title.as_ptr(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    hinst,
                    null_mut(),
                );
                if hwnd == 0 {
                    let _ = ready_tx.send(Err("Failed to create tray message window".into()));
                    return;
                }

                let ctx = Box::new(TrayContext {
                    app,
                    port,
                });
                let ctx_ptr = Box::into_raw(ctx);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr as isize);

                // Prefer resource ID 2 (simplified tray icon), fallback to ID 1, then OS default
                let mut hicon = LoadImageW(hinst, 2usize as *const u16, IMAGE_ICON, 16, 16, LR_DEFAULTCOLOR);
                if hicon == 0 {
                    hicon = LoadImageW(hinst, 1usize as *const u16, IMAGE_ICON, 16, 16, LR_DEFAULTCOLOR);
                }
                if hicon == 0 {
                    hicon = LoadIconW(0, IDI_APPLICATION);
                }

                let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
                nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
                nid.hWnd = hwnd;
                nid.uID = 1;
                nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_INFO;
                nid.uCallbackMessage = WM_TRAY_ICON;
                nid.hIcon = hicon;
                nid.dwInfoFlags = NIIF_INFO;

                let tip = format!("SLAP v{} - Scoreboard Live Automation (:{})", env!("CARGO_PKG_VERSION"), port);
                let tip_w = to_wide(&tip);
                let copy_len = tip_w.len().min(nid.szTip.len());
                nid.szTip[..copy_len].copy_from_slice(&tip_w[..copy_len]);

                let info_title_s = format!("SLAP v{} Running", env!("CARGO_PKG_VERSION"));
                let info_title = to_wide(&info_title_s);
                let it_len = info_title.len().min(nid.szInfoTitle.len());
                nid.szInfoTitle[..it_len].copy_from_slice(&info_title[..it_len]);

                let info_body = format!(
                    "Control Room active on http://127.0.0.1:{}. Click this icon anytime to reopen.",
                    port
                );
                let ib_w = to_wide(&info_body);
                let ib_len = ib_w.len().min(nid.szInfo.len());
                nid.szInfo[..ib_len].copy_from_slice(&ib_w[..ib_len]);

                Shell_NotifyIconW(NIM_ADD, &nid);
                let _ = ready_tx.send(Ok(hwnd as isize));

                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, 0, 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                drop(Box::from_raw(ctx_ptr));
            })
            .map_err(|e| format!("Failed to spawn tray thread: {}", e))?;

        let hwnd = ready_rx
            .recv()
            .map_err(|e| format!("Tray init channel error: {}", e))??;

        Ok(TrayHandle {
            hwnd,
            join: Mutex::new(Some(join)),
        })
    }
}

#[cfg(not(windows))]
mod win {
    use super::*;
    use std::io::IsTerminal;
    use std::process::{Command, Stdio};

    pub struct TrayHandle;
    impl TrayHandle {
        pub fn close(&self) {}
    }

    pub fn open_app_window(url: &str) {
        for bin in ["chromium", "chromium-browser", "google-chrome", "microsoft-edge"] {
            if let Ok(status) = Command::new("sh")
                .args(["-c", &format!("command -v {} >/dev/null 2>&1", bin)])
                .status()
            {
                if status.success() {
                    if Command::new(bin)
                        .args([&format!("--app={}", url), "--window-size=1380,880"])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                        .is_ok()
                    {
                        return;
                    }
                }
            }
        }
        let _ = Command::new("xdg-open")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }

    pub fn open_browser_url(url: &str) {
        open_app_window(url);
    }

    pub fn show_error_dialog(title: &str, message: &str) {
        eprintln!("{}: {}", title, message);
    }

    pub fn launched_by_double_click() -> bool {
        let has_display =
            std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some();
        has_display && !std::io::stdin().is_terminal()
    }

    pub fn start_tray(
        _app: Arc<AppState>,
        _port: u16,
        _hide_console: bool,
    ) -> Result<TrayHandle, String> {
        Ok(TrayHandle)
    }
}

pub use win::{
    launched_by_double_click, open_app_window, open_browser_url, show_error_dialog, start_tray,
    TrayHandle,
};
