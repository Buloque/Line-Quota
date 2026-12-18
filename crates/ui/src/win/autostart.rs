//! Registro de inicialização automática do usuário.
use super::*;
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ,
};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

pub(super) fn enabled() -> bool {
    // SAFETY: the registry API writes no more than the provided 4 KiB UTF-16 buffer.
    let mut v: [u16; 2048] = [0; 2048];
    let mut size = (v.len() * 2) as u32;
    let value = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(wide0(RUN_KEY).as_ptr()),
            w!("LineQuota"),
            RRF_RT_REG_SZ,
            None,
            Some(v.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    };
    value.0 == 0 && v.iter().any(|&unit| unit != 0)
}

pub(super) fn set(on: bool) {
    let exe = on.then(|| std::env::current_exe().ok()).flatten();
    set_value(exe.as_deref(), on);
}

pub(super) fn set_for(exe: &std::path::Path, on: bool) {
    set_value(Some(exe), on);
}

fn set_value(exe: Option<&std::path::Path>, on: bool) {
    if on {
        if let Some(exe) = exe {
            let path = format!("\"{}\"", exe.to_string_lossy());
            unsafe { reg_sz(RUN_KEY, "LineQuota", &path) };
        }
    } else {
        // SAFETY: the key path is a static UTF-16 literal; the registry call does not retain it.
        unsafe {
            let _ = RegDeleteKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(wide0(RUN_KEY).as_ptr()),
                w!("LineQuota"),
            );
        }
    }
}
