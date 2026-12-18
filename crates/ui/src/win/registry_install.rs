//! Entradas por usuário do Windows Installer/Aplicativos instalados.
use super::*;
use windows::Win32::System::Registry::{
    RegDeleteKeyW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD,
};

const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\LineQuota";

pub(super) fn register(dir: &std::path::Path, exe: &std::path::Path, version: &str) {
    let exe_s = exe.to_string_lossy().to_string();
    unsafe {
        reg_sz(UNINSTALL_KEY, "DisplayName", "Line Quota");
        reg_sz(UNINSTALL_KEY, "DisplayVersion", version);
        reg_sz(UNINSTALL_KEY, "Publisher", "Line Quota");
        reg_sz(UNINSTALL_KEY, "DisplayIcon", &exe_s);
        reg_sz(UNINSTALL_KEY, "InstallLocation", &dir.to_string_lossy());
        reg_sz(
            UNINSTALL_KEY,
            "UninstallString",
            &format!("\"{exe_s}\" --uninstall"),
        );
        reg_sz(
            UNINSTALL_KEY,
            "QuietUninstallString",
            &format!("\"{exe_s}\" --uninstall --quiet"),
        );
        for n in ["NoModify", "NoRepair"] {
            let key = wide0(UNINSTALL_KEY);
            let name = wide0(n);
            let one = 1u32.to_le_bytes();
            // SAFETY: both UTF-16 buffers remain alive for the call; `one` is the 4-byte DWORD.
            let _ = RegSetKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                REG_DWORD.0,
                Some(one.as_ptr() as *const c_void),
                4,
            );
        }
    }
}

pub(super) fn unregister() {
    let key = wide0(UNINSTALL_KEY);
    // SAFETY: key is NUL-terminated and remains alive for the registry call.
    unsafe {
        let _ = RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()));
    }
}
