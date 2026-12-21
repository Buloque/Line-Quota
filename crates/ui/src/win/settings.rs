//! Janela de configurações (controles nativos do Windows). Cada controle reaproveita o ID de
//! comando do menu: o clique vira um WM_COMMAND para a janela do widget, que aplica e salva.
use super::*;

static SET_HWND: AtomicIsize = AtomicIsize::new(0);
static SET_FONT: AtomicIsize = AtomicIsize::new(0);
static SET_FONT_TITLE: AtomicIsize = AtomicIsize::new(0);
const ID_STATUS: usize = 900;
const ID_HINT: usize = 901; // texto de ajuda (cinza)
const ID_CLOSE: usize = 999;
const TIMER_SYNC: usize = 3;

/// Comboboxes: o ID do controle é a base do comando; o item escolhido soma ao ID.
const COMBOS: [usize; 9] = [
    ID_ACTSTYLE,
    ID_BARSTYLE,
    ID_DISPLAY,
    ID_LABELS,
    ID_FONT,
    ID_ANCHOR,
    ID_MONITOR,
    ID_THRESH,
    ID_CHATWIN,
];

unsafe fn mk(
    parent: HWND,
    class: PCWSTR,
    text: &str,
    style: u32,
    r: (i32, i32, i32, i32),
    id: usize,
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
    let font = SET_FONT.load(Ordering::Relaxed);
    if font != 0 {
        SendMessageW(h, WM_SETFONT, WPARAM(font as usize), LPARAM(1));
    }
    h
}

const BS_CHECK: u32 = 0x3 | 0x10000; // AUTOCHECKBOX | WS_TABSTOP
const BS_PUSH: u32 = 0x10000;
const CB_LIST: u32 = 0x3 | 0x200000 | 0x10000; // DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP

unsafe fn check(p: HWND, text: &str, x: i32, y: i32, w: i32, id: usize) {
    mk(p, w!("BUTTON"), text, BS_CHECK, (x, y, w, 22), id);
}
unsafe fn push(p: HWND, text: &str, x: i32, y: i32, w: i32, id: usize) {
    mk(p, w!("BUTTON"), text, BS_PUSH, (x, y, w, 26), id);
}
unsafe fn label(p: HWND, text: &str, x: i32, y: i32, w: i32) {
    mk(p, w!("STATIC"), text, 0, (x, y + 4, w, 18), 0);
}
unsafe fn combo(p: HWND, x: i32, y: i32, w: i32, id: usize, items: &[&str]) -> HWND {
    let h = mk(p, w!("COMBOBOX"), "", CB_LIST, (x, y, w, 200), id);
    for it in items {
        SendMessageW(
            h,
            CB_ADDSTRING,
            WPARAM(0),
            LPARAM(wide0(it).as_ptr() as isize),
        );
    }
    h
}

/// Cartões (fundo das seções), em unidades de 96 dpi; pintados no WM_ERASEBKGND.
static CARDS: Mutex<Vec<(i32, i32, i32, i32)>> = Mutex::new(Vec::new());

// Grade da janela, em unidades de 96 dpi: três colunas iguais, para caber também em telas baixas ou com zoom.
const MARGIN: i32 = 16;
const GAP: i32 = 12;
const COL_W: i32 = 296;
const PAD: i32 = 12;
const INNER_W: i32 = COL_W - 2 * PAD;
const LABEL_W: i32 = 96;
const CHECK_H: i32 = 24;
const ROW_H: i32 = 30;
const INDENT: i32 = 18;

/// Monta uma coluna de cima para baixo: cada linha ocupa a sua altura, então nada se sobrepõe.
struct Column {
    h: HWND,
    x: i32,
    y: i32,
    card_top: i32,
}

