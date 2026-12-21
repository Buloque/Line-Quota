//! Janela do instalador (controles nativos do Windows, no tema claro ou escuro do sistema).
use super::{plan, Page, Plan, VERSION};
use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, SetWindowTheme, ICC_PROGRESS_CLASS, INITCOMMONCONTROLSEX,
};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;

/// O `line-quota.exe` do app, embutido na compilação (vazio = instalador gerado sem o pacote).
const PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.bin"));

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\LineQuota";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

const ID_INSTALL: usize = 1;
const ID_CANCEL: usize = 2;
const ID_UNINSTALL: usize = 3;
const ID_AUTOSTART: usize = 10;
const ID_LAUNCH: usize = 11;
const ID_PURGE: usize = 12;
const ID_FOLDER: usize = 13;
const ID_BROWSE: usize = 14;
const ID_FOLDER_LABEL: usize = 15;
const ID_HINT: usize = 16;
const ID_SUBTITLE: usize = 17;
const ID_PROGRESS: usize = 20;
const ID_STATUS: usize = 21;
const ID_NOTE: usize = 22;
const WM_STEP: u32 = WM_APP + 1; // wParam = % ; lParam = 0 em andamento, 1 = ok, 2 = erro
const PBM_SETPOS: u32 = 0x0402;
const PBM_SETRANGE32: u32 = 0x0406;
const PBM_SETBARCOLOR: u32 = 0x0409;
const PBM_SETBKCOLOR: u32 = 0x2001;
const SS_EDITCONTROL: u32 = 0x2000; // quebra também palavras longas (caminhos)
const BS_AUTOCHECKBOX: u32 = 3;
const BS_DEFPUSHBUTTON: u32 = 1;
const WS_TABSTOP_: u32 = 0x10000;

static MAIN: AtomicIsize = AtomicIsize::new(0);
static FONT: AtomicIsize = AtomicIsize::new(0);
static FONT_BIG: AtomicIsize = AtomicIsize::new(0);
static FONT_TITLE: AtomicIsize = AtomicIsize::new(0);
static BG_BRUSH: AtomicIsize = AtomicIsize::new(0);
static CARD_BRUSH: AtomicIsize = AtomicIsize::new(0);
static EDIT_BRUSH: AtomicIsize = AtomicIsize::new(0);
static DARK: AtomicBool = AtomicBool::new(false);
static PAGE: std::sync::Mutex<Page> = std::sync::Mutex::new(Page::Options);
/// O trabalho em andamento (ou concluído) é a remoção, não a instalação.
static REMOVING: AtomicBool = AtomicBool::new(false);
static SUCCEEDED: AtomicBool = AtomicBool::new(false);
static LAUNCH: AtomicBool = AtomicBool::new(false);
static MESSAGE: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

// Medidas em unidades de 96 dpi (x, y, largura, altura).
const WINDOW: (i32, i32) = (520, 384);
const CARD: (i32, i32, i32, i32) = (20, 88, 480, 228);
const PRIMARY: (i32, i32, i32, i32) = (268, 332, 116, 32);
const CANCEL: (i32, i32, i32, i32) = (392, 332, 108, 32);
const FOLDER_BOX: (i32, i32, i32, i32) = (36, 160, 352, 30);

struct Palette {
    bg: COLORREF,
    card: COLORREF,
    border: COLORREF,
    edit: COLORREF,
    edit_border: COLORREF,
    text: COLORREF,
    hint: COLORREF,
    accent: COLORREF,
}

fn palette() -> Palette {
    if DARK.load(Ordering::Relaxed) {
        Palette {
            bg: COLORREF(0x0020_2020),
            card: COLORREF(0x002B_2B2B),
            border: COLORREF(0x003A_3A3A),
            edit: COLORREF(0x0038_3838),
            edit_border: COLORREF(0x0060_6060),
            text: COLORREF(0x00F0_F0F0),
            hint: COLORREF(0x00A8_A8A8),
            accent: COLORREF(0x0070_CC5C), // verde do ícone (BGR)
        }
    } else {
        Palette {
            bg: COLORREF(0x00F3_F3F3),
            card: COLORREF(0x00FD_FDFD),
            border: COLORREF(0x00E0_E0E0),
            edit: COLORREF(0x00FF_FFFF),
            edit_border: COLORREF(0x00B0_B0B0),
            text: COLORREF(0x0010_1010),
            hint: COLORREF(0x0060_6060),
            accent: COLORREF(0x0050_A83C),
        }
    }
}

