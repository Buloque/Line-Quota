//! Antigravity (Google). Atividade (trabalhando / ociosa) vem dos hooks oficiais (`~/.gemini/config/hooks.json`,
//! instalados como `line-quota --hook antigravity`). As cotas (Gemini e Claude/modelos abertos) vêm do servidor
//! local do próprio Antigravity: ele publica porta e token em `~/.gemini/antigravity/daemon/hub_*.json`, e o app
//! consulta só `127.0.0.1` (nunca a rede). O token nunca é gravado, registrado nem mostrado.
use lq_core::model::{AgentState, Meter, MeterKind, ProviderId, Usage};
use lq_core::provider::Provider;
use lq_core::time::now_secs;
use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;

/// Sem sinal de `Stop` por tanto tempo, a tarefa é dada como encerrada (o hook pode ter falhado).
const WORKING_STALE_SECS: i64 = 30 * 60;
const SUMMARY_PATH: &str = "/exa.language_server_pb.LanguageServerService/RetrieveUserQuotaSummary";
const STATUS_PATH: &str = "/exa.language_server_pb.LanguageServerService/GetUserStatus";

pub struct Antigravity {
    pub dir: PathBuf,
}

impl Antigravity {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }
}

fn empty() -> Usage {
    Usage {
        provider: ProviderId::Antigravity,
        meters: Vec::new(),
    }
}

/// Interpreta a resposta de `GetUserStatus`: uma cota para os modelos Gemini e outra para os demais (Claude e
/// modelos abertos, que dividem a mesma cota). Em cada grupo vale o modelo mais gasto. Modelos sem cota são ignorados.
pub fn parse_user_status(json: &str) -> Result<Usage, String> {
    let v: Value = serde_json::from_str(json)
        .map_err(|_| "Antigravity: resposta de uso inválida".to_string())?;
    let models = v["userStatus"]["cascadeModelConfigData"]["clientModelConfigs"]
        .as_array()
        .ok_or_else(|| "Antigravity: resposta de uso em formato inesperado".to_string())?;
    let mut groups: [Option<(f32, Option<i64>)>; 2] = [None, None]; // [Gemini, Claude e abertos]
    for m in models {
        let Some(frac) = remaining_fraction(&m["quotaInfo"]) else {
            continue;
        };
        let used = ((1.0 - frac) * 100.0).clamp(0.0, 100.0) as f32;
        let resets = m["quotaInfo"]["resetTime"]
            .as_str()
            .and_then(crate::claude_oauth::iso_to_epoch);
        let i = if m["label"].as_str().is_some_and(|l| l.starts_with("Gemini")) {
            0
        } else {
            1
        };
        match &mut groups[i] {
            Some((u, r)) if *u >= used => {
                if r.is_none() {
                    *r = resets;
                }
            }
            slot => *slot = Some((used, resets)),
        }
    }
    let meters = [
        (MeterKind::Gemini, groups[0]),
        (MeterKind::Claude, groups[1]),
    ]
    .into_iter()
    .filter_map(|(kind, g)| {
        g.map(|(used_pct, resets_at)| Meter {
            kind,
            used_pct,
            resets_at,
            estimated: false,
        })
    })
    .collect();
    Ok(Usage {
        provider: ProviderId::Antigravity,
        meters,
    })
}

/// Fração que resta de uma cota. O servidor omite os campos zerados: sem a fração, mas com a data de renovação, a
/// cota acabou; sem os dois, não há cota.
fn remaining_fraction(quota: &Value) -> Option<f64> {
    match &quota["remainingFraction"] {
        Value::Null => quota["resetTime"].is_string().then_some(0.0),
        v => v.as_f64().filter(|f| f.is_finite()),
    }
}

/// Interpreta `RetrieveUserQuotaSummary` (o que a tela de uso do Antigravity mostra): grupos de modelos (Gemini; Claude
/// e demais), cada um com a janela semanal (`weekly`) e a de 5 horas (`5h`).
pub fn parse_quota_summary(json: &str) -> Result<Usage, String> {
    let v: Value = serde_json::from_str(json)
        .map_err(|_| "Antigravity: resposta de uso inválida".to_string())?;
    let groups = v["response"]["groups"]
        .as_array()
        .ok_or_else(|| "Antigravity: resposta de uso em formato inesperado".to_string())?;
    let mut meters: Vec<Meter> = Vec::new();
    for g in groups {
        let gemini = g["displayName"]
            .as_str()
            .is_some_and(|n| n.starts_with("Gemini"));
        for b in g["buckets"].as_array().into_iter().flatten() {
            let Some(frac) = remaining_fraction(b) else {
                continue;
            };
            let kind = match (gemini, b["window"].as_str().unwrap_or("")) {
                (true, "5h") => MeterKind::Gemini5h,
                (true, _) => MeterKind::Gemini,
                (false, "5h") => MeterKind::Claude5h,
                (false, _) => MeterKind::Claude,
            };
            let used_pct = ((1.0 - frac) * 100.0).clamp(0.0, 100.0) as f32;
            let resets_at = b["resetTime"]
                .as_str()
                .and_then(crate::claude_oauth::iso_to_epoch);
            match meters.iter_mut().find(|m| m.kind == kind) {
                Some(m) => {
                    if used_pct > m.used_pct {
                        m.used_pct = used_pct;
                        m.resets_at = resets_at;
                    }
                }
                None => meters.push(Meter {
                    kind,
                    used_pct,
                    resets_at,
                    estimated: false,
                }),
            }
        }
    }
    Ok(Usage {
        provider: ProviderId::Antigravity,
        meters,
    })
}

