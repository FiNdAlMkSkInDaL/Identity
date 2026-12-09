use crate::transit::{TransitBuffer, TransitError};
use crate::workspace::IdentityPaths;
use std::fmt;
use std::io::Write;
#[cfg(windows)]
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use tokio::time::{sleep, Duration};

pub const DEFAULT_ACTIVITY_POLL_MS: u64 = 1000;
#[cfg(windows)]
const MAX_VISIBLE_TEXT_ENTRIES: usize = 12;
#[cfg(windows)]
const MAX_VISIBLE_TEXT_CHARS: usize = 512;
#[cfg(windows)]
const MAX_WINDOW_TEXT_CHARS: usize = 1024;
#[cfg(windows)]
const WINDOW_TEXT_TIMEOUT_MS: usize = 25;
#[cfg(windows)]
const WINDOWS_DEEP_ACTIVE_TEXT_ENV: &str = "IDENTITYD_ENABLE_DEEP_ACTIVE_WINDOW_TEXT";

#[derive(Debug)]
pub enum ActivityError {
    EmptyCapture,
    Transit(TransitError),
    UnsupportedPlatform,
}

impl fmt::Display for ActivityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyCapture => write!(f, "active window did not expose captureable text"),
            Self::Transit(error) => write!(f, "{error}"),
            Self::UnsupportedPlatform => {
                write!(
                    f,
                    "active window capture is currently implemented only on Windows"
                )
            }
        }
    }
}

impl std::error::Error for ActivityError {}

impl From<TransitError> for ActivityError {
    fn from(value: TransitError) -> Self {
        Self::Transit(value)
    }
}

fn platform_source_label() -> &'static str {
    if cfg!(windows) {
        "windows-ui:foreground-window"
    } else if cfg!(target_os = "macos") {
        "macos-ui:foreground-window"
    } else if cfg!(target_os = "linux") {
        "linux-ui:foreground-window"
    } else {
        "generic-ui:foreground-window"
    }
}

pub fn capture_active_window_once(paths: &IdentityPaths) -> Result<i64, ActivityError> {
    let snapshot = capture_foreground_window_snapshot()?.ok_or(ActivityError::EmptyCapture)?;
    let content = format_capture_content(&snapshot);
    let buffer = TransitBuffer::open(paths)?;
    buffer
        .ingest_text(platform_source_label(), &content)
        .map_err(ActivityError::from)
}

pub async fn watch_active_window_until_shutdown(
    paths: IdentityPaths,
    poll_interval_ms: u64,
    shutdown: Arc<AtomicBool>,
) -> Result<(), ActivityError> {
    let buffer = TransitBuffer::open(&paths)?;
    let poll_interval = Duration::from_millis(poll_interval_ms.max(100));
    let mut last_snapshot = None;

    loop {
        if shutdown.load(Ordering::Relaxed) {
            return Ok(());
        }

        if let Some(snapshot) = capture_foreground_window_snapshot()? {
            if should_emit_snapshot(last_snapshot.as_ref(), &snapshot) {
                let id = buffer
                    .ingest_text(platform_source_label(), &format_capture_content(&snapshot))?;
                log_info(&format!(
                    "queued active window capture #{id} from {}",
                    snapshot.application
                ));
                last_snapshot = Some(snapshot);
            }
        }

        sleep(poll_interval).await;
    }
}