impl Column {
    fn new(h: HWND, index: i32) -> Self {
        Self {
            h,
            x: MARGIN + index * (COL_W + GAP) + PAD,
            y: MARGIN,
            card_top: MARGIN,
        }
    }
    unsafe fn begin(&mut self, title: &str) {
        self.card_top = self.y;
        let t = mk(
            self.h,
            w!("STATIC"),
            title,
            0,
            (self.x, self.y + 10, INNER_W, 20),
            0,
        );
        let font = SET_FONT_TITLE.load(Ordering::Relaxed);
        if font != 0 {
            SendMessageW(t, WM_SETFONT, WPARAM(font as usize), LPARAM(1));
        }
        self.y += 36;
    }
    /// Fecha o cartão; devolve onde ele termina.
    fn end(&mut self) -> i32 {
        let bottom = self.y + PAD - 2;
        CARDS
            .lock()
            .unwrap()
            .push((self.x - PAD, self.card_top, COL_W, bottom - self.card_top));
        self.y = bottom + GAP;
        bottom
    }
    unsafe fn check(&mut self, text: &str, id: usize) {
        check(self.h, text, self.x, self.y, INNER_W, id);
        self.y += CHECK_H;
    }
    /// Opção que depende da de cima.
    unsafe fn sub_check(&mut self, text: &str, id: usize) {
        check(self.h, text, self.x + INDENT, self.y, INNER_W - INDENT, id);
        self.y += CHECK_H;
    }
    unsafe fn check_pair(&mut self, a: (&str, usize), b: (&str, usize)) {
        let w = INNER_W / 2;
        check(self.h, a.0, self.x, self.y, w, a.1);
        check(self.h, b.0, self.x + w, self.y, w, b.1);
        self.y += CHECK_H;
    }
    unsafe fn combo(&mut self, text: &str, id: usize, items: &[&str]) -> HWND {
        label(self.h, text, self.x, self.y, LABEL_W);
        let c = combo(
            self.h,
            self.x + LABEL_W,
            self.y,
            INNER_W - LABEL_W,
            id,
            items,
        );
        self.y += ROW_H;
        c
    }
    /// Provedor com botões próprios à direita, alinhados à coluna dos comboboxes.
    unsafe fn check_buttons(&mut self, item: (&str, usize), buttons: &[(&str, usize, i32)]) {
        check(self.h, item.0, self.x, self.y + 2, LABEL_W, item.1);
        self.buttons_at(self.x + LABEL_W, buttons);
    }
    unsafe fn buttons(&mut self, buttons: &[(&str, usize, i32)]) {
        self.buttons_at(self.x, buttons);
    }
    unsafe fn buttons_at(&mut self, mut x: i32, buttons: &[(&str, usize, i32)]) {
        for (text, id, w) in buttons {
            push(self.h, text, x, self.y, *w, *id);
            x += w + 8;
        }
        self.y += ROW_H + 2;
    }
    unsafe fn text(&mut self, text: &str, id: usize) {
        mk(
            self.h,
            w!("STATIC"),
            text,
            0,
            (self.x, self.y, INNER_W, 18),
            id,
        );
        self.y += 24;
    }
    fn space(&mut self, px: i32) {
        self.y += px;
    }
}