/// Lê candidato individual; arquivos removidos, JSON inválido e campos malformados são ignorados.
fn parse_daemon(contents: &str) -> Option<(u16, u32, String)> {
    let v: Value = serde_json::from_str(contents).ok()?;
    let pid = u32::try_from(v["pid"].as_u64()?)
        .ok()
        .filter(|pid| *pid != 0)?;
    let port = u16::try_from(v["httpPort"].as_u64()?)
        .ok()
        .filter(|p| *p >= 1024)?;
    let token = v["csrfToken"]
        .as_str()
        .filter(|t| !t.is_empty() && t.len() < 256)?
        .to_string();
    Some((port, pid, token))
}

/// O servidor local roda no próprio `Antigravity.exe` ou, nas versões atuais, no `language_server*.exe` que vem com
/// ele (`...\antigravity\resources\bin\`). Outros editores têm um executável de mesmo nome: só vale o que está dentro
/// de uma pasta do Antigravity.
#[cfg(any(windows, test))]
fn is_antigravity_exe(path: &std::path::Path) -> bool {
    let Some(name) = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
    else {
        return false;
    };
    name == "antigravity.exe"
        || (name.starts_with("language_server")
            && name.ends_with(".exe")
            && path.ancestors().skip(1).any(|dir| {
                dir.file_name()
                    .is_some_and(|d| d.eq_ignore_ascii_case("antigravity"))
                    || dir.join("Antigravity.exe").is_file()
            }))
}

#[cfg(windows)]
fn daemon_process_matches(pid: u32) -> bool {
    if let Ok(expected) = std::env::var("LINEQUOTA_ANTIGRAVITY_TEST_PID") {
        return expected.parse::<u32>().ok() == Some(pid);
    }
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
    else {
        return false;
    };
    let mut path = [0u16; 32768];
    let mut size = path.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(
            process,
            windows::Win32::System::Threading::PROCESS_NAME_WIN32,
            windows::core::PWSTR(path.as_mut_ptr()),
            &mut size,
        )
    }
    .is_ok();
    let matches = ok
        && is_antigravity_exe(std::path::Path::new(&String::from_utf16_lossy(
            &path[..size as usize],
        )));
    unsafe {
        let _ = windows::Win32::Foundation::CloseHandle(process);
    }
    matches
}

#[cfg(not(windows))]
fn daemon_process_matches(_pid: u32) -> bool {
    false
}

/// Porta HTTP e token do arquivo hub mais recente que pertence a um Antigravity em execução.
fn daemon_info() -> Option<(u16, String)> {
    let dir = std::env::var_os("LINEQUOTA_ANTIGRAVITY_DAEMON_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default())
                .join(".gemini")
                .join("antigravity")
                .join("daemon")
        });
    let mut candidates: Vec<_> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with("hub_") || !name.ends_with(".json") {
                return None;
            }
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((modified, entry.path()))
        })
        .collect();
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.0));
    candidates.into_iter().find_map(|(_, path)| {
        let contents = std::fs::read_to_string(path).ok()?;
        let (port, pid, token) = parse_daemon(&contents)?;
        daemon_process_matches(pid).then_some((port, token))
    })
}

impl Provider for Antigravity {
    fn id(&self) -> ProviderId {
        ProviderId::Antigravity
    }

