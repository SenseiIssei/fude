//! Links and files opened outside of fude.

pub(super) const REPO_URL: &str = "https://github.com/SenseiIssei/fude";
pub(super) const ISSUES_URL: &str = "https://github.com/SenseiIssei/fude/issues";
pub(super) const PAYPAL_URL: &str = "https://paypal.me/DevMercySF";
pub(super) const KOFI_URL: &str = "https://ko-fi.com/senseiissei";

/// Opens a link in the default browser. The shell call can take a moment, so it runs on a
/// short-lived thread and never stalls a frame.
pub(super) fn open_url(url: &'static str) {
    shell_open(url.to_string());
}

/// Opens a link or a file with the program Windows has for it.
pub(crate) fn shell_open(url: String) {
    #[cfg(windows)]
    std::thread::spawn(move || {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (verb, target) = (wide("open"), wide(&url));
        unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), target.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
    });
    #[cfg(not(windows))]
    let _ = url;
}
