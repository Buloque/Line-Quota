#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod install;
#[cfg(windows)]
mod setup;

use lq_core::config::Config;
use lq_core::config_file::ConfigFile;
use lq_core::notify::{Notification, Notifier, Severity, Snap};
use lq_core::provider::Provider;
use lq_core::time::now_secs;
use lq_ui::view::ProviderRow;
use lq_ui::win::{self, Shared};
use std::io::Read;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

fn config_path() -> PathBuf {
    PathBuf::from(std::env::var("APPDATA").unwrap_or_default())
        .join("LineQuota")
        .join("config.toml")
}

/// Quais agentes parecem instalados: pastas de dados do Claude Code, Codex e OpenCode.
fn detect_installed() -> [bool; 5] {
    let home = PathBuf::from(
        std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_default(),
    );
    let opencode = std::env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home.join(".local").join("share"))
        .join("opencode");
    let cursor = home.join(".cursor").is_dir()
        || PathBuf::from(std::env::var("APPDATA").unwrap_or_default())
            .join("Cursor")
            .is_dir();
    let antigravity = home.join(".gemini").join("antigravity").is_dir()
        || PathBuf::from(std::env::var("APPDATA").unwrap_or_default())
            .join("Antigravity")
            .is_dir();
    [
        home.join(".claude").is_dir(),
        home.join(".codex").is_dir(),
        opencode.is_dir(),
        cursor,
        antigravity,
    ]
}

/// Primeira execução: liga só os agentes encontrados (nenhum é obrigatório). Se não achar nenhum, mantém todos.
fn apply_detected(c: &mut Config, found: [bool; 5]) {
    if found.iter().any(|f| *f) {
        c.claude.enabled = found[0];
        c.codex.enabled = found[1];
        c.opencode.enabled = found[2];
        c.cursor.enabled = found[3];
        c.antigravity.enabled = found[4];
    }
}

/// Carrega a config; cria o arquivo com padrões se não existir. Se ele existir e não puder ser
/// lido, usa os padrões sem tocar no arquivo e devolve o motivo.
fn load_config(file: &ConfigFile) -> (Config, Option<String>) {
    let loaded = file.load();
    if let Ok(Some(c)) = loaded {
        return (c, None);
    }
    let mut c = Config::default();
    apply_detected(&mut c, detect_installed());
    let problem = match loaded {
        Ok(None) => file.save(&c).err().map(|e| e.to_string()),
        Ok(Some(_)) => None,
        Err(e) => Some(e),
    };
    (c, problem)
}

/// Provedores ativos. Novos provedores entram aqui.
fn update_backoff(backoff: &mut Duration, failed_transiently: bool) {
    if failed_transiently {
        *backoff = if backoff.is_zero() {
            Duration::from_secs(30)
        } else {
            (*backoff * 2).min(Duration::from_secs(15 * 60))
        };
    } else {
        *backoff = Duration::ZERO;
    }
}