fn wide0(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn scale(v: i32) -> i32 {
    v * unsafe { GetDpiForSystem() } as i32 / 96
}

/// true se os apps do Windows usam o tema escuro.
fn apps_dark() -> bool {
    let mut v: u32 = 1;
    let mut size = 4u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    r.0 == 0 && v == 0
}

unsafe extern "system" fn theme_child(h: HWND, lp: LPARAM) -> BOOL {
    if GetDlgCtrlID(h) as usize == ID_PROGRESS {
        // O tema escuro não desenha bem a barra; sem tema, ela usa as nossas cores.
        let _ = SetWindowTheme(h, w!(""), w!(""));
        let colors = palette();
        SendMessageW(
            h,
            PBM_SETBARCOLOR,
            WPARAM(0),
            LPARAM(colors.accent.0 as isize),
        );
        SendMessageW(
            h,
            PBM_SETBKCOLOR,
            WPARAM(0),
            LPARAM(colors.border.0 as isize),
        );
        return TRUE;
    }
    let dark = lp.0 != 0;
    let _ = SetWindowTheme(
        h,
        if dark {
            w!("DarkMode_Explorer")
        } else {
            w!("Explorer")
        },
        PCWSTR::null(),
    );
    TRUE
}

/// Barra de título e controles no tema do Windows (claro/escuro).
unsafe fn apply_theme(h: HWND) {
    let dark = DARK.load(Ordering::Relaxed);
    let flag = BOOL::from(dark);
    let _ = DwmSetWindowAttribute(
        h,
        DWMWINDOWATTRIBUTE(20),
        &flag as *const BOOL as *const c_void,
        4,
    );
    let _ = EnumChildWindows(h, Some(theme_child), LPARAM(dark as isize));
}

static INSTALL_DIR: std::sync::OnceLock<std::sync::Mutex<PathBuf>> = std::sync::OnceLock::new();

fn install_dir() -> PathBuf {
    INSTALL_DIR
        .get_or_init(|| {
            let local = std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_default();
            std::sync::Mutex::new(local.join("Programs").join("LineQuota"))
        })
        .lock()
        .unwrap()
        .clone()
}

fn valid_install_dir(path: &std::path::Path) -> bool {
    path.is_absolute()
        && path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("LineQuota"))
}

fn reg_string(subkey: &str, name: &str) -> Option<String> {
    let mut buf = [0u16; 260];
    let mut size = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(wide0(subkey).as_ptr()),
            PCWSTR(wide0(name).as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    };
    if r.0 != 0 {
        return None;
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]))
}

/// Versão instalada (só vale se o programa ainda estiver na pasta).
fn installed_version() -> Option<String> {
    let v = reg_string(UNINSTALL_KEY, "DisplayVersion")?;
    install_dir().join("line-quota.exe").is_file().then_some(v)
}

unsafe fn mk(
    parent: HWND,
    class: PCWSTR,
    text: &str,
    style: u32,
    r: (i32, i32, i32, i32),
    id: usize,
    font: &AtomicIsize,
) -> HWND {
    let hinst = GetModuleHandleW(None).unwrap_or_default();
    let h = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class,
        PCWSTR(wide0(text).as_ptr()),
        WINDOW_STYLE(style) | WS_CHILD | WS_VISIBLE,
        scale(r.0),
        scale(r.1),
        scale(r.2),
        scale(r.3),
        parent,
        HMENU(id as *mut c_void),
        hinst,
        None,
    )
    .unwrap_or_default();
    let f = font.load(Ordering::Relaxed);
    if f != 0 {
        SendMessageW(h, WM_SETFONT, WPARAM(f as usize), LPARAM(1));
    }
    h
}

unsafe fn font(px: i32, weight: i32) -> isize {
    CreateFontW(
        -scale(px),
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_DEFAULT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32,
        CLEARTYPE_QUALITY.0 as u32,
        0,
        w!("Segoe UI"),
    )
    .0 as isize
}