fn log_info(message: &str) {
    let _ = writeln!(std::io::stdout(), "{message}");
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WindowSnapshot {
    application: String,
    title: String,
    focused_text: Option<String>,
    visible_text: Vec<String>,
}

fn format_capture_content(snapshot: &WindowSnapshot) -> String {
    let mut content = format!(
        "Active application: {application}\nActive window title: {title}",
        application = snapshot.application,
        title = snapshot.title
    );

    if let Some(focused_text) = snapshot.focused_text.as_ref() {
        content.push_str("\nFocused control text: ");
        content.push_str(focused_text);
    }

    if !snapshot.visible_text.is_empty() {
        content.push_str("\nVisible window text:");
        for line in &snapshot.visible_text {
            content.push_str("\n- ");
            content.push_str(line);
        }
    }

    content
}

fn should_emit_snapshot(previous: Option<&WindowSnapshot>, current: &WindowSnapshot) -> bool {
    previous != Some(current)
}

#[cfg(windows)]
fn deep_active_window_text_enabled() -> bool {
    match std::env::var(WINDOWS_DEEP_ACTIVE_TEXT_ENV) {
        Ok(value) => matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Err(_) => false,
    }
}

#[cfg(windows)]
fn normalize_capture_text(input: &str) -> String {
    // Accessibility strings are length-prefixed, but Windows clipboard text ends at NUL.
    input
        .split(|ch: char| ch.is_whitespace() || ch == '\0')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(windows)]
fn prefer_text(primary: String, fallback: String) -> String {
    match (primary.is_empty(), fallback.is_empty()) {
        (true, false) => fallback,
        (false, true) => primary,
        (false, false) if fallback.len() > primary.len() => fallback,
        _ => primary,
    }
}

#[cfg(windows)]
fn capture_foreground_window_snapshot() -> Result<Option<WindowSnapshot>, ActivityError> {
    use std::ffi::c_void;

    type Bool = i32;
    type Dword = u32;
    type Handle = *mut c_void;
    type Hwnd = *mut c_void;
    const PROCESS_QUERY_LIMITED_INFORMATION: Dword = 0x1000;

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(dwDesiredAccess: Dword, bInheritHandle: Bool, dwProcessId: Dword) -> Handle;
        fn QueryFullProcessImageNameW(
            hProcess: Handle,
            dwFlags: Dword,
            lpExeName: *mut u16,
            lpdwSize: *mut Dword,
        ) -> Bool;
        fn CloseHandle(hObject: Handle) -> Bool;
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> Hwnd;
        fn GetWindowThreadProcessId(hWnd: Hwnd, lpdwProcessId: *mut Dword) -> Dword;
    }

    struct ProcessHandle(Handle);

    impl Drop for ProcessHandle {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return Ok(None);
    }

    let title = read_window_text(hwnd);

    if title.is_empty() {
        return Ok(None);
    }

    let (visible_text, focused_text) = if deep_active_window_text_enabled() {
        (
            collect_visible_window_text(hwnd, &title),
            focused_control_text(hwnd, title.as_str()),
        )
    } else {
        (Vec::new(), None)
    };

    let mut process_id = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut process_id);
    }

    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
    if process.is_null() {
        return Ok(Some(WindowSnapshot {
            application: "unknown".to_string(),
            title,
            focused_text,
            visible_text,
        }));
    }

    let _guard = ProcessHandle(process);
    let mut exe = vec![0_u16; 260];
    let mut len = exe.len() as Dword;
    let ok = unsafe { QueryFullProcessImageNameW(process, 0, exe.as_mut_ptr(), &mut len) };

    let application = if ok == 0 || len == 0 {
        "unknown".to_string()
    } else {
        let raw = String::from_utf16_lossy(&exe[..len as usize]);
        executable_name(&raw).unwrap_or_else(|| "unknown".to_string())
    };

    Ok(Some(WindowSnapshot {
        application,
        title,
        focused_text,
        visible_text,
    }))
}

#[cfg(target_os = "macos")]
fn capture_foreground_window_snapshot() -> Result<Option<WindowSnapshot>, ActivityError> {
    use std::process::Command;
    let app_output = Command::new("osascript")
        .args(&[
            "-e",
            "tell application \"System Events\" to name of first process whose frontmost is true",
        ])
        .output();
    let title_output = Command::new("osascript")
        .args(&["-e", "tell application \"System Events\" to tell (first process whose frontmost is true) to if (count of windows) > 0 then name of window 1 else \"\""])
        .output();

    let application = match app_output {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).trim().to_string(),
        _ => "unknown".to_string(),
    };
    let title = match title_output {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).trim().to_string(),
        _ => "".to_string(),
    };

    if application.is_empty() && title.is_empty() {
        return Ok(None);
    }

    Ok(Some(WindowSnapshot {
        application,
        title: if title.is_empty() {
            "Active Window".to_string()
        } else {
            title
        },
        focused_text: None,
        visible_text: Vec::new(),
    }))
}

