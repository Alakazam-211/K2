//! The system's Reduce transparency setting, for Glass's Frost fallback.
//!
//! WKWebView may not answer `prefers-reduced-transparency`, so the renderer
//! also asks here: `-[NSWorkspace accessibilityDisplayShouldReduceTransparency]`
//! on macOS. It reads at start and whenever the window gains focus, which is
//! when someone comes back from System Settings. Other platforms answer
//! `None` and the webview's media query decides (WebView2 supports it).

/// `Some(true)` when the system asks apps to draw less transparency,
/// `Some(false)` when it doesn't, `None` where there is no native reading.
#[tauri::command]
pub fn system_reduce_transparency() -> Option<bool> {
    #[cfg(target_os = "macos")]
    {
        mac::reduce_transparency()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::runtime::{AnyClass, AnyObject};

    pub fn reduce_transparency() -> Option<bool> {
        let workspace_class = AnyClass::get(c"NSWorkspace")?;
        // SAFETY: `sharedWorkspace` is a class method returning the shared
        // NSWorkspace (or nil); the property is a plain BOOL getter on
        // NSWorkspace since macOS 10.10, below this app's minimum.
        unsafe {
            let workspace: *mut AnyObject = objc2::msg_send![workspace_class, sharedWorkspace];
            if workspace.is_null() {
                return None;
            }
            let reduce: bool = objc2::msg_send![workspace, accessibilityDisplayShouldReduceTransparency];
            Some(reduce)
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn answers_on_macos_and_not_elsewhere() {
        let answer = super::system_reduce_transparency();
        if cfg!(target_os = "macos") {
            assert!(answer.is_some(), "NSWorkspace always answers on macOS");
        } else {
            assert_eq!(answer, None);
        }
    }
}