fn get_text(h: HWND, id: usize) -> Option<String> {
    unsafe {
        let control = GetDlgItem(h, id as i32).ok()?;
        let len = GetWindowTextLengthW(control);
        if len <= 0 {
            return None;
        }
        let mut text = vec![0u16; len as usize + 1];
        let count = GetWindowTextW(control, &mut text);
        (count > 0).then(|| String::from_utf16_lossy(&text[..count as usize]))
    }
}

fn choose_install_folder() {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::SHGetPathFromIDListW;
    use windows::Win32::UI::Shell::{
        SHBrowseForFolderW, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW,
    };
    unsafe {
        let title =
            wide0("Escolha a pasta-pai; o Line Quota será instalado em uma subpasta LineQuota.");
        let info = BROWSEINFOW {
            hwndOwner: HWND(MAIN.load(Ordering::Relaxed) as *mut c_void),
            lpszTitle: PCWSTR(title.as_ptr()),
            ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
            ..Default::default()
        };
        let pidl = SHBrowseForFolderW(&info);
        if pidl.is_null() {
            return;
        }
        let mut path = [0u16; 260];
        let selected = SHGetPathFromIDListW(pidl, &mut path).as_bool();
        CoTaskMemFree(Some(pidl.cast()));
        if selected {
            let parent = PathBuf::from(String::from_utf16_lossy(
                &path[..path.iter().position(|c| *c == 0).unwrap_or(path.len())],
            ));
            let target = parent.join("LineQuota");
            if valid_install_dir(&target) {
                set_text(
                    HWND(MAIN.load(Ordering::Relaxed) as *mut c_void),
                    ID_FOLDER,
                    &target.to_string_lossy(),
                );
            }
        }
    }
}

fn set_text(h: HWND, id: usize, text: &str) {
    unsafe {
        if let Ok(c) = GetDlgItem(h, id as i32) {
            let _ = SetWindowTextW(c, PCWSTR(wide0(text).as_ptr()));
        }
    }
}