    /// Antigravity fechado (sem arquivo do servidor ou sem resposta) = sem medidores: fica só o ícone.
    // O erro grande é o `ureq::Error` devolvido pela própria biblioteca; fica só aqui dentro.
    #[allow(clippy::result_large_err)]
    fn fetch(&self) -> Result<Usage, String> {
        let Some((port, token)) = daemon_info() else {
            return Ok(empty());
        };
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout(Duration::from_secs(4))
            .build();
        let post = |path: &str, body: &str| {
            agent
                // Só o endereço local, escrito aqui: a porta vem do arquivo, o servidor nunca.
                .post(&format!("http://127.0.0.1:{port}{path}"))
                .set("Content-Type", "application/json")
                .set("Connect-Protocol-Version", "1")
                .set("X-Codeium-Csrf-Token", &token)
                .send_string(body)
        };
        let read = |r: ureq::Response| {
            r.into_string()
                .map_err(|_| "Antigravity: resposta ilegível".to_string())
        };
        // Preferido: o resumo de cotas (5 h e semanal, como na tela de uso). Versões sem ele caem no status do usuário.
        match post(SUMMARY_PATH, "{}") {
            Ok(r) => return parse_quota_summary(&read(r)?),
            Err(ureq::Error::Transport(_)) => return Ok(empty()), // fechado (arquivo de uma execução antiga)
            Err(ureq::Error::Status(..)) => {}
        }
        match post(
            STATUS_PATH,
            r#"{"metadata":{"ideName":"antigravity","extensionName":"antigravity","locale":"en"}}"#,
        ) {
            Ok(r) => parse_user_status(&read(r)?),
            Err(ureq::Error::Transport(_)) => Ok(empty()),
            Err(ureq::Error::Status(c, _)) => Err(format!("Antigravity: HTTP {c}")),
        }
    }

    fn local_only(&self) -> bool {
        false
    }
    fn activity(&self) -> AgentState {
        lq_activity::aggregate(&self.dir, "antigravity", now_secs(), WORKING_STALE_SECS)
    }
    fn detail(&self) -> Option<lq_core::model::AgentDetail> {
        lq_activity::detail(&self.dir, "antigravity", now_secs())
    }
    fn chats(&self) -> Vec<lq_core::model::ChatInfo> {
        lq_activity::chats(&self.dir, "antigravity", now_secs(), WORKING_STALE_SECS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    static DAEMON_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn daemon_parser_rejects_invalid_fields() {
        assert_eq!(
            parse_daemon(r#"{"pid":4321,"httpPort":12345,"csrfToken":"token"}"#),
            Some((12345, 4321, "token".to_string()))
        );
        for json in [
            "not json",
            r#"{"pid":0,"httpPort":12345,"csrfToken":"token"}"#,
            r#"{"pid":4321,"httpPort":80,"csrfToken":"token"}"#,
            r#"{"pid":4321,"httpPort":70000,"csrfToken":"token"}"#,
            r#"{"pid":4321,"httpPort":12345,"csrfToken":""}"#,
        ] {
            assert!(parse_daemon(json).is_none(), "accepted {json}");
        }
    }

    #[test]
    fn daemon_info_skips_invalid_newest_file() {
        let _guard = DAEMON_TEST_LOCK.lock().unwrap();
        std::env::set_var("LINEQUOTA_ANTIGRAVITY_TEST_PID", "4321");
        let root = std::env::temp_dir().join(format!("lq-daemon-test-{}", std::process::id()));
        let dir = root.join(".gemini/antigravity/daemon");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("LINEQUOTA_ANTIGRAVITY_DAEMON_DIR", &dir);
        let old_path = dir.join("hub_old.json");
        let new_path = dir.join("hub_new.json");
        std::fs::write(
            &old_path,
            r#"{"pid":4321,"httpPort":12345,"csrfToken":"older-token"}"#,
        )
        .unwrap();
        std::fs::write(
            &new_path,
            r#"{"pid":0,"httpPort":4321,"csrfToken":"invalid-new-token"}"#,
        )
        .unwrap();
        let modified = std::time::SystemTime::now();
        std::fs::File::options()
            .write(true)
            .open(&old_path)
            .unwrap()
            .set_modified(modified - std::time::Duration::from_secs(10))
            .unwrap();
        std::fs::File::options()
            .write(true)
            .open(&new_path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let result = daemon_info();
        std::env::remove_var("LINEQUOTA_ANTIGRAVITY_DAEMON_DIR");
        std::env::remove_var("LINEQUOTA_ANTIGRAVITY_TEST_PID");
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(result, Some((12345, "older-token".to_string())));
    }

    #[test]
    fn no_hooks_means_idle() {
        let a = Antigravity::new(std::env::temp_dir().join("lq-antigravity-test-empty"));
        assert_eq!(a.activity(), AgentState::Idle);
        assert!(!a.local_only()); // consulta o servidor local do app
    }

    #[test]
    fn two_quota_groups_from_user_status() {
        let j = r#"{"userStatus":{"email":"x","cascadeModelConfigData":{"clientModelConfigs":[
            {"label":"Gemini 3.8 Flash (High)","quotaInfo":{"remainingFraction":0.9648192,"resetTime":"2026-11-30T18:16:40Z"}},
            {"label":"Gemini 3.8 Flash (Low)","quotaInfo":{"remainingFraction":0.9,"resetTime":"2026-11-30T18:16:40Z"}},
            {"label":"Claude Opus 4.6 (Thinking)","quotaInfo":{"remainingFraction":1,"resetTime":"2026-11-30T18:26:53Z"}},
            {"label":"GPT-OSS 120B (Medium)","quotaInfo":{"remainingFraction":1,"resetTime":"2026-11-30T18:26:53Z"}},
            {"label":"Gemini 4 Carbon","quotaInfo":{}}]}}}"#;
        let u = parse_user_status(j).unwrap();
        assert_eq!(u.meters.len(), 2);
        let g = u.meter(MeterKind::Gemini).unwrap();
        assert!((g.used_pct - 10.0).abs() < 0.01); // o modelo Gemini mais gasto manda
        assert!(g.resets_at.is_some_and(|r| r > 1_700_000_000));
        assert_eq!(u.meter(MeterKind::Claude).unwrap().used_pct, 0.0);
    }