#[cfg(target_os = "linux")]
fn capture_foreground_window_snapshot() -> Result<Option<WindowSnapshot>, ActivityError> {
    use std::process::Command;
    let active_win_output = Command::new("xprop")
        .args(&["-root", "_NET_ACTIVE_WINDOW"])
        .output();

    let window_id = match active_win_output {
        Ok(out) if out.status.success() => {
            let s = String::from_utf8_lossy(&out.stdout);
            s.split("window id #")
                .nth(1)
                .map(|id| id.trim().to_string())
        }
        _ => None,
    };

    let Some(win_id) = window_id else {
        return Ok(None);
    };

    let title_output = Command::new("xprop")
        .args(&["-id", &win_id, "_NET_WM_NAME"])
        .output();
    let title = match title_output {
        Ok(out) if out.status.success() => {
            let s = String::from_utf8_lossy(&out.stdout);
            s.split('=')
                .nth(1)
                .map(|v| v.replace('"', "").trim().to_string())
                .unwrap_or_default()
        }
        _ => "".to_string(),
    };

    let class_output = Command::new("xprop")
        .args(&["-id", &win_id, "WM_CLASS"])
        .output();
    let application = match class_output {
        Ok(out) if out.status.success() => {
            let s = String::from_utf8_lossy(&out.stdout);
            s.split('=')
                .nth(1)
                .map(|v| v.replace('"', "").replace(',', "").trim().to_string())
                .unwrap_or_default()
        }
        _ => "".to_string(),
    };

    if application.is_empty() && title.is_empty() {
        return Ok(None);
    }

    Ok(Some(WindowSnapshot {
        application: if application.is_empty() {
            "unknown".to_string()
        } else {
            application
        },
        title: if title.is_empty() {
            "Active Window".to_string()
        } else {
            title
        },
        focused_text: None,
        visible_text: Vec::new(),
    }))
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn capture_foreground_window_snapshot() -> Result<Option<WindowSnapshot>, ActivityError> {
    Ok(None)
}

#[cfg(windows)]
fn bounded_control_text(text: &[u16]) -> String {
    let mut end = text.len().min(MAX_WINDOW_TEXT_CHARS);
    if end < text.len() && (0xD800..=0xDBFF).contains(&text[end - 1]) {
        end -= 1;
    }
    normalize_capture_text(&String::from_utf16_lossy(&text[..end]))
}

#[cfg(windows)]
pub(crate) fn focused_control_text(root: *mut std::ffi::c_void, title: &str) -> Option<String> {
    use windows::Win32::{
        Foundation::{HWND, RPC_E_CHANGED_MODE},
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED,
        },
        UI::{
            Accessibility::{
                CUIAutomation, IUIAutomation, IUIAutomationLegacyIAccessiblePattern,
                IUIAutomationValuePattern, UIA_LegacyIAccessiblePatternId, UIA_ValuePatternId,
            },
            WindowsAndMessaging::{
                GetForegroundWindow, GetGUIThreadInfo, IsChild, GUITHREADINFO,
                STATE_SYSTEM_PROTECTED,
            },
        },
    };

    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    let root = HWND(root);
    unsafe {
        let mut gui = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        GetGUIThreadInfo(0, &mut gui).ok()?;
        if GetForegroundWindow() != root
            || gui.hwndFocus.is_invalid()
            || (gui.hwndFocus != root && !IsChild(root, gui.hwndFocus).as_bool())
        {
            return None;
        }

        let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if initialized.is_err() && initialized != RPC_E_CHANGED_MODE {
            return None;
        }
        let _apartment = initialized.is_ok().then(|| Apartment);
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let element = automation.GetFocusedElement().ok()?;

        // Virtual controls (such as HTML inputs) may have no HWND. Check their
        // nearest native ancestor before asking the provider for any text.
        let native = element.CurrentNativeWindowHandle().ok()?;
        let mut owner = native;
        if owner.is_invalid() {
            let walker = automation.RawViewWalker().ok()?;
            let mut ancestor = element.clone();
            for _ in 0..64 {
                ancestor = walker.GetParentElement(&ancestor).ok()?;
                owner = ancestor.CurrentNativeWindowHandle().ok()?;
                if !owner.is_invalid() {
                    break;
                }
            }
        }
        if owner.is_invalid()
            || (owner != root && !IsChild(root, owner).as_bool())
            || !element.CurrentHasKeyboardFocus().ok()?.as_bool()
            || element.CurrentIsPassword().ok()?.as_bool()
        {
            return None;
        }
        let legacy: Option<IUIAutomationLegacyIAccessiblePattern> = element
            .GetCurrentPatternAs(UIA_LegacyIAccessiblePatternId)
            .ok();
        if let Some(pattern) = &legacy {
            if pattern.CurrentState().ok()? & STATE_SYSTEM_PROTECTED != 0 {
                return None;
            }
        }

        let value: Option<IUIAutomationValuePattern> =
            element.GetCurrentPatternAs(UIA_ValuePatternId).ok();
        let mut text = value
            .and_then(|pattern| pattern.CurrentValue().ok())
            .map(|value| bounded_control_text(&value))
            .unwrap_or_default();
        if text.is_empty() {
            if let Some(value) = legacy.and_then(|pattern| pattern.CurrentValue().ok()) {
                text = bounded_control_text(&value);
            }
        }
        if text.is_empty() && native == gui.hwndFocus && native != root {
            text = read_window_text_via_message(native.0);
        }
        if text.is_empty() {
            text = bounded_control_text(&element.CurrentName().ok()?);
        }
        (GetForegroundWindow() == root && !text.is_empty() && text != title).then_some(text)
    }
}

