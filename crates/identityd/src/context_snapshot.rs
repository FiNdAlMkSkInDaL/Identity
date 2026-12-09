/// Phase 2 — on-demand context snapshot.
///
/// Reads the current foreground window metadata (process name, title, focused-control text)
/// without queuing anything in the transit buffer. This is the zero-latency read path used
/// by the hotkey pipeline: press hotkey → read window → build context → write clipboard.
use std::fmt;

/// Metadata about the currently active foreground window.
#[derive(Debug, Clone, Default)]
pub struct ContextSnapshot {
    /// Short executable basename, e.g. `"chrome"`, `"code"`, `"gemini"`.
    pub process_name: String,
    /// Window title text.
    pub window_title: String,
    /// Text from the focused UI control, if any (UIA / MSAA / WM_GETTEXT chain).
    pub focused_text: Option<String>,
}

#[derive(Debug)]
pub enum SnapshotError {
    UnsupportedPlatform,
    /// No foreground window was visible (e.g., desktop has focus).
    NoForegroundWindow,
}

impl fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedPlatform => {
                write!(f, "active window snapshot is only supported on Windows")
            }
            Self::NoForegroundWindow => write!(f, "no foreground window is currently active"),
        }
    }
}

impl std::error::Error for SnapshotError {}

/// Capture the current foreground window without touching the transit buffer.
pub fn capture_context_snapshot() -> Result<ContextSnapshot, SnapshotError> {
    #[cfg(windows)]
    {
        return capture_context_snapshot_windows();
    }
    #[allow(unreachable_code)]
    Err(SnapshotError::UnsupportedPlatform)
}

#[cfg(windows)]
fn capture_context_snapshot_windows() -> Result<ContextSnapshot, SnapshotError> {
    use std::ffi::c_void;
    use std::path::Path;

    type Bool = i32;
    type Dword = u32;
    type Handle = *mut c_void;
    type Hwnd = *mut c_void;

    const PROCESS_QUERY_LIMITED_INFORMATION: Dword = 0x1000;
    const MAX_WINDOW_TEXT_CHARS: usize = 1024;
    const WINDOW_TEXT_TIMEOUT_MS: usize = 25;

    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> Hwnd;
        fn GetWindowThreadProcessId(hWnd: Hwnd, lpdwProcessId: *mut Dword) -> Dword;
        fn SendMessageTimeoutW(
            hWnd: Hwnd,
            Msg: u32,
            wParam: usize,
            lParam: isize,
            fuFlags: u32,
            uTimeout: u32,
            lpdwResult: *mut usize,
        ) -> isize;
    }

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
        return Err(SnapshotError::NoForegroundWindow);
    }

    // Read window title via WM_GETTEXT with timeout to avoid hangs.
    let title = {
        const WM_GETTEXT: u32 = 0x000D;
        let mut buf: Vec<u16> = vec![0u16; MAX_WINDOW_TEXT_CHARS + 1];
        let mut result: usize = 0;
        unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_GETTEXT,
                MAX_WINDOW_TEXT_CHARS,
                buf.as_mut_ptr() as isize,
                0x0002, // SMTO_ABORTIFHUNG
                WINDOW_TEXT_TIMEOUT_MS as u32,
                &mut result,
            );
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len]).trim().to_string()
    };

    if title.is_empty() {
        return Err(SnapshotError::NoForegroundWindow);
    }

    // Resolve process name from executable path.
    let mut process_id: Dword = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut process_id);
    }

    let process_name = if process_id != 0 {
        let proc = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
        if !proc.is_null() {
            let guard = ProcessHandle(proc);
            let mut buf: Vec<u16> = vec![0u16; 260];
            let mut size: Dword = buf.len() as Dword;
            let ok = unsafe { QueryFullProcessImageNameW(guard.0, 0, buf.as_mut_ptr(), &mut size) };
            if ok != 0 {
                let path = String::from_utf16_lossy(&buf[..size as usize]);
                Path::new(&path)
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default()
                    .to_string()
            } else {
                "unknown".to_string()
            }
        } else {
            "unknown".to_string()
        }
    } else {
        "unknown".to_string()
    };

    let focused_text = crate::activity::focused_control_text(hwnd, &title);

    Ok(ContextSnapshot {
        process_name,
        window_title: title,
        focused_text,
    })
}

#[cfg(test)]
mod tests {
    use super::{capture_context_snapshot, ContextSnapshot};

    #[test]
    fn snapshot_has_default_state() {
        let snap = ContextSnapshot::default();
        assert!(snap.process_name.is_empty());
        assert!(snap.window_title.is_empty());
        assert!(snap.focused_text.is_none());
    }

    #[test]
    fn capture_does_not_panic() {
        // We can't assert on content in a headless test environment,
        // but capture must not panic or unwind.
        let _ = capture_context_snapshot();
    }
}