fn checked(h: HWND, id: usize) -> bool {
    unsafe {
        GetDlgItem(h, id as i32)
            .is_ok_and(|c| SendMessageW(c, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 == 1)
    }
}

fn show(h: HWND, id: usize, on: bool) {
    unsafe {
        if let Ok(c) = GetDlgItem(h, id as i32) {
            let _ = ShowWindow(c, if on { SW_SHOW } else { SW_HIDE });
        }
    }
}

fn enable(h: HWND, id: usize, on: bool) {
    unsafe {
        if let Ok(c) = GetDlgItem(h, id as i32) {
            let _ = EnableWindow(c, on);
        }
    }
}

/// (título da página inicial, título das opções, botão)
fn headline(p: &Plan) -> (String, String, &'static str) {
    match p {
        Plan::Fresh => (
            String::new(),
            format!("Instalar a versão {VERSION}"),
            "Instalar",
        ),
        Plan::Update { from } => (
            format!("A versão {from} está instalada"),
            format!("Atualizar da versão {from} para {VERSION}"),
            "Atualizar",
        ),
        Plan::Reinstall => (
            format!("A versão {VERSION} já está instalada"),
            format!("Reinstalar a versão {VERSION}"),
            "Reinstalar",
        ),
        Plan::Downgrade { from } => (
            format!("Há uma versão mais nova instalada ({from})"),
            format!("Voltar da versão {from} para {VERSION}"),
            "Voltar versão",
        ),
    }
}

/// Mostra uma página: textos, botões e o que fica visível dependem só dela.
unsafe fn go(h: HWND, page: Page) {
    *PAGE.lock().unwrap() = page;
    let removing = REMOVING.load(Ordering::Relaxed);
    let p = plan(installed_version().as_deref(), VERSION);
    let (home, options, action) = headline(&p);
    let (title, note, primary, cancel) = match page {
        Page::Home => (
            home,
            match p {
                Plan::Update { .. } => format!("Atualize para a versão {VERSION} ou desinstale o programa.\n\nSuas configurações são mantidas na atualização."),
                Plan::Downgrade { .. } => format!("Você pode voltar para a versão {VERSION} ou desinstalar o programa.\n\nSuas configurações são mantidas."),
                _ => "Reinstale para reparar os arquivos ou mudar as opções, ou desinstale o programa.\n\nSuas configurações são mantidas na reinstalação.".into(),
            },
            action,
            "Fechar",
        ),
        Page::Options => (options, String::new(), action, "Cancelar"),
        Page::Remove => (
            "Remover o Line Quota?".into(),
            "O programa sai da barra de tarefas e do início do Windows.\n\nSuas configurações ficam guardadas, a menos que você marque abaixo.".into(),
            "Remover",
            "Cancelar",
        ),
        Page::Working => (
            if removing { "Removendo…" } else { "Instalando…" }.into(),
            "Isso leva alguns segundos.".into(),
            if removing { "Remover" } else { action },
            "Cancelar",
        ),
        Page::Finished if SUCCEEDED.load(Ordering::Relaxed) => (
            if removing {
                "Pronto! O Line Quota foi removido."
            } else {
                "Pronto! O Line Quota foi instalado."
            }
            .into(),
            if removing {
                ""
            } else if LAUNCH.load(Ordering::Relaxed) {
                "Ele já está aberto na barra de tarefas."
            } else {
                "Para abrir depois, use o line-quota.exe na pasta de instalação."
            }
            .into(),
            "Concluir",
            "",
        ),
        Page::Finished => (
            if removing {
                "Não foi possível remover"
            } else {
                "Não foi possível instalar"
            }
            .into(),
            MESSAGE.lock().unwrap().clone(),
            "Fechar",
            "",
        ),
    };
    let empty = PAYLOAD.is_empty() && matches!(page, Page::Home | Page::Options);
    set_text(h, ID_STATUS, &title);
    set_text(
        h,
        ID_NOTE,
        if empty && page == Page::Home {
            "Instalador gerado sem o programa. Rode scripts\\package.ps1."
        } else {
            &note
        },
    );
    set_text(h, ID_INSTALL, primary);
    set_text(h, ID_CANCEL, cancel);
    set_text(
        h,
        ID_HINT,
        if empty {
            "Instalador gerado sem o programa. Rode scripts\\package.ps1."
        } else {
            "Instala só para o seu usuário; não precisa de administrador."
        },
    );
    enable(h, ID_INSTALL, page != Page::Working && !empty);
    enable(h, ID_CANCEL, page != Page::Working);
    for (id, on) in [
        (ID_NOTE, page != Page::Options),
        (ID_UNINSTALL, page == Page::Home),
        (ID_FOLDER_LABEL, page == Page::Options),
        (ID_FOLDER, page == Page::Options),
        (ID_BROWSE, page == Page::Options),
        (ID_AUTOSTART, page == Page::Options),
        (ID_LAUNCH, page == Page::Options),
        (ID_HINT, page == Page::Options),
        (ID_PURGE, page == Page::Remove),
        (ID_PROGRESS, page == Page::Working),
        (ID_CANCEL, page != Page::Finished),
    ] {
        show(h, id, on);
    }
    if page == Page::Finished {
        // Sobrou um botão só: ele vai para o canto.
        if let Ok(b) = GetDlgItem(h, ID_INSTALL as i32) {
            let _ = MoveWindow(
                b,
                scale(CANCEL.0),
                scale(CANCEL.1),
                scale(CANCEL.2),
                scale(CANCEL.3),
                true,
            );
        }
    }
    // O foco não pode ficar num controle escondido. Na remoção, começa em "Cancelar".
    let focus = if page == Page::Remove || empty {
        ID_CANCEL
    } else {
        ID_INSTALL
    };
    for id in [ID_INSTALL, ID_CANCEL, ID_UNINSTALL] {
        if let Ok(c) = GetDlgItem(h, id as i32) {
            let style = if id == focus { BS_DEFPUSHBUTTON } else { 0 };
            SendMessageW(c, BM_SETSTYLE, WPARAM(style as usize), LPARAM(1));
        }
    }
    if let Ok(c) = GetDlgItem(h, focus as i32) {
        let _ = SetFocus(c);
    }
    let _ = InvalidateRect(h, None, true);
}

/// Ícones da barra de título e da barra de tarefas, cada um no tamanho exato (o da classe é um só, de 32 px).
unsafe fn set_icons(h: HWND, hinst: HMODULE) {
    for (which, metric) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
        let px = GetSystemMetrics(metric);
        if let Ok(icon) = LoadImageW(
            hinst,
            PCWSTR(std::ptr::without_provenance(1)),
            IMAGE_ICON,
            px,
            px,
            LR_DEFAULTCOLOR,
        ) {
            SendMessageW(
                h,
                WM_SETICON,
                WPARAM(which as usize),
                LPARAM(icon.0 as isize),
            );
        }
    }
}