#[cfg(windows)]
fn read_window_text(hwnd: *mut std::ffi::c_void) -> String {
    let primary = read_window_text_via_caption(hwnd);
    let fallback = read_window_text_via_message(hwnd);

    prefer_text(primary, fallback)
}

#[cfg(windows)]
fn read_window_text_via_caption(hwnd: *mut std::ffi::c_void) -> String {
    #[link(name = "user32")]
    extern "system" {
        fn GetWindowTextLengthW(hWnd: *mut std::ffi::c_void) -> i32;
        fn GetWindowTextW(hWnd: *mut std::ffi::c_void, lpString: *mut u16, nMaxCount: i32) -> i32;
    }

    let title_len = unsafe { GetWindowTextLengthW(hwnd) };
    if title_len <= 0 {
        return String::new();
    }

    let mut title_buffer = vec![0_u16; title_len as usize + 1];
    let title_written =
        unsafe { GetWindowTextW(hwnd, title_buffer.as_mut_ptr(), title_buffer.len() as i32) };

    normalize_capture_text(&String::from_utf16_lossy(
        &title_buffer[..title_written.max(0) as usize],
    ))
}

#[cfg(windows)]
fn read_window_text_via_message(hwnd: *mut std::ffi::c_void) -> String {
    use std::ffi::c_void;

    type Lresult = isize;
    type Uint = u32;
    type Wparam = usize;
    type Lparam = isize;
    type UlongPtr = usize;
    type Hwnd = *mut c_void;

    const WM_GETTEXT: Uint = 0x000D;
    const WM_GETTEXTLENGTH: Uint = 0x000E;
    const SMTO_ABORTIFHUNG: Uint = 0x0002;
    const SMTO_BLOCK: Uint = 0x0001;

    #[link(name = "user32")]
    extern "system" {
        fn SendMessageTimeoutW(
            hWnd: Hwnd,
            msg: Uint,
            w_param: Wparam,
            l_param: Lparam,
            fu_flags: Uint,
            u_timeout: Uint,
            lpdw_result: *mut UlongPtr,
        ) -> Lresult;
    }

    let mut length_result = 0usize;
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_GETTEXTLENGTH,
            0,
            0,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            WINDOW_TEXT_TIMEOUT_MS as u32,
            &mut length_result,
        )
    };

    if sent == 0 || length_result == 0 {
        return String::new();
    }

    // One extra code unit lets the shared bound recognize a pair across the cutoff.
    let text_len = length_result.min(MAX_WINDOW_TEXT_CHARS + 1);
    let mut buffer = vec![0u16; text_len + 1];
    let mut copied = 0usize;
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_GETTEXT,
            buffer.len(),
            buffer.as_mut_ptr() as isize,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            WINDOW_TEXT_TIMEOUT_MS as u32,
            &mut copied,
        )
    };

    if sent == 0 {
        return String::new();
    }

    let end = buffer
        .iter()
        .position(|value| *value == 0)
        .unwrap_or(buffer.len());
    bounded_control_text(&buffer[..end])
}