    #[test]
    fn quota_summary_has_gemini_weekly_and_claude_two_windows() {
        let j = r#"{"response":{"groups":[
            {"displayName":"Gemini Models","buckets":[{"bucketId":"gemini-weekly","window":"weekly","remainingFraction":0.9584,"resetTime":"2026-11-30T18:16:40Z"}]},
            {"displayName":"Claude and GPT models","buckets":[
              {"bucketId":"3p-weekly","window":"weekly","remainingFraction":0.8707069,"resetTime":"2026-11-30T18:37:38Z"},
              {"bucketId":"3p-5h","window":"5h","remainingFraction":0.5,"resetTime":"2026-11-23T23:37:38Z"}]}]}}"#;
        let u = parse_quota_summary(j).unwrap();
        assert_eq!(u.meters.len(), 3);
        assert!((u.meter(MeterKind::Gemini).unwrap().used_pct - 4.16).abs() < 0.01);
        assert!((u.meter(MeterKind::Claude).unwrap().used_pct - 12.93).abs() < 0.01);
        assert_eq!(u.meter(MeterKind::Claude5h).unwrap().used_pct, 50.0);
        assert!(parse_quota_summary("{}").is_err() && parse_quota_summary("x").is_err());
    }

    #[test]
    fn gemini_has_its_own_five_hour_window() {
        // Formato do Antigravity 2.42: o Gemini também tem a janela de 5 horas, e a cota zerada vem sem a fração.
        let j = r#"{"response":{"groups":[
            {"displayName":"Gemini Models","buckets":[
              {"bucketId":"gemini-weekly","window":"weekly","remainingFraction":0.25,"resetTime":"2026-12-19T23:09:48Z"},
              {"bucketId":"gemini-5h","window":"5h","resetTime":"2026-12-19T21:10:57Z"}]},
            {"displayName":"Claude and GPT models","buckets":[
              {"bucketId":"3p-weekly","window":"weekly","remainingFraction":0.5,"resetTime":"2026-12-25T11:14:49Z"},
              {"bucketId":"3p-5h","window":"5h","remainingFraction":1},
              {"bucketId":"3p-other","window":"5h"}]}]}}"#;
        let u = parse_quota_summary(j).unwrap();
        assert_eq!(u.meter(MeterKind::Gemini).unwrap().used_pct, 75.0);
        assert_eq!(u.meter(MeterKind::Gemini5h).unwrap().used_pct, 100.0);
        assert_eq!(u.meter(MeterKind::Claude).unwrap().used_pct, 50.0);
        let claude_5h = u.meter(MeterKind::Claude5h).unwrap();
        assert_eq!((claude_5h.used_pct, claude_5h.resets_at), (0.0, None));
    }

    #[test]
    fn local_server_runs_in_antigravity_or_in_its_language_server() {
        let ok = |p: &str| is_antigravity_exe(std::path::Path::new(p));
        assert!(ok(
            "C:/Users/x/AppData/Local/Programs/antigravity/Antigravity.exe"
        ));
        assert!(ok(
            "C:/Users/x/AppData/Local/Programs/Antigravity/resources/bin/language_server.exe"
        ));
        assert!(ok(
            "C:/Apps/antigravity/resources/bin/language_server_windows_x64.exe"
        ));
        assert!(!ok(
            "C:/Users/x/AppData/Local/Programs/Windsurf/resources/bin/language_server.exe"
        ));
        assert!(!ok("C:/Apps/antigravity/resources/bin/outro.exe"));
        assert!(!ok(""));
    }

    #[test]
    fn odd_answers_are_errors_not_panics() {
        assert!(parse_user_status("nao e json").is_err());
        assert!(parse_user_status("{}").is_err());
        assert!(parse_user_status(
            r#"{"userStatus":{"cascadeModelConfigData":{"clientModelConfigs":[]}}}"#
        )
        .unwrap()
        .meters
        .is_empty());
    }
}