fn is_transient_fetch_error(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    [
        "http 408",
        "http 425",
        "http 429",
        "http 5",
        "sem conexão",
        "timed out",
        "timeout",
        "conexão recusada",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

struct WorkerGuard(Arc<std::sync::atomic::AtomicBool>);

impl Drop for WorkerGuard {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}

fn providers() -> Vec<Arc<dyn Provider>> {
    vec![
        Arc::new(lq_providers::claude::Claude::new(lq_activity::data_dir())),
        Arc::new(lq_providers::codex::Codex),
        Arc::new(lq_providers::opencode::OpenCode::new()),
        Arc::new(lq_providers::cursor::Cursor::new(lq_activity::data_dir())),
        Arc::new(lq_providers::antigravity::Antigravity::new(
            lq_activity::data_dir(),
        )),
    ]
}

/// Login do Claude feito pelo próprio widget (OAuth + PKCE), sem precisar do CLI.
struct ClaudeAccount;

impl lq_ui::Account for ClaudeAccount {
    fn logged_in(&self) -> bool {
        lq_providers::claude_auth::logged_in()
    }
    fn login_url(&self, full_scope: bool) -> Result<String, String> {
        lq_providers::claude_auth::begin(full_scope)
    }
    fn complete(&self, pasted: &str) -> Result<(), String> {
        lq_providers::claude_auth::complete(pasted, now_secs() * 1000)
    }
    fn logout(&self) {
        lq_providers::claude_auth::logout()
    }
    fn cursor_connected(&self) -> bool {
        lq_providers::cursor_auth::connected()
    }
    fn cursor_set_cookie(&self, pasted: &str) -> Result<(), String> {
        lq_providers::cursor_auth::save(pasted)
    }
    fn cursor_clear(&self) {
        lq_providers::cursor_auth::clear()
    }
    fn cursor_looks_like_cookie(&self, t: &str) -> bool {
        lq_providers::cursor_auth::looks_like_session(t)
    }
}

/// Modos de linha de comando usados pelo Claude Code (hooks/statusLine) e pela instalação.
/// Retorna true se tratou um modo (e o app não deve abrir a UI).
fn cli(args: &[String]) -> bool {
    #[cfg(windows)]
    if setup::run(args) {
        return true;
    }
    // Entrada dos hooks limitada a 4 MiB: um programa que alimente o hook sem parar não pode esgotar a memória.
    let read_stdin = || {
        let mut s = String::new();
        let _ = std::io::stdin().take(4 << 20).read_to_string(&mut s);
        s
    };
    match args.first().map(String::as_str) {
        Some("--hook") => {
            let stdin = read_stdin();
            if args.get(1).map(String::as_str) == Some("antigravity") {
                let _ = lq_activity::handle_antigravity_hook(
                    &lq_activity::data_dir(),
                    &stdin,
                    now_secs(),
                );
                print!("{{}}");
            } else if args.get(1).map(String::as_str) == Some("cursor") {
                // O Cursor lê a resposta do hook no stdout.
                if let Ok(reply) =
                    lq_activity::handle_cursor_hook(&lq_activity::data_dir(), &stdin, now_secs())
                {
                    print!("{reply}");
                }
            } else {
                let _ =
                    lq_activity::handle_claude_hook(&lq_activity::data_dir(), &stdin, now_secs());
            }
            true
        }
        Some("--antigravity-usage") => {
            match lq_providers::antigravity::Antigravity::new(lq_activity::data_dir()).fetch() {
                Ok(u) => println!("{:?}", u.meters),
                Err(e) => println!("{e}"),
            }
            true
        }
        Some("--cursor-usage") => {
            println!("{}", lq_providers::cursor::diagnose());
            true
        }
        Some("--statusline") => {
            if let Ok(line) = lq_providers::claude::write_snapshot(
                &lq_activity::data_dir(),
                &read_stdin(),
                now_secs(),
            ) {
                println!("{line}");
            }
            true
        }
        #[cfg(windows)]
        Some("--unregister") => {
            win::unregister_toast_identity();
            eprintln!("atalho e registro das notificações removidos");
            true
        }
        Some(a @ ("--install-claude" | "--uninstall-claude")) => {
            let r = if a == "--install-claude" {
                install::install()
            } else {
                install::uninstall()
            };
            match r {
                Ok(log) => log.iter().for_each(|l| eprintln!("{l}")),
                Err(e) => eprintln!("erro: {e}"),
            }
            true
        }
        _ => false,
    }
}

/// Modo `--demo`: dados fictícios e config temporária (nada do usuário). Serve para gerar as imagens da documentação.
mod demo {
    use lq_core::model::{AgentDetail, AgentState, ChatInfo, Meter, MeterKind, ProviderId, Usage};
    use lq_ui::view::ProviderRow;

    fn meter(kind: MeterKind, used_pct: f32, resets_in: i64, now: i64) -> Meter {
        Meter {
            kind,
            used_pct,
            resets_at: Some(now + resets_in),
            estimated: false,
        }
    }

    fn chat(
        id: &str,
        project: Option<&str>,
        title: &str,
        state: AgentState,
        prompt: &str,
        tool: Option<(&str, &str)>,
        now: i64,
    ) -> ChatInfo {
        ChatInfo {
            id: id.into(),
            project: project.map(str::to_string),
            title: title.into(),
            state,
            detail: AgentDetail {
                project: project.map(str::to_string),
                prompt: Some(prompt.into()),
                tool: tool.map(|t| t.0.into()),
                target: tool.map(|t| t.1.into()),
                tool_ts: Some(now - 4),
                since: Some(now - 95),
                updated: Some(now - if state == AgentState::Idle { 600 } else { 2 }),
                ..Default::default()
            },
        }
    }

    /// `free`: planos gratuitos (Codex só com o limite mensal; OpenCode sem limites, só o ícone).
    pub fn rows(now: i64, free: bool) -> Vec<ProviderRow> {
        let claude = Usage {
            provider: ProviderId::Claude,
            meters: vec![
                meter(MeterKind::FiveHour, 63.0, 5400, now),
                meter(MeterKind::Weekly, 41.0, 4 * 86400, now),
            ],
        };
        // Codex com todas as janelas (5 h, semanal e mensal), para mostrar cada formato.
        let codex = Usage {
            provider: ProviderId::Codex,
            meters: if free {
                vec![meter(MeterKind::Monthly, 28.0, 20 * 86400, now)]
            } else {
                vec![
                    meter(MeterKind::FiveHour, 34.0, 2 * 3600, now),
                    meter(MeterKind::Weekly, 18.0, 3 * 86400, now),
                    meter(MeterKind::Monthly, 28.0, 20 * 86400, now),
                ]
            },
        };
        vec![
            ProviderRow {
                id: ProviderId::Claude,
                result: Ok(claude),
                activity: AgentState::Working,
                running: true,
                detail: None,
                chats: vec![
                    chat(
                        "a",
                        Some("meu-app"),
                        "Corrigir o login",
                        AgentState::Working,
                        "faça o login aceitar e-mail e senha",
                        Some(("Edit", "auth.rs")),
                        now,
                    ),
                    chat(
                        "b",
                        Some("meu-app"),
                        "Refatorar o parser",
                        AgentState::Idle,
                        "separe o parser em módulos",
                        Some(("Bash", "cargo test")),
                        now,
                    ),
                    chat(
                        "c",
                        None,
                        "Dúvida sobre lifetimes",
                        AgentState::Idle,
                        "quando usar 'static?",
                        None,
                        now,
                    ),
                ],
            },
            ProviderRow {
                id: ProviderId::Codex,
                result: Ok(codex),
                activity: AgentState::Idle,
                running: true,
                detail: None,
                chats: vec![],
            },
            // OpenCode com login do ChatGPT: consome os mesmos limites de 5 h e semanal.
            ProviderRow {
                id: ProviderId::OpenCode,
                activity: AgentState::Idle,
                running: true,
                detail: None,
                chats: vec![],
                result: Ok(Usage {
                    provider: ProviderId::OpenCode,
                    meters: vec![
                        meter(MeterKind::FiveHour, 22.0, 3 * 3600, now),
                        meter(MeterKind::Weekly, 9.0, 5 * 86400, now),
                    ]
                    .into_iter()
                    .filter(|_| !free)
                    .collect(),
                }),
            },
            // Cursor: só atividade (sem limites); aparece quando ligado na config.
            ProviderRow {
                id: ProviderId::Cursor,
                result: Ok(Usage {
                    provider: ProviderId::Cursor,
                    meters: vec![],
                }),
                activity: AgentState::Working,
                running: true,
                detail: None,
                chats: vec![],
            },
            // Antigravity: duas cotas (Gemini e Claude); aparece quando ligado na config.
            ProviderRow {
                id: ProviderId::Antigravity,
                result: Ok(Usage {
                    provider: ProviderId::Antigravity,
                    meters: vec![
                        meter(MeterKind::Gemini, 35.0, 6 * 86400, now),
                        meter(MeterKind::Claude, 41.0, 6 * 86400, now),
                        meter(MeterKind::Claude5h, 68.0, 4 * 3600, now),
                    ],
                }),
                activity: AgentState::Idle,
                running: true,
                detail: None,
                chats: vec![],
            },
        ]
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if cli(&args) {
        return;
    }
    let demo = args.iter().any(|a| a == "--demo");
    if demo {
        // Config própria na pasta temporária (nunca mexe na do usuário); `--demo` só roda com dados fictícios.
        let path = std::env::temp_dir()
            .join("LineQuotaDemo")
            .join("config.toml");
        let file = ConfigFile::new(path);
        let cfg = file.load().ok().flatten().unwrap_or_default();
        let shared = Shared::new(cfg, file, std::sync::Arc::new(ClaudeAccount));
        *shared.rows.lock().unwrap() = demo::rows(now_secs(), args.iter().any(|a| a == "--free"));
        let (tx, _rx) = mpsc::channel::<()>();
        let _ = win::run(shared, tx);
        return;
    }
    if !win::single_instance() {
        return;
    }

    let file = ConfigFile::new(config_path());
    let (cfg, problem) = load_config(&file);
    let shared = Shared::new(cfg, file, std::sync::Arc::new(ClaudeAccount));
    if let Some(e) = problem {
        shared.toast(Notification::new(
            "⚠ Line Quota: config.toml com problema",
            format!("Usando os padrões; o arquivo não foi alterado. {e}"),
            Severity::Warn,
        ));
    }
    let (tx, rx) = mpsc::channel::<()>();
    type Slot = Option<Result<lq_core::model::Usage, String>>;
    let usage: Arc<Mutex<Vec<Slot>>> = Arc::new(Mutex::new(vec![None; 5]));

    // Thread de rede: busca os limites no intervalo configurado ou sob pedido. Chamadas lentas
    // (até 10–15 s) ficam aqui e nunca seguram a atividade, os alertas nem a UI.
    {
        let (s, usage) = (shared.clone(), usage.clone());
        std::thread::spawn(move || {
            let provs = Arc::new(providers());
            let mut last_fetch: Vec<Option<Instant>> = vec![None; provs.len()];
            let mut backoff: Vec<Duration> = vec![Duration::ZERO; provs.len()];
            let mut was_running = vec![false; provs.len()];
            let mut force_refresh = true;
            loop {
                let cfg = s.config.lock().unwrap().clone();
                let open = lq_activity::procs::running_exes();
                let due: Vec<usize> = provs
                    .iter()
                    .enumerate()
                    .filter_map(|(i, p)| {
                        if p.local_only() || !cfg.provider(p.id()).enabled {
                            was_running[i] = false;
                            last_fetch[i] = None;
                            return None;
                        }
                        let provider_cfg = cfg.provider(p.id());
                        let active = p.activity() != lq_core::model::AgentState::Idle
                            || lq_activity::procs::any_running(&open, &provider_cfg.processes);
                        let just_opened = active && !was_running[i];
                        was_running[i] = active;
                        let cadence = Duration::from_secs(
                            if active {
                                provider_cfg.refresh_active_secs
                            } else {
                                provider_cfg.refresh_idle_secs
                            }
                            .max(30),
                        );
                        let retry_after = cadence.max(backoff[i]);
                        (force_refresh
                            || just_opened
                            || last_fetch[i].is_none_or(|at| at.elapsed() >= retry_after))
                        .then_some(i)
                    })
                    .collect();
                force_refresh = false;
                let fetched = Instant::now();
                let (done_tx, done_rx) = mpsc::channel();
                let mut expected = 0;
                let workers: Vec<_> = (0..provs.len())
                    .map(|_| Arc::new(std::sync::atomic::AtomicBool::new(false)))
                    .collect();
                // No máximo um conjunto por provedor: consultas lentas não acumulam workers em ciclos seguintes.
                // Paraleliza serviços remotos para que um timeout externo não atrase o servidor local do Antigravity.
                let thread_provs = provs.clone();
                for i in due {
                    let worker = workers[i].clone();
                    if worker.swap(true, std::sync::atomic::Ordering::AcqRel) {
                        continue;
                    }
                    expected += 1;
                    let thread_provs = thread_provs.clone();
                    let usage = usage.clone();
                    let done_tx = done_tx.clone();
                    let worker_thread = worker.clone();
                    let result = std::thread::Builder::new()
                        .name(format!("lq-fetch-{}", i))
                        .spawn(move || {
                            let p = &thread_provs[i];
                            let _worker_guard = WorkerGuard(worker_thread);
                            let result = p.fetch();
                            let failed_transiently =
                                matches!(&result, Err(error) if is_transient_fetch_error(error));
                            let target = match &result {
                                Err(error) if is_transient_fetch_error(error) => None,
                                _ => Some(result),
                            };
                            if let Some(result) = target {
                                usage.lock().unwrap()[i] = Some(result);
                            }
                            let _ = done_tx.send((i, failed_transiently));
                        });
                    if result.is_ok() {
                        last_fetch[i] = Some(fetched);
                    } else {
                        expected -= 1;
                        worker.store(false, std::sync::atomic::Ordering::Release);
                    }
                }
                drop(done_tx);
                let mut completed = 0;
                let next = provs
                    .iter()
                    .enumerate()
                    .filter_map(|(i, p)| {
                        if p.local_only() || !cfg.provider(p.id()).enabled {
                            return None;
                        }
                        let pc = cfg.provider(p.id());
                        Some(Duration::from_secs(
                            if was_running[i] {
                                pc.refresh_active_secs
                            } else {
                                pc.refresh_idle_secs
                            }
                            .max(30),
                        ))
                    })
                    .min()
                    .unwrap_or(Duration::from_secs(300));
                let wait = next.saturating_sub(fetched.elapsed());
                // Coleta resultados individuais sem aguardar o provedor mais lento para atualizar a UI.
                while let Ok((i, failed_transiently)) = done_rx.try_recv() {
                    completed += 1;
                    update_backoff(&mut backoff[i], failed_transiently);
                    s.notify();
                }
                // Espera até o próximo provedor vencer, uma consulta terminar ou chegar um pedido manual.
                let deadline = Instant::now() + wait;
                let mut force_requested = false;
                while completed < expected {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        break;
                    }
                    match done_rx.recv_timeout(remaining.min(Duration::from_millis(200))) {
                        Ok((i, failed_transiently)) => {
                            completed += 1;
                            update_backoff(&mut backoff[i], failed_transiently);
                            s.notify();
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => match rx.try_recv() {
                            Ok(()) => {
                                force_requested = true;
                                break;
                            }
                            Err(mpsc::TryRecvError::Disconnected) => return,
                            Err(mpsc::TryRecvError::Empty) => {}
                        },
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
                // Espera até o próximo provedor vencer ou até um pedido de atualização (debounce mínimo de 5 s).
                match if force_requested {
                    Ok(())
                } else {
                    rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                } {
                    Ok(()) => {
                        while rx.try_recv().is_ok() {}
                        if fetched.elapsed() < Duration::from_secs(5) {
                            std::thread::sleep(Duration::from_secs(5) - fetched.elapsed());
                        }
                        while rx.try_recv().is_ok() {}
                        force_refresh = true;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });
    }

    // Thread local (tick de 2 s): só leitura de arquivos/processos; provedores desligados não são consultados.
    let s = shared.clone();
    let refresh_tx = tx.clone();
    std::thread::spawn(move || {
        let provs = providers();
        let mut notifier = Notifier::default();
        let mut was_running_ids = Vec::new();
        loop {
            let cfg = s.config.lock().unwrap().clone();
            let open = lq_activity::procs::running_exes();
            for (i, p) in provs
                .iter()
                .enumerate()
                .filter(|(_, p)| p.local_only() && cfg.provider(p.id()).enabled)
            {
                let r = p.fetch();
                usage.lock().unwrap()[i] = Some(r);
            }
            // Programas abertos (modo automático): processo em execução ou atividade registrada.
            let mut running_ids = Vec::new();
            for p in &provs {
                let pc = cfg.provider(p.id());
                if pc.enabled
                    && (p.activity() != lq_core::model::AgentState::Idle
                        || lq_activity::procs::any_running(&open, &pc.processes))
                {
                    running_ids.push(p.id());
                }
            }
            if running_ids.iter().any(|id| !was_running_ids.contains(id)) {
                let _ = refresh_tx.send(());
            }
            was_running_ids = running_ids;
            let snapshot: Vec<Slot> = usage.lock().unwrap().clone();
            let rows: Vec<ProviderRow> = provs
                .iter()
                .zip(&snapshot)
                .map(|(p, u)| {
                    let result = u.clone().unwrap_or_else(|| Err("carregando".into()));
                    if !cfg.provider(p.id()).enabled {
                        return ProviderRow {
                            id: p.id(),
                            result,
                            activity: lq_core::model::AgentState::Idle,
                            running: false,
                            detail: None,
                            chats: Vec::new(),
                        };
                    }
                    let activity = p.activity();
                    let running = activity != lq_core::model::AgentState::Idle
                        || lq_activity::procs::any_running(&open, &cfg.provider(p.id()).processes);
                    ProviderRow {
                        id: p.id(),
                        result,
                        activity,
                        running,
                        detail: p.detail(),
                        chats: p.chats(),
                    }
                })
                .collect();
            // Alertas: limiares, renovação, tarefa concluída e pedido de resposta.
            let snaps: Vec<Snap> = rows
                .iter()
                .filter(|r| cfg.provider(r.id).enabled)
                .map(|r| Snap {
                    id: r.id,
                    usage: r.result.as_ref().ok().cloned(),
                    activity: r.activity,
                })
                .collect();
            for n in notifier.update(&snaps, &cfg.alerts, now_secs()) {
                s.toast(n);
            }
            let changed = *s.rows.lock().unwrap() != rows;
            if changed {
                *s.rows.lock().unwrap() = rows;
                s.notify();
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });

    let _ = win::run(shared, tx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transient_remote_errors_keep_the_last_successful_usage() {
        let mut backoff = Duration::ZERO;
        update_backoff(&mut backoff, true);
        assert_eq!(backoff, Duration::from_secs(30));
        update_backoff(&mut backoff, true);
        assert_eq!(backoff, Duration::from_secs(60));
        update_backoff(&mut backoff, false);
        assert_eq!(backoff, Duration::ZERO);
        for error in [
            "HTTP 429",
            "HTTP 503 indisponível",
            "sem conexão",
            "request timed out",
        ] {
            assert!(is_transient_fetch_error(error), "{error}");
        }
        assert!(!is_transient_fetch_error(
            "Claude sem dados de limite (requer plano Pro/Max)"
        ));
        assert!(!is_transient_fetch_error("HTTP 401"));
    }

    #[test]
    fn first_run_enables_only_what_is_installed() {
        let mut c = Config::default();
        apply_detected(&mut c, [false, true, false, false, false]);
        assert_eq!(
            (
                c.claude.enabled,
                c.codex.enabled,
                c.opencode.enabled,
                c.cursor.enabled,
                c.antigravity.enabled
            ),
            (false, true, false, false, false)
        );
        let mut c = Config::default();
        apply_detected(&mut c, [false, false, false, false, false]); // nada encontrado: não deixa o widget vazio
        assert!(
            c.claude.enabled
                && c.codex.enabled
                && c.opencode.enabled
                && !c.cursor.enabled
                && !c.antigravity.enabled
        ); // Cursor e Antigravity só ligam se forem encontrados
    }
}