pub fn run() {
    unsafe {
        let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_PROGRESS_CLASS,
        });
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let dark = apps_dark();
        DARK.store(dark, Ordering::Relaxed);
        let colors = palette();
        for (slot, c) in [
            (&BG_BRUSH, colors.bg),
            (&CARD_BRUSH, colors.card),
            (&EDIT_BRUSH, colors.edit),
        ] {
            slot.store(CreateSolidBrush(c).0 as isize, Ordering::Relaxed);
        }
        FONT.store(font(13, 400), Ordering::Relaxed);
        FONT_BIG.store(font(15, 600), Ordering::Relaxed);
        FONT_TITLE.store(font(24, 600), Ordering::Relaxed);
        let class = w!("LineQuotaSetup");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: hinst.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: LoadIconW(hinst, PCWSTR(std::ptr::without_provenance(1))).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let (cw, ch) = (scale(WINDOW.0), scale(WINDOW.1));
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: cw,
            bottom: ch,
        };
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let _ = AdjustWindowRectEx(&mut rc, style, false, WINDOW_EX_STYLE(0));
        let (ww, wh) = (rc.right - rc.left, rc.bottom - rc.top);
        let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let Ok(h) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("Instalador do Line Quota"),
            style,
            ((sw - ww) / 2).max(0),
            ((sh - wh) / 2).max(0),
            ww,
            wh,
            None,
            None,
            hinst,
            None,
        ) else {
            return;
        };
        MAIN.store(h.0 as isize, Ordering::Relaxed);
        set_icons(h, hinst);
        build(h);
        apply_theme(h);
        go(h, Page::first(installed_version().is_some()));
        let _ = ShowWindow(h, SW_SHOW);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if !IsDialogMessageW(h, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

unsafe fn build(h: HWND) {
    let autostart = installed_version().is_none() || reg_string(RUN_KEY, "LineQuota").is_some();
    let text = |s: &str, r, id, font| mk(h, w!("STATIC"), s, 0, r, id, font);
    let button = |s: &str, style, r, id| mk(h, w!("BUTTON"), s, style | WS_TABSTOP_, r, id, &FONT);

    text("Line Quota", (84, 18, 416, 32), 0, &FONT_TITLE);
    text(
        "Os seus limites, sempre à vista, na barra de tarefas do Windows.",
        (85, 52, 416, 20),
        ID_SUBTITLE,
        &FONT,
    );
    text("", (36, 102, 448, 24), ID_STATUS, &FONT_BIG);
    mk(
        h,
        w!("STATIC"),
        "",
        SS_EDITCONTROL,
        (36, 136, 448, 66),
        ID_NOTE,
        &FONT,
    );

    // Opções da instalação.
    text(
        "Pasta de instalação",
        (36, 138, 300, 20),
        ID_FOLDER_LABEL,
        &FONT,
    );
    // Sem borda própria: a moldura é pintada em volta (FOLDER_BOX), nas cores do tema.
    mk(
        h,
        w!("EDIT"),
        &install_dir().to_string_lossy(),
        WS_TABSTOP_ | ES_AUTOHSCROLL as u32,
        (
            FOLDER_BOX.0 + 8,
            FOLDER_BOX.1 + 6,
            FOLDER_BOX.2 - 16,
            FOLDER_BOX.3 - 12,
        ),
        ID_FOLDER,
        &FONT,
    );
    button("Procurar…", 0, (396, 160, 88, 30), ID_BROWSE);
    let a = button(
        "Iniciar com o Windows",
        BS_AUTOCHECKBOX,
        (36, 204, 448, 24),
        ID_AUTOSTART,
    );
    let l = button(
        "Abrir o Line Quota ao concluir",
        BS_AUTOCHECKBOX,
        (36, 230, 448, 24),
        ID_LAUNCH,
    );
    SendMessageW(a, BM_SETCHECK, WPARAM(autostart as usize), LPARAM(0));
    SendMessageW(l, BM_SETCHECK, WPARAM(1), LPARAM(0));
    text("", (36, 274, 448, 20), ID_HINT, &FONT);

    // Remoção e andamento.
    button(
        "Apagar também minhas configurações e dados",
        BS_AUTOCHECKBOX,
        (36, 208, 448, 24),
        ID_PURGE,
    );
    let bar = mk(
        h,
        w!("msctls_progress32"),
        "",
        0,
        (36, 172, 448, 8),
        ID_PROGRESS,
        &FONT,
    );
    SendMessageW(bar, PBM_SETRANGE32, WPARAM(0), LPARAM(100));

    button("Desinstalar", 0, (20, 332, 116, 32), ID_UNINSTALL);
    button("", BS_DEFPUSHBUTTON, PRIMARY, ID_INSTALL);
    button("Cancelar", 0, CANCEL, ID_CANCEL);
}

/// Trabalho de instalação (outra thread): grava o app numa pasta temporária e roda a instalação silenciosa dele.
fn install_job(hwnd: isize, autostart: bool, launch: bool) {
    let post = |pct: usize, state: isize| unsafe {
        let _ = PostMessageW(
            HWND(hwnd as *mut c_void),
            WM_STEP,
            WPARAM(pct),
            LPARAM(state),
        );
    };
    let result = (|| -> Result<(), String> {
        let destination = get_text(HWND(hwnd as *mut c_void), ID_FOLDER)
            .ok_or("Informe a pasta de instalação.")?;
        let destination = PathBuf::from(destination);
        if !valid_install_dir(&destination) {
            return Err("A pasta deve ser um caminho absoluto terminando em LineQuota.".into());
        }
        let tmp = std::env::temp_dir().join(format!("LineQuotaSetup-{}", std::process::id()));
        std::fs::create_dir_all(&tmp)
            .map_err(|e| format!("não consegui criar a pasta temporária: {e}"))?;
        let exe = tmp.join("line-quota.exe");
        post(15, 0);
        std::fs::write(&exe, PAYLOAD)
            .map_err(|e| format!("não consegui extrair o programa: {e}"))?;
        post(45, 0);
        let mut cmd = std::process::Command::new(&exe);
        cmd.args(["--install", "--quiet"])
            .env("LINEQUOTA_INSTALL_DIR", &destination)
            .creation_flags(CREATE_NO_WINDOW);
        if !autostart {
            cmd.arg("--no-autostart");
        }
        cmd.arg("--no-launch").stdin(std::process::Stdio::null()); // quem abre o app é este instalador (sem herdar pipes)
        let out = cmd
            .output()
            .map_err(|e| format!("não consegui executar a instalação: {e}"));
        let _ = std::fs::remove_dir_all(&tmp);
        let out = out?;
        post(90, 0);
        let installed = destination.join("line-quota.exe");
        if !out.status.success() || !installed.is_file() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if err.is_empty() {
                "a instalação não terminou corretamente".into()
            } else {
                err
            });
        }
        if launch {
            let _ = std::process::Command::new(&installed)
                .current_dir(&destination)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .creation_flags(CREATE_NO_WINDOW | 0x0000_0008)
                .spawn();
        }
        Ok(())
    })();
    match result {
        Ok(()) => post(100, 1),
        Err(e) => {
            *MESSAGE.lock().unwrap() = e;
            post(100, 2)
        }
    }
}