#[cfg(windows)]
fn collect_visible_window_text(hwnd: *mut std::ffi::c_void, title: &str) -> Vec<String> {
    use std::ffi::c_void;

    type Bool = i32;
    type Hwnd = *mut c_void;
    type Lparam = isize;

    struct ChildTextCollector {
        skip: String,
        entries: Vec<String>,
        total_chars: usize,
    }

    #[link(name = "user32")]
    extern "system" {
        fn EnumChildWindows(
            hWndParent: Hwnd,
            lpEnumFunc: extern "system" fn(Hwnd, Lparam) -> Bool,
            lParam: Lparam,
        ) -> Bool;
        fn IsWindowVisible(hWnd: Hwnd) -> Bool;
    }

    extern "system" fn collect_child_text(hwnd: Hwnd, lparam: Lparam) -> Bool {
        let collector = unsafe { &mut *(lparam as *mut ChildTextCollector) };

        #[link(name = "user32")]
        extern "system" {
            fn IsWindowVisible(hWnd: Hwnd) -> Bool;
        }

        if unsafe { IsWindowVisible(hwnd) } == 0 {
            return 1;
        }

        let text = read_window_text(hwnd);
        if text.is_empty()
            || text == collector.skip
            || collector.entries.iter().any(|entry| entry == &text)
        {
            return 1;
        }

        if collector.entries.len() >= MAX_VISIBLE_TEXT_ENTRIES
            || collector.total_chars + text.len() > MAX_VISIBLE_TEXT_CHARS
        {
            return 0;
        }

        collector.total_chars += text.len();
        collector.entries.push(text);
        1
    }

    let mut collector = ChildTextCollector {
        skip: title.to_string(),
        entries: Vec::new(),
        total_chars: 0,
    };

    if unsafe { IsWindowVisible(hwnd) } != 0 {
        let root_text = read_window_text(hwnd);
        if !root_text.is_empty() && root_text != collector.skip {
            collector.total_chars += root_text.len().min(MAX_VISIBLE_TEXT_CHARS);
            collector.entries.push(root_text);
        }
    }

    unsafe {
        EnumChildWindows(
            hwnd,
            collect_child_text,
            (&mut collector as *mut ChildTextCollector) as Lparam,
        );
    }

    collector.entries
}

#[cfg(windows)]
fn executable_name(path: &str) -> Option<String> {
    let file_name = Path::new(path).file_name()?.to_str()?.trim();
    if file_name.is_empty() {
        None
    } else {
        Some(file_name.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::{format_capture_content, should_emit_snapshot, WindowSnapshot};

    #[cfg(windows)]
    use super::{executable_name, prefer_text};

    #[test]
    fn formats_window_capture_as_plain_local_context() {
        let content = format_capture_content(&WindowSnapshot {
            application: "Code.exe".to_string(),
            title: "Identity - README.md".to_string(),
            focused_text: Some("Search files".to_string()),
            visible_text: vec!["Identity local-first notes".to_string()],
        });

        assert!(content.contains("Active application: Code.exe"));
        assert!(content.contains("Active window title: Identity - README.md"));
        assert!(content.contains("Focused control text: Search files"));
        assert!(content.contains("Visible window text:"));
        assert!(content.contains("Identity local-first notes"));
    }

    #[test]
    fn emits_only_meaningful_foreground_changes() {
        let first = WindowSnapshot {
            application: "Code.exe".to_string(),
            title: "Identity - README.md".to_string(),
            focused_text: Some("README.md".to_string()),
            visible_text: vec!["Identity".to_string()],
        };
        let second = WindowSnapshot {
            application: "Code.exe".to_string(),
            title: "Identity - README.md".to_string(),
            focused_text: Some("README.md".to_string()),
            visible_text: vec!["Identity".to_string()],
        };
        let third = WindowSnapshot {
            application: "Code.exe".to_string(),
            title: "Identity - Cargo.toml".to_string(),
            focused_text: Some("Cargo.toml".to_string()),
            visible_text: vec!["Cargo.toml".to_string()],
        };

        assert!(should_emit_snapshot(None, &first));
        assert!(!should_emit_snapshot(Some(&first), &second));
        assert!(should_emit_snapshot(Some(&first), &third));
    }

    #[cfg(windows)]
    #[test]
    fn prefers_richer_fallback_text_when_available() {
        assert_eq!(
            prefer_text("Save".to_string(), "Save draft to workspace".to_string()),
            "Save draft to workspace"
        );
        assert_eq!(prefer_text("Open".to_string(), String::new()), "Open");
    }

    #[cfg(windows)]
    #[test]
    fn bounds_focused_text_without_splitting_surrogate_pairs() {
        let prefix = "x".repeat(super::MAX_WINDOW_TEXT_CHARS - 1);
        let value: Vec<_> = format!("{prefix}🌳tail").encode_utf16().collect();
        assert_eq!(super::bounded_control_text(&value), prefix);
    }

    #[cfg(windows)]
    #[test]
    fn focused_text_keeps_content_after_embedded_clipboard_terminators() {
        let value: Vec<_> = "  draft\0\0\t続き  ".encode_utf16().collect();
        assert_eq!(super::bounded_control_text(&value), "draft 続き");
    }

    #[cfg(windows)]
    #[test]
    fn extracts_executable_basename_from_windows_path() {
        assert_eq!(
            executable_name(r"C:\Program Files\Microsoft VS Code\Code.exe"),
            Some("Code.exe".to_string())
        );
    }
}