/// Cria todos os controles; devolve o tamanho da área útil (96 dpi).
unsafe fn build(h: HWND) -> (i32, i32) {
    CARDS.lock().unwrap().clear();

    // Coluna 1: aparência e ordem na barra.
    let mut c = Column::new(h, 0);
    c.begin("Aparência");
    c.combo(
        "Exibição",
        ID_DISPLAY,
        &["Número", "Gráfico", "Gráfico + número"],
    );
    c.combo(
        "Gráfico",
        ID_BARSTYLE,
        &["Barra horizontal", "Barra vertical", "Círculo", "Blocos"],
    );
    c.combo(
        "Identificação",
        ID_LABELS,
        &["Ícone", "Texto (Cl / Cx)", "Nenhuma"],
    );
    let fc = c.combo("Fonte", ID_FONT, &[]);
    for (i, n) in FONTS.iter().enumerate().filter(|(_, n)| font_installed(n)) {
        let idx = SendMessageW(
            fc,
            CB_ADDSTRING,
            WPARAM(0),
            LPARAM(wide0(n).as_ptr() as isize),
        )
        .0;
        SendMessageW(fc, CB_SETITEMDATA, WPARAM(idx as usize), LPARAM(i as isize));
    }
    c.combo("Atividade", ID_ACTSTYLE, &["Ponto grande", "Ponto pequeno"]);
    c.space(4);
    c.check_pair(
        ("Limite de 5 horas", ID_SHOW_5H),
        ("Limite semanal", ID_SHOW_WEEK),
    );
    c.check("Mostrar o que resta (em vez do usado)", ID_SHOW_REMAINING);
    c.check("Mostrar rótulos (5h / 7d / 30d)", ID_TAGS);
    c.check("Tarefa ativa / aguardando resposta", ID_SHOW_ACTIVITY);
    c.check("Fundo transparente", ID_TRANSPARENT);
    c.end();

    // Os ícones, na ordem atual; é só arrastar para onde quiser.
    c.begin("Ordem na barra");
    c.text("Arraste os ícones para mudar a ordem.", ID_HINT);
    super::order_strip::create(h, c.x, c.y);
    c.space(super::order_strip::TILE_H);
    let left = c.end();

    // Coluna 2: provedores e alertas. O que é só de um provedor fica na linha dele.
    let mut c = Column::new(h, 1);
    c.begin("Provedores");
    c.check("Claude Code", ID_PROVIDER);
    c.check("Codex", ID_PROVIDER + 1);
    c.check("OpenCode", ID_PROVIDER + 2);
    c.check_buttons(
        ("Cursor", ID_PROVIDER + 3),
        &[
            ("Colar cookie", ID_CURSOR_PASTE, 104),
            ("Limpar", ID_CURSOR_CLEAR, 64),
        ],
    );
    c.check_buttons(
        ("Antigravity", ID_PROVIDER + 4),
        &[("Escolher cotas  ▾", ID_AG_MENU, 176)],
    );
    c.check("Modo automático (só o que está aberto)", ID_AUTO);
    c.sub_check("Ocultar se nada estiver aberto", ID_AUTO_HIDE);
    c.end();

    c.begin("Alertas");
    c.check("Alertas ativados", ID_ALERT_ENABLED);
    c.check("Mostrar notificações do Windows", ID_ALERT_TOAST);
    c.check("Tocar som", ID_ALERT_SOUND);
    c.check("Avisar quando o limite renovar", ID_ALERT_RESET);
    c.check("Avisar quando a tarefa terminar", ID_ALERT_DONE);
    c.check("Avisar quando precisar de resposta", ID_ALERT_INPUT);
    c.space(4);
    let labels: Vec<String> = THRESHOLD_PRESETS
        .iter()
        .map(|p| {
            p.iter()
                .map(|t| format!("{t:.0}%"))
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .collect();
    c.combo(
        "Avisar acima de",
        ID_THRESH,
        &labels.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    c.buttons(&[("Testar notificação", ID_ALERT_TEST, INNER_W)]);
    let middle = c.end();

    // Coluna 3: conta, posição e sistema.
    let mut c = Column::new(h, 2);
    c.begin("Conta Claude");
    c.text("", ID_STATUS);
    c.buttons(&[
        ("Entrar (abre o navegador)", ID_CLAUDE_LOGIN, 164),
        ("Colar código", ID_CLAUDE_PASTE, 100),
    ]);
    c.buttons(&[("Sair da conta Claude", ID_CLAUDE_LOGOUT, INNER_W)]);
    c.end();

    c.begin("Posição e visibilidade");
    c.combo(
        "Na barra",
        ID_ANCHOR,
        &[
            "Ao lado da bandeja",
            "Início da barra",
            "Centro da barra",
            "Livre (arrastar)",
        ],
    );
    let screens: Vec<String> = std::iter::once("Automático".to_string())
        .chain(monitors().iter().enumerate().map(|(i, m)| {
            format!(
                "Monitor {}{}",
                i + 1,
                if m.primary { " (principal)" } else { "" }
            )
        }))
        .collect();
    c.combo(
        "Monitor",
        ID_MONITOR,
        &screens.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    c.space(4);
    c.check("Travar a posição na barra", ID_LOCK);
    c.check("Ocultar em tela cheia", ID_FULLSCREEN_HIDE);
    c.end();

    c.begin("Sistema");
    let wl: Vec<String> = CHAT_WINDOWS
        .iter()
        .map(|m| crate::view::fmt_window(*m))
        .collect();
    c.combo(
        "Chats recentes",
        ID_CHATWIN,
        &wl.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    c.check("Iniciar com o Windows", ID_AUTOSTART);
    c.space(4);
    c.buttons(&[("Atualizar agora", ID_REFRESH, INNER_W)]);
    c.buttons(&[
        ("Abrir config.toml", ID_OPEN_CONFIG, 122),
        ("Recarregar do arquivo", ID_RELOAD, 142),
    ]);
    let right = c.end();

    // O último cartão de cada coluna desce até a mesma linha.
    let bottom = left.max(middle).max(right);
    for card in CARDS.lock().unwrap().iter_mut() {
        if [left, middle, right].contains(&(card.1 + card.3)) {
            card.3 = bottom - card.1;
        }
    }
    let width = 2 * MARGIN + 3 * COL_W + 2 * GAP;
    push(
        h,
        "Fechar",
        width - MARGIN - 104,
        bottom + GAP,
        104,
        ID_CLOSE,
    );
    (width, bottom + GAP + 26 + GAP)
}

/// Segoe UI na altura e no peso pedidos (pixels a 96 dpi).
unsafe fn ui_font(px: i32, weight: i32) -> isize {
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

pub(super) unsafe fn open() {
    let cur = SET_HWND.load(Ordering::Relaxed);
    if cur != 0 {
        let h = HWND(cur as *mut _);
        let _ = ShowWindow(h, SW_RESTORE);
        let _ = SetForegroundWindow(h);
        return;
    }
    let hinst = GetModuleHandleW(None).unwrap_or_default();
    let class = w!("LineQuotaSettings");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(proc),
        hInstance: hinst.into(),
        lpszClassName: class,
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        hIcon: LoadIconW(hinst, PCWSTR(std::ptr::without_provenance(1))).unwrap_or_default(),
        hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as usize as *mut c_void),
        ..Default::default()
    };
    RegisterClassW(&wc);
    SET_FONT.store(ui_font(12, 400), Ordering::Relaxed);
    SET_FONT_TITLE.store(ui_font(14, 600), Ordering::Relaxed);

    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
    let Ok(h) = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class,
        w!("Line Quota — Configurações"),
        style,
        0,
        0,
        100,
        100,
        None,
        None,
        hinst,
        None,
    ) else {
        return;
    };
    SET_HWND.store(h.0 as isize, Ordering::Relaxed);

    // O conteúdo define o tamanho da janela.
    let (cw, ch) = build(h);
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: scale(cw),
        bottom: scale(ch),
    };
    let _ = AdjustWindowRectEx(&mut rc, style, false, WINDOW_EX_STYLE(0));
    let (ww, wh) = (rc.right - rc.left, rc.bottom - rc.top);
    let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
    let _ = SetWindowPos(
        h,
        None,
        ((sw - ww) / 2).max(0),
        ((sh - wh) / 2).max(0),
        ww,
        wh,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );

    apply_theme(h);
    sync(h);
    SetTimer(h, TIMER_SYNC, 2000, None);
    let _ = ShowWindow(h, SW_SHOW);
    let _ = SetForegroundWindow(h);
}

pub(super) unsafe fn sync_if_open() {
    let h = SET_HWND.load(Ordering::Relaxed);
    if h != 0 {
        sync(HWND(h as *mut _));
    }
}

unsafe fn set_check(h: HWND, id: usize, on: bool) {
    if let Ok(c) = GetDlgItem(h, id as i32) {
        SendMessageW(c, BM_SETCHECK, WPARAM(on as usize), LPARAM(0));
    }
}

unsafe fn set_sel(h: HWND, id: usize, idx: usize) {
    if let Ok(c) = GetDlgItem(h, id as i32) {
        SendMessageW(c, CB_SETCURSEL, WPARAM(idx), LPARAM(0));
    }
}

/// Reflete a configuração atual nos controles.
unsafe fn sync(h: HWND) {
    let Some(ctx) = CTX.get() else { return };
    let cfg = ctx.shared.config.lock().unwrap().clone();
    let (u, a) = (&cfg.ui, &cfg.alerts);
    for (id, on) in [
        (ID_TRANSPARENT, u.transparent),
        (ID_SHOW_REMAINING, u.show_remaining),
        (ID_SHOW_5H, cfg.claude.show_five_hour),
        (ID_SHOW_WEEK, cfg.claude.show_weekly),
        (ID_TAGS, u.show_tags),
        (ID_LOCK, u.locked),
        (ID_SHOW_ACTIVITY, cfg.claude.show_activity),
        (ID_ALERT_ENABLED, a.enabled),
        (ID_ALERT_TOAST, a.toast),
        (ID_ALERT_SOUND, a.sound),
        (ID_ALERT_RESET, a.notify_reset),
        (ID_ALERT_DONE, a.notify_task_done),
        (ID_ALERT_INPUT, a.notify_needs_input),
        (ID_PROVIDER, cfg.claude.enabled),
        (ID_PROVIDER + 1, cfg.codex.enabled),
        (ID_PROVIDER + 2, cfg.opencode.enabled),
        (ID_PROVIDER + 3, cfg.cursor.enabled),
        (ID_PROVIDER + 4, cfg.antigravity.enabled),
        (ID_AUTO, u.auto_mode),
        (ID_AUTO_HIDE, u.auto_hide_when_none),
        (ID_FULLSCREEN_HIDE, u.hide_fullscreen),
        (ID_AUTOSTART, autostart_enabled()),
    ] {
        set_check(h, id, on);
    }
    set_sel(
        h,
        ID_DISPLAY,
        match u.display {
            DisplayMode::Number => 0,
            DisplayMode::Bar => 1,
            DisplayMode::Both => 2,
        },
    );
    set_sel(
        h,
        ID_BARSTYLE,
        match u.bar_style {
            BarStyle::Horizontal => 0,
            BarStyle::Vertical => 1,
            BarStyle::Ring => 2,
            BarStyle::Blocks => 3,
        },
    );
    set_sel(
        h,
        ID_ACTSTYLE,
        if u.activity_style == ActivityStyle::SmallDot {
            1
        } else {
            0
        },
    );
    set_sel(
        h,
        ID_LABELS,
        match u.labels {
            LabelStyle::Icon => 0,
            LabelStyle::Text => 1,
            LabelStyle::None => 2,
        },
    );
    set_sel(
        h,
        ID_ANCHOR,
        match u.anchor {
            Anchor::BesideTray => 0,
            Anchor::TaskbarStart => 1,
            Anchor::TaskbarCenter => 2,
            Anchor::Custom => 3,
        },
    );
    set_sel(h, ID_MONITOR, u.monitor as usize);
    set_sel(
        h,
        ID_THRESH,
        THRESHOLD_PRESETS
            .iter()
            .position(|p| a.thresholds == *p)
            .unwrap_or(usize::MAX),
    );
    set_sel(
        h,
        ID_CHATWIN,
        CHAT_WINDOWS
            .iter()
            .position(|m| *m == u.chat_window_mins)
            .unwrap_or(usize::MAX),
    );
    if let Ok(fc) = GetDlgItem(h, ID_FONT as i32) {
        let n = SendMessageW(fc, CB_GETCOUNT, WPARAM(0), LPARAM(0)).0;
        for i in 0..n {
            let d = SendMessageW(fc, CB_GETITEMDATA, WPARAM(i as usize), LPARAM(0)).0 as usize;
            if FONTS.get(d).is_some_and(|f| *f == u.font) {
                SendMessageW(fc, CB_SETCURSEL, WPARAM(i as usize), LPARAM(0));
            }
        }
    }
    let status = if ctx.shared.account.logged_in() {
        "Claude: conectado"
    } else {
        "Claude: não conectado"
    };
    if let Ok(s) = GetDlgItem(h, ID_STATUS as i32) {
        let _ = SetWindowTextW(s, PCWSTR(wide0(status).as_ptr()));
    }
    super::order_strip::refresh(h);
    let cursor_txt = if ctx.shared.account.cursor_connected() {
        "Trocar cookie"
    } else {
        "Colar cookie"
    };
    if let Ok(s) = GetDlgItem(h, ID_CURSOR_PASTE as i32) {
        let _ = SetWindowTextW(s, PCWSTR(wide0(cursor_txt).as_ptr()));
    }
}

/// Menu de cotas do Antigravity (marcas): escolhe quais mostrar e se vão juntas num gráfico só.
unsafe fn antigravity_menu(parent: HWND, button: HWND, tile: HWND) {
    let Some(ctx) = CTX.get() else { return };
    let v = ctx.shared.config.lock().unwrap().antigravity_view.clone();
    let Ok(menu) = CreatePopupMenu() else { return };
    let item = |id: usize, text: &str, on: bool| {
        let flags = MF_STRING | if on { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, flags, id, PCWSTR(wide0(text).as_ptr()));
    };
    item(ID_AG_GEMINI, "Gemini", v.gemini);
    item(
        ID_AG_CLAUDE_WEEKLY,
        "Claude e GPT (semanal)",
        v.claude_weekly,
    );
    item(ID_AG_CLAUDE_5H, "Claude e GPT (5 horas)", v.claude_5h);
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    item(ID_AG_COMBINED, "Juntar num gráfico só", v.combined);
    item(
        ID_AG_CLAUDE_LOCK,
        "Cadeado do Claude e GPT (semanal esgotado)",
        v.claude_lock,
    );
    let mut r = RECT::default();
    let _ = GetWindowRect(button, &mut r);
    theme_menus();
    let cmd = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN,
        r.left,
        r.bottom,
        0,
        parent,
        None,
    )
    .0 as usize;
    let _ = DestroyMenu(menu);
    if cmd != 0 {
        SendMessageW(tile, WM_COMMAND, WPARAM(cmd), LPARAM(0));
        sync(parent);
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let (id, code) = (wp.0 & 0xFFFF, (wp.0 >> 16) & 0xFFFF);
            let tile = CTX
                .get()
                .map(|c| HWND(c.shared.hwnd.load(Ordering::Relaxed) as *mut _))
                .unwrap_or_default();
            if id == ID_CLOSE {
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            if id == ID_AG_MENU && code == 0 {
                antigravity_menu(hwnd, HWND(lp.0 as *mut _), tile);
                return LRESULT(0);
            }
            let cmd = if COMBOS.contains(&id) {
                if code != 1 {
                    return LRESULT(0);
                } // só CBN_SELCHANGE
                let sel = SendMessageW(HWND(lp.0 as *mut _), CB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
                if sel < 0 {
                    return LRESULT(0);
                }
                let sel = sel as usize;
                match id {
                    ID_FONT => {
                        SendMessageW(HWND(lp.0 as *mut _), CB_GETITEMDATA, WPARAM(sel), LPARAM(0)).0
                            as usize
                            + ID_FONT
                    }
                    _ => id + sel,
                }
            } else {
                if code != 0 {
                    return LRESULT(0);
                } // só BN_CLICKED
                id
            };
            SendMessageW(tile, WM_COMMAND, WPARAM(cmd), LPARAM(0));
            sync(hwnd);
            LRESULT(0)
        }
        WM_TIMER | WM_SETTINGCHANGE => {
            if apps_dark() != DARK.load(Ordering::Relaxed) {
                apply_theme(hwnd);
            }
            sync(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => {
            buffered(hwnd, HDC(wp.0 as *mut c_void), paint_background);
            LRESULT(1)
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN | WM_CTLCOLORLISTBOX => {
            // SAFETY: for these WM_CTLCOLOR messages, wParam is the borrowed control HDC and
            // lParam the HWND of the control (or of the combobox list).
            let dark = DARK.load(Ordering::Relaxed);
            let hdc = HDC(wp.0 as *mut c_void);
            let id = GetDlgCtrlID(HWND(lp.0 as *mut c_void)) as usize;
            // Só o "Fechar" fica fora dos cartões.
            let (bg, brush) = if id == ID_CLOSE {
                (bg_color(dark), &BG_BRUSH)
            } else {
                (card_color(dark), &CARD_BRUSH)
            };
            SetTextColor(
                hdc,
                if id == ID_HINT {
                    hint_color(dark)
                } else {
                    fg_color(dark)
                },
            );
            SetBkColor(hdc, bg);
            LRESULT(brush.load(Ordering::Relaxed))
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, TIMER_SYNC);
            SET_HWND.store(0, Ordering::Relaxed);
            for font in [&SET_FONT, &SET_FONT_TITLE] {
                let f = font.swap(0, Ordering::Relaxed);
                if f != 0 {
                    let _ = DeleteObject(HGDIOBJ(f as *mut c_void));
                }
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// ---------- Tema (claro/escuro do Windows) ----------

pub(super) static DARK: AtomicBool = AtomicBool::new(false);
static BG_BRUSH: AtomicIsize = AtomicIsize::new(0);
static CARD_BRUSH: AtomicIsize = AtomicIsize::new(0);

/// true se os apps do Windows usam o tema escuro.
fn apps_dark() -> bool {
    let mut v: u32 = 1;
    let mut size = 4u32;
    // SAFETY: RegGetValueW writes at most the 4-byte DWORD buffer provided below.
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

pub(super) fn bg_color(dark: bool) -> COLORREF {
    COLORREF(if dark { 0x00202020 } else { 0x00F3F3F3 })
}
/// Fundo dos cartões, um pouco destacado do fundo da janela.
pub(super) fn card_color(dark: bool) -> COLORREF {
    COLORREF(if dark { 0x002B2B2B } else { 0x00FDFDFD })
}
fn card_border(dark: bool) -> COLORREF {
    COLORREF(if dark { 0x003A3A3A } else { 0x00E0E0E0 })
}
fn hint_color(dark: bool) -> COLORREF {
    COLORREF(if dark { 0x00A8A8A8 } else { 0x00606060 })
}
pub(super) fn fg_color(dark: bool) -> COLORREF {
    COLORREF(if dark { 0x00F0F0F0 } else { 0x00101010 })
}

unsafe extern "system" fn theme_child(h: HWND, lp: LPARAM) -> BOOL {
    // SAFETY: EnumChildWindows invokes this callback synchronously; LPARAM carries a bool
    // value, not a pointer, and each child HWND is borrowed only during the callback.
    use windows::Win32::UI::Controls::SetWindowTheme;
    let mut cls = [0u16; 16];
    let n = GetClassNameW(h, &mut cls) as usize;
    let name = String::from_utf16_lossy(&cls[..n]).to_lowercase();
    let dark = lp.0 != 0;
    let theme = match (dark, name.as_str()) {
        (true, "combobox") => w!("DarkMode_CFD"),
        (true, _) => w!("DarkMode_Explorer"),
        (false, _) => w!("Explorer"),
    };
    let _ = SetWindowTheme(h, theme, PCWSTR::null());
    TRUE
}

/// Aplica claro/escuro: barra de título, controles e fundo.
unsafe fn apply_theme(h: HWND) {
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
    let dark = apps_dark();
    DARK.store(dark, Ordering::Relaxed);
    set_brush(&BG_BRUSH, bg_color(dark));
    set_brush(&CARD_BRUSH, card_color(dark));
    let flag = BOOL::from(dark);
    // SAFETY: DwmSetWindowAttribute reads exactly the BOOL-sized value while this stack value lives.
    let _ = DwmSetWindowAttribute(
        h,
        DWMWINDOWATTRIBUTE(20),
        &flag as *const BOOL as *const c_void,
        4,
    );
    let _ = EnumChildWindows(h, Some(theme_child), LPARAM(dark as isize));
    let _ = RedrawWindow(
        h,
        None,
        None,
        RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_FRAME,
    );
}

unsafe fn set_brush(slot: &AtomicIsize, c: COLORREF) {
    let nb = CreateSolidBrush(c);
    if nb.0.is_null() {
        return;
    }
    let old = slot.swap(nb.0 as isize, Ordering::Relaxed);
    if old != 0 {
        let _ = DeleteObject(HGDIOBJ(old as *mut c_void));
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

/// Fundo da janela e os cartões das seções.
unsafe fn paint_background(h: HWND, hdc: HDC) {
    let dark = DARK.load(Ordering::Relaxed);
    let mut rc = RECT::default();
    let _ = GetClientRect(h, &mut rc);
    fill(hdc, &rc, bg_color(dark));
    let (b, p) = (
        CreateSolidBrush(card_color(dark)),
        CreatePen(PS_SOLID, 1, card_border(dark)),
    );
    let (ob, op) = (SelectObject(hdc, b), SelectObject(hdc, p));
    for (x, y, w, h) in CARDS.lock().unwrap().iter() {
        let _ = RoundRect(
            hdc,
            scale(*x),
            scale(*y),
            scale(x + w),
            scale(y + h),
            scale(10),
            scale(10),
        );
    }
    SelectObject(hdc, ob);
    SelectObject(hdc, op);
    let _ = DeleteObject(b);
    let _ = DeleteObject(p);
}