/// Roda `<exe> --uninstall --quiet` apontando para a pasta de instalação.
fn run_uninstall(
    exe: &std::path::Path,
    dir: &std::path::Path,
    purge: bool,
) -> std::io::Result<std::process::Output> {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["--uninstall", "--quiet"])
        .env("LINEQUOTA_INSTALL_DIR", dir)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(std::process::Stdio::null());
    if purge {
        cmd.arg("--purge");
    }
    cmd.output()
}

/// Remoção (outra thread): roda `line-quota.exe --uninstall --quiet` da pasta instalada. Se ele não puder ser
/// executado (apagado ou bloqueado por antivírus, "Acesso negado"), roda a mesma remoção com uma cópia do app
/// embutida neste instalador, gravada numa pasta temporária: ela limpa hooks, registro e arquivos do mesmo jeito.
fn uninstall_job(hwnd: isize, purge: bool) {
    let post = |pct: usize, state: isize| unsafe {
        let _ = PostMessageW(
            HWND(hwnd as *mut c_void),
            WM_STEP,
            WPARAM(pct),
            LPARAM(state),
        );
    };
    let result = (|| -> Result<(), String> {
        let dir = install_dir();
        let exe = dir.join("line-quota.exe");
        post(30, 0);
        let installed = if exe.is_file() {
            run_uninstall(&exe, &dir, purge).ok()
        } else {
            None
        };
        let out = match installed {
            Some(out) => out,
            None => {
                if PAYLOAD.is_empty() {
                    return Err("não consegui executar a remoção: o programa instalado não abre e este instalador está sem o pacote".into());
                }
                let tmp =
                    std::env::temp_dir().join(format!("LineQuotaRemove-{}", std::process::id()));
                std::fs::create_dir_all(&tmp)
                    .map_err(|e| format!("não consegui criar a pasta temporária: {e}"))?;
                let tmp_exe = tmp.join("line-quota.exe");
                post(50, 0);
                let result = std::fs::write(&tmp_exe, PAYLOAD)
                    .map_err(|e| format!("não consegui extrair o programa: {e}"))
                    .and_then(|()| {
                        run_uninstall(&tmp_exe, &dir, purge)
                            .map_err(|e| format!("não consegui executar a remoção: {e}"))
                    });
                let _ = std::fs::remove_dir_all(&tmp);
                result?
            }
        };
        post(90, 0);
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if err.is_empty() {
                "a remoção não terminou corretamente".into()
            } else {
                err
            });
        }
        Ok(())
    })();
    match result {
        Ok(()) => post(100, 1),
        Err(e) => {
            *MESSAGE.lock().unwrap() = e;
            post(100, 2)
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let (id, code) = (wp.0 & 0xFFFF, (wp.0 >> 16) & 0xFFFF);
            // Só cliques reais de botão (lp = controle): ignora IDOK/IDCANCEL sintéticos do gerenciador de diálogo.
            if code != 0 || lp.0 == 0 {
                return LRESULT(0);
            }
            let page = *PAGE.lock().unwrap();
            match id {
                ID_CANCEL => match page.back(installed_version().is_some()) {
                    Some(previous) if previous != page => go(hwnd, previous),
                    Some(_) => {}
                    None => {
                        let _ = DestroyWindow(hwnd);
                    }
                },
                ID_BROWSE => choose_install_folder(),
                ID_UNINSTALL => go(hwnd, Page::Remove),
                ID_INSTALL => match page {
                    Page::Home => go(hwnd, Page::Options),
                    Page::Options => {
                        REMOVING.store(false, Ordering::Relaxed);
                        let (autostart, launch) =
                            (checked(hwnd, ID_AUTOSTART), checked(hwnd, ID_LAUNCH));
                        LAUNCH.store(launch, Ordering::Relaxed);
                        go(hwnd, Page::Working);
                        let h = hwnd.0 as isize;
                        std::thread::spawn(move || install_job(h, autostart, launch));
                    }
                    Page::Remove => {
                        REMOVING.store(true, Ordering::Relaxed);
                        let purge = checked(hwnd, ID_PURGE);
                        go(hwnd, Page::Working);
                        let h = hwnd.0 as isize;
                        std::thread::spawn(move || uninstall_job(h, purge));
                    }
                    Page::Working => {}
                    Page::Finished => {
                        let _ = DestroyWindow(hwnd);
                    }
                },
                _ => {}
            }
            LRESULT(0)
        }
        WM_STEP => {
            if let Ok(bar) = GetDlgItem(hwnd, ID_PROGRESS as i32) {
                SendMessageW(bar, PBM_SETPOS, wp, LPARAM(0));
            }
            if lp.0 != 0 {
                SUCCEEDED.store(lp.0 == 1, Ordering::Relaxed);
                go(hwnd, Page::Finished);
            }
            LRESULT(0)
        }
        // Enter aciona o botão com foco; fora dos botões (pasta, opções), o principal.
        DM_GETDEFID => {
            let focused = GetDlgCtrlID(GetFocus()) as usize;
            let id = match focused {
                ID_CANCEL | ID_UNINSTALL | ID_BROWSE => focused,
                _ => ID_INSTALL,
            };
            LRESULT(((DC_HASDEFID as isize) << 16) | id as isize)
        }
        WM_CLOSE if *PAGE.lock().unwrap() == Page::Working => LRESULT(0), // termina o que começou
        WM_ERASEBKGND => {
            buffered(hwnd, HDC(wp.0 as *mut c_void), paint_background);
            LRESULT(1)
        }
        WM_CTLCOLOREDIT => {
            let (hdc, colors) = (HDC(wp.0 as *mut c_void), palette());
            SetTextColor(hdc, colors.text);
            SetBkColor(hdc, colors.edit);
            LRESULT(EDIT_BRUSH.load(Ordering::Relaxed))
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            let (hdc, colors) = (HDC(wp.0 as *mut c_void), palette());
            // Título, subtítulo e botões de baixo ficam fora do cartão.
            let (bg, brush) = match GetDlgCtrlID(HWND(lp.0 as *mut c_void)) as usize {
                0 | ID_SUBTITLE | ID_INSTALL | ID_CANCEL | ID_UNINSTALL => (colors.bg, &BG_BRUSH),
                _ => (colors.card, &CARD_BRUSH),
            };
            let dim = matches!(
                GetDlgCtrlID(HWND(lp.0 as *mut c_void)) as usize,
                ID_HINT | ID_SUBTITLE
            );
            SetTextColor(hdc, if dim { colors.hint } else { colors.text });
            SetBkColor(hdc, bg);
            LRESULT(brush.load(Ordering::Relaxed))
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Pinta num bitmap e copia de uma vez: o fundo nunca aparece pela metade.
unsafe fn buffered(h: HWND, hdc: HDC, paint: unsafe fn(HWND, HDC)) {
    let mut rc = RECT::default();
    let _ = GetClientRect(h, &mut rc);
    let mem = CreateCompatibleDC(hdc);
    let bmp = CreateCompatibleBitmap(hdc, rc.right, rc.bottom);
    if mem.0.is_null() || bmp.0.is_null() {
        paint(h, hdc);
    } else {
        let old = SelectObject(mem, bmp);
        paint(h, mem);
        let _ = BitBlt(hdc, 0, 0, rc.right, rc.bottom, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old);
    }
    let _ = DeleteObject(bmp);
    let _ = DeleteDC(mem);
}

/// Fundo, ícone do topo, cartão do conteúdo e a moldura do campo da pasta.
unsafe fn paint_background(h: HWND, hdc: HDC) {
    let colors = palette();
    let mut rc = RECT::default();
    let _ = GetClientRect(h, &mut rc);
    FillRect(
        hdc,
        &rc,
        HBRUSH(BG_BRUSH.load(Ordering::Relaxed) as *mut c_void),
    );
    let px = scale(48);
    if let Ok(icon) = LoadImageW(
        GetModuleHandleW(None).unwrap_or_default(),
        PCWSTR(std::ptr::without_provenance(1)),
        IMAGE_ICON,
        px,
        px,
        LR_DEFAULTCOLOR,
    ) {
        let icon = HICON(icon.0);
        let _ = DrawIconEx(hdc, scale(24), scale(21), icon, px, px, 0, None, DI_NORMAL);
        let _ = DestroyIcon(icon);
    }
    rounded(hdc, CARD, colors.card, colors.border, 10);
    if *PAGE.lock().unwrap() == Page::Options {
        rounded(hdc, FOLDER_BOX, colors.edit, colors.edit_border, 6);
    }
}

unsafe fn rounded(
    hdc: HDC,
    (x, y, w, h): (i32, i32, i32, i32),
    fill: COLORREF,
    border: COLORREF,
    radius: i32,
) {
    let (b, p) = (CreateSolidBrush(fill), CreatePen(PS_SOLID, 1, border));
    let (ob, op) = (SelectObject(hdc, b), SelectObject(hdc, p));
    let _ = RoundRect(
        hdc,
        scale(x),
        scale(y),
        scale(x + w),
        scale(y + h),
        scale(radius),
        scale(radius),
    );
    SelectObject(hdc, ob);
    SelectObject(hdc, op);
    let _ = DeleteObject(b);
    let _ = DeleteObject(p);
}
