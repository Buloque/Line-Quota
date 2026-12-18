//! Enumeração de monitores e resolução da barra de tarefas alvo.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Mon {
    pub h: HMONITOR,
    pub rect: Rect,
    pub primary: bool,
}

pub(super) struct Target {
    pub bar: Rect,
    pub tray: Option<Rect>,
    pub dpi: u32,
    pub fallback_gap: i32,
}

unsafe extern "system" fn enum_cb(h: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
    // SAFETY: `monitors` passa o endereço de um Vec vivo durante EnumDisplayMonitors;
    // a API chama este callback sincronamente e lp não é retido após retornar.
    let v = &mut *(lp.0 as *mut Vec<Mon>);
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(h, &mut mi).as_bool() {
        let r = mi.rcMonitor;
        v.push(Mon {
            h,
            rect: Rect::new(r.left, r.top, r.right, r.bottom),
            primary: mi.dwFlags & MONITORINFOF_PRIMARY != 0,
        });
    }
    TRUE
}

/// Monitores ordenados da esquerda para a direita (numeração estável do menu).
pub(super) unsafe fn monitors() -> Vec<Mon> {
    let mut v: Vec<Mon> = Vec::new();
    // SAFETY: `v` stays exclusively borrowed until EnumDisplayMonitors returns; the callback
    // only receives its pointer synchronously and never stores it.
    let _ = EnumDisplayMonitors(None, None, Some(enum_cb), LPARAM(&mut v as *mut _ as isize));
    v.sort_by_key(|m| (m.rect.l, m.rect.t));
    v
}

pub(super) unsafe fn rect_of(h: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    GetWindowRect(h, &mut r).ok()?;
    Some(Rect::new(r.left, r.top, r.right, r.bottom))
}

/// Descobre a barra de tarefas (e a bandeja) do monitor escolhido.
pub(super) unsafe fn resolve_target(cfg: &Config, own: HWND) -> Target {
    let mons = monitors();
    let main = FindWindowW(w!("Shell_TrayWnd"), None).unwrap_or_default();
    let main_mon = MonitorFromWindow(
        if main.0.is_null() { own } else { main },
        MONITOR_DEFAULTTOPRIMARY,
    );
    let chosen = if cfg.ui.monitor == 0 {
        main_mon
    } else {
        mons.get(cfg.ui.monitor as usize - 1)
            .map_or(main_mon, |m| m.h)
    };
    let mon_rect = mons
        .iter()
        .find(|m| m.h == chosen)
        .map_or(Rect::new(0, 0, 1920, 1080), |m| m.rect);
    let (mut dx, mut dy) = (96u32, 96u32);
    let _ = GetDpiForMonitor(chosen, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
    let dpi = dx.max(96);

    let (bar, tray, fb) = if chosen == main_mon && !main.0.is_null() {
        let tray = FindWindowExW(main, None, w!("TrayNotifyWnd"), PCWSTR::null())
            .ok()
            .and_then(|h| rect_of(h));
        (rect_of(main), tray, 160)
    } else {
        let mut found = None;
        let mut prev = HWND::default();
        while let Ok(h) = FindWindowExW(None, prev, w!("Shell_SecondaryTrayWnd"), PCWSTR::null()) {
            if MonitorFromWindow(h, MONITOR_DEFAULTTOPRIMARY) == chosen {
                found = rect_of(h);
                break;
            }
            prev = h;
        }
        (found, None, 120)
    };
    let bar = bar.unwrap_or_else(|| {
        Rect::new(
            mon_rect.l,
            mon_rect.b - 40 * dpi as i32 / 96,
            mon_rect.r,
            mon_rect.b,
        )
    });
    Target {
        bar,
        tray,
        dpi,
        fallback_gap: fb * dpi as i32 / 96,
    }
}
