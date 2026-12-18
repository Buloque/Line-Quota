use lq_core::model::{AgentDetail, AgentState, Meter, MeterKind, ProviderId, Usage};
use lq_core::provider::Provider;
use lq_core::time::now_secs;
use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;
use url::{Host, Url};

const DEFAULT_BASE: &str = "https://chatgpt.com/backend-api";

pub struct Codex;

fn codex_home() -> PathBuf {
    if let Ok(h) = std::env::var("CODEX_HOME") {
        return PathBuf::from(h);
    }
    PathBuf::from(
        std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_default(),
    )
    .join(".codex")
}

/// O token vai nesse endereço: HTTPS para qualquer host, ou http só para a própria máquina (localhost ou IP de
/// loopback); sem usuário, senha, query nem fragmento. Devolve a URL normalizada pelo mesmo parser do ureq, para o
/// endereço requisitado ser exatamente o validado.
fn safe_base(u: &str) -> Option<String> {
    // O parser descartaria ou reinterpretaria estes caracteres (e aceita `https:host`): recusa antes.
    if u.contains(|c: char| c == '\\' || c.is_whitespace() || c.is_control()) {
        return None;
    }
    let (scheme, rest) = u.split_once("://")?;
    let url = Url::parse(u).ok()?;
    if !scheme.eq_ignore_ascii_case(url.scheme()) || rest.starts_with('/') {
        return None;
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let ok = match (url.scheme(), url.host()?) {
        ("https", _) => true,
        ("http", Host::Domain(d)) => d == "localhost",
        ("http", Host::Ipv4(ip)) => ip.is_loopback(),
        ("http", Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    ok.then(|| url.as_str().trim_end_matches('/').to_string())
}

/// Lê `chatgpt_base_url` do config.toml (linha simples `chave = "valor"`, com ou sem comentário no fim).
fn base_url(config_toml: &str) -> String {
    for line in config_toml.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("chatgpt_base_url") {
            if let Some(v) = rest.trim_start().strip_prefix('=') {
                let v = v.trim();
                // Entre aspas, o valor termina na aspa que fecha; depois dela só cabe um comentário.
                let quote = ["\"\"\"", "'''", "\"", "'"]
                    .into_iter()
                    .find(|q| v.starts_with(q));
                let v = match quote {
                    Some(q) => match v[q.len()..].split_once(q) {
                        Some((s, after))
                            if matches!(after.trim_start().chars().next(), None | Some('#')) =>
                        {
                            s
                        }
                        _ => continue,
                    },
                    None => v,
                };
                // Qualquer endereço não aceito é ignorado.
                if let Some(base) = safe_base(v) {
                    return base;
                }
            }
        }
    }
    DEFAULT_BASE.to_string()
}

/// Retorna (access_token, account_id) do auth.json. Os tokens nunca são logados.
fn parse_auth(json: &str) -> Result<(String, Option<String>), String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("auth.json inválido: {e}"))?;
    let t = &v["tokens"];
    let access = t["access_token"]
        .as_str()
        .ok_or("sem access_token (rode `codex login`)")?;
    Ok((
        access.to_string(),
        t["account_id"].as_str().map(str::to_string),
    ))
}

/// Tipo da janela pela duração; sem duração, pelo tempo até renovar (>8 dias só cabe num limite mensal).
fn window_kind(w: &Value, fallback: MeterKind, now: i64) -> MeterKind {
    match w["limit_window_seconds"].as_i64() {
        Some(s) if s <= 6 * 3600 => MeterKind::FiveHour,
        Some(s) if s >= 25 * 86400 => MeterKind::Monthly,
        Some(s) if s >= 5 * 86400 => MeterKind::Weekly,
        Some(_) => fallback,
        None => {
            let until = w["reset_after_seconds"]
                .as_i64()
                .or_else(|| w["reset_at"].as_i64().map(|r| r - now));
            if until.is_some_and(|u| u > 8 * 86400) {
                MeterKind::Monthly
            } else {
                fallback
            }
        }
    }
}

fn window(w: &Value, fallback: MeterKind) -> Option<Meter> {
    let used = w["used_percent"].as_f64()? as f32;
    let now = now_secs();
    let resets_at = w["reset_at"]
        .as_i64()
        .or_else(|| Some(now + w["reset_after_seconds"].as_i64()?));
    Some(Meter {
        kind: window_kind(w, fallback, now),
        used_pct: used.clamp(0.0, 100.0),
        resets_at,
        estimated: false,
    })
}

pub fn parse_usage(json: &str) -> Result<Usage, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("resposta inválida: {e}"))?;
    let rl = &v["rate_limit"];
    let mut meters = Vec::new();
    if let Some(m) = window(&rl["primary_window"], MeterKind::FiveHour) {
        meters.push(m);
    }
    if let Some(m) = window(&rl["secondary_window"], MeterKind::Weekly) {
        meters.push(m);
    }
    if meters.is_empty() {
        return Err("resposta sem janelas de limite".into());
    }
    // Plano gratuito: só existe o limite mensal, mesmo que a janela única venha como "secundária"/sem duração.
    if v["plan_type"].as_str() == Some("free")
        && meters.len() == 1
        && meters[0].kind == MeterKind::Weekly
    {
        meters[0].kind = MeterKind::Monthly;
    }
    Ok(Usage {
        provider: ProviderId::Codex,
        meters,
    })
}

impl Provider for Codex {
    fn id(&self) -> ProviderId {
        ProviderId::Codex
    }

    fn activity(&self) -> AgentState {
        if self.working() {
            AgentState::Working
        } else {
            AgentState::Idle
        }
    }

    fn detail(&self) -> Option<AgentDetail> {
        let (p, age) = session_age()?;
        if age > 6 * 3600 {
            return None;
        }
        let (head, tail) = read_ends(&p)?;
        Some(detail_from_lines(&head, &tail, now_secs() - age as i64))
    }

    fn local_only(&self) -> bool {
        false
    }

    fn chats(&self) -> Vec<lq_core::model::ChatInfo> {
        chats()
    }

    fn fetch(&self) -> Result<Usage, String> {
        cached_fetch()
    }
}

/// A mesma chamada serve Codex e OpenCode (e cliques repetidos em "atualizar"): reaproveita por alguns segundos.
fn cached_fetch() -> Result<Usage, String> {
    static SLOT: std::sync::Mutex<Option<(std::time::Instant, Result<Usage, String>)>> =
        std::sync::Mutex::new(None);
    let mut s = SLOT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, r)) = s.as_ref() {
        if at.elapsed() < Duration::from_secs(if r.is_ok() { 20 } else { 10 }) {
            return r.clone();
        }
    }
    let r = fetch_uncached();
    *s = Some((std::time::Instant::now(), r.clone()));
    r
}

fn fetch_uncached() -> Result<Usage, String> {
    {
        let home = codex_home();
        let auth = std::fs::read_to_string(home.join("auth.json"))
            .map_err(|_| "Codex não logado (auth.json ausente)".to_string())?;
        let (token, account) = parse_auth(&auth)?;
        let base = base_url(&std::fs::read_to_string(home.join("config.toml")).unwrap_or_default());
        let body = request(&base, &token, account.as_deref())?;
        parse_usage(&body)
    }
}

/// GET do uso. Sem seguir redirecionamentos: o ureq repassaria o ChatGPT-Account-Id até para outro host.
fn request(base: &str, token: &str, account: Option<&str>) -> Result<String, String> {
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(10))
        .build();
    let mut req = agent
        .get(&format!("{base}/wham/usage"))
        .set("Authorization", &format!("Bearer {token}"))
        .set("User-Agent", "line-quota");
    if let Some(a) = account {
        req = req.set("ChatGPT-Account-Id", a);
    }
    let resp = req.call().map_err(|e| match e {
        ureq::Error::Status(c, _) => format!("HTTP {c}"),
        ureq::Error::Transport(_) => "sem conexão".to_string(),
    })?;
    // Com redirects(0), o ureq devolve o 3xx como Ok.
    if resp.status() >= 300 {
        return Err(format!("HTTP {}", resp.status()));
    }
    resp.into_string().map_err(|e| e.to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::net::TcpListener;

    /// Servidor local de uma resposta só: devolve o endereço e, ao final, o pedido recebido.
    pub(crate) fn serve(
        status: &str,
        headers: &str,
        body: &str,
    ) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{BufRead, BufReader, Write};
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let resp = format!(
            "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let t = std::thread::spawn(move || {
            let mut s = l.accept().unwrap().0;
            let (mut r, mut got) = (BufReader::new(s.try_clone().unwrap()), String::new());
            while r.read_line(&mut got).unwrap() > 2 {}
            s.write_all(resp.as_bytes()).unwrap();
            got
        });
        (base, t)
    }

    /// Destino de um redirecionamento, que não pode receber conexão nenhuma.
    pub(crate) fn untouched() -> (TcpListener, String) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let url = format!("http://{}/outro", l.local_addr().unwrap());
        (l, url)
    }

    #[test]
    fn usage_request_does_not_follow_redirects() {
        for status in [
            "301 Moved Permanently",
            "302 Found",
            "303 See Other",
            "307 Temporary Redirect",
            "308 Permanent Redirect",
        ] {
            let (target, url) = untouched();
            let (base, t) = serve(status, &format!("Location: {url}\r\n"), "");
            assert_eq!(
                request(&base, "token-falso", Some("conta-falsa")),
                Err(format!("HTTP {}", &status[..3]))
            );
            assert!(t.join().unwrap().starts_with("GET /wham/usage "));
            assert!(
                target.accept().is_err(),
                "seguiu o redirecionamento ({status})"
            );
        }
    }

    #[test]
    fn usage_request_goes_to_the_validated_address() {
        let (base, t) = serve("200 OK", "", "corpo");
        let local = format!("{base}/api");
        let base = base_url(&format!("chatgpt_base_url = \"{local}/\" # proxy local\n"));
        assert_eq!(base, local); // antes do pedido: se a leitura falhar, o teste não sai da máquina
        assert_eq!(
            request(&base, "token-falso", Some("conta-falsa")).as_deref(),
            Ok("corpo")
        );
        let got = t.join().unwrap().to_ascii_lowercase();
        assert!(got.starts_with("get /api/wham/usage "), "{got}");
        assert!(
            got.contains("authorization: bearer token-falso")
                && got.contains("chatgpt-account-id: conta-falsa")
        );
        let (base, t) = serve("401 Unauthorized", "", "");
        assert_eq!(
            request(&base, "token-falso", None),
            Err("HTTP 401".to_string())
        );
        t.join().unwrap();
    }

    #[test]
    fn parses_both_windows() {
        let j = r#"{"plan_type":"plus","rate_limit":{
            "primary_window":{"used_percent":42.5,"limit_window_seconds":18000,"reset_at":1000},
            "secondary_window":{"used_percent":10,"limit_window_seconds":604800,"reset_after_seconds":3600}}}"#;
        let u = parse_usage(j).unwrap();
        assert_eq!(u.meter(MeterKind::FiveHour).unwrap().used_pct, 42.5);
        assert_eq!(u.meter(MeterKind::FiveHour).unwrap().resets_at, Some(1000));
        assert!(u.meter(MeterKind::Weekly).unwrap().resets_at.unwrap() > 1000);
    }

    #[test]
    fn free_plan_monthly_window() {
        // Duração de ~30 dias: limite mensal, não semanal.
        let j = r#"{"plan_type":"free","rate_limit":{"primary_window":{"used_percent":12,"limit_window_seconds":2592000,"reset_after_seconds":100}}}"#;
        let u = parse_usage(j).unwrap();
        assert_eq!(u.meters.len(), 1);
        assert_eq!(u.meter(MeterKind::Monthly).unwrap().used_pct, 12.0);
        assert!(u.meter(MeterKind::Weekly).is_none() && u.meter(MeterKind::FiveHour).is_none());
        // Sem duração, renova em 20 dias: também mensal.
        let j =
            r#"{"rate_limit":{"primary_window":{"used_percent":5,"reset_after_seconds":1728000}}}"#;
        assert!(parse_usage(j).unwrap().meter(MeterKind::Monthly).is_some());
        // Plano gratuito com janela única e duração desconhecida (perto do reset): mensal.
        let j = r#"{"plan_type":"free","rate_limit":{"secondary_window":{"used_percent":5,"reset_after_seconds":3600}}}"#;
        assert!(parse_usage(j).unwrap().meter(MeterKind::Monthly).is_some());
        // Plano pago continua 5h + semanal.
        let j = r#"{"plan_type":"plus","rate_limit":{"primary_window":{"used_percent":1,"limit_window_seconds":18000},"secondary_window":{"used_percent":2,"limit_window_seconds":604800}}}"#;
        let u = parse_usage(j).unwrap();
        assert!(u.meter(MeterKind::Weekly).is_some() && u.meter(MeterKind::Monthly).is_none());
    }

    #[test]
    fn missing_windows_is_error() {
        assert!(parse_usage(r#"{"rate_limit":{}}"#).is_err());
    }

    #[test]
    fn base_url_override() {
        assert_eq!(
            base_url("chatgpt_base_url = \"https://x.example/y/\"\n"),
            "https://x.example/y"
        );
        assert_eq!(
            base_url("chatgpt_base_url = \"http://localhost:8080/y\"\n"),
            "http://localhost:8080/y"
        );
        // o token não pode ir para http remoto, esquemas estranhos nem URL com usuário@host
        for bad in [
            "http://evil.example/x",
            "ftp://x",
            "https://user@evil.example/",
            "https://",
            "evil.example",
        ] {
            assert_eq!(
                base_url(&format!("chatgpt_base_url = \"{bad}\"\n")),
                DEFAULT_BASE,
                "{bad}"
            );
        }
        assert_eq!(base_url("model=\"a\""), DEFAULT_BASE);
    }

    #[test]
    fn base_url_with_inline_comment() {
        for line in [
            "chatgpt_base_url = \"https://x.example/y\" # proxy",
            "chatgpt_base_url='https://x.example/y/'# proxy \"x\"",
            "chatgpt_base_url = \"\"\"https://x.example/y\"\"\"",
            "chatgpt_base_url = '''https://x.example/y''' # proxy",
        ] {
            assert_eq!(base_url(line), "https://x.example/y", "{line}");
        }
        // lixo depois das aspas, aspas sem fechar e `#` dentro do valor (fragmento) continuam recusados
        for bad in [
            "\"https://x.example\" lixo",
            "\"https://x.example",
            "\"https://x.example/#a\"",
        ] {
            assert_eq!(
                base_url(&format!("chatgpt_base_url = {bad}")),
                DEFAULT_BASE,
                "{bad}"
            );
        }
    }

    #[test]
    fn safe_base_accepts_https_and_local_http() {
        for (u, normal) in [
            ("https://x.example", "https://x.example"),
            ("HTTPS://X.Example/Api/", "https://x.example/Api"),
            ("https://0.0.0.0:8443/a", "https://0.0.0.0:8443/a"),
            ("https://[2001:db8::1]/a", "https://[2001:db8::1]/a"),
            ("http://localhost/a", "http://localhost/a"),
            ("HTTP://LOCALHOST:8080", "http://localhost:8080"),
            ("http://127.0.0.1:1234/a", "http://127.0.0.1:1234/a"),
            ("http://127.0.0.2", "http://127.0.0.2"),
            ("http://[::1]/api", "http://[::1]/api"),
            ("http://[0:0:0:0:0:0:0:1]:80", "http://[::1]"),
            // formas alternativas do IP: o que se requisita é a forma normalizada
            ("http://127.1/a", "http://127.0.0.1/a"),
        ] {
            assert_eq!(safe_base(u).as_deref(), Some(normal), "{u}");
        }
    }

    #[test]
    fn safe_base_rejects_everything_else() {
        for u in [
            "",
            "x.example",
            "ftp://x.example",
            "file:///c:/x",
            "https://",
            "https:///x.example",
            "https:x.example",
            "https:/x.example",
            "https:x://x.example",
            "https://x.example:99999",
            "https://x.example:abc",
            "http://evil.example",
            "http://localhost.evil.example",
            "http://localhost.",
            "http://127.0.0.1.evil.example",
            "http://0.0.0.0",
            "http://192.168.0.1",
            "http://[::2]",
            "http://[::ffff:127.0.0.1]",
            "https://user@evil.example",
            "https://:senha@evil.example",
            "https://user:senha@evil.example",
            "http://localhost@evil.example",
            "http://localhost:1@evil.example",
            "http://user@localhost",
            "https://x.example/?a=1",
            "https://x.example?",
            "https://x.example/#a",
            "https://x.example#",
            "https://\\/user:senha@evil.example",
            "https:\\\\evil.example",
            "http://localhost\\@evil.example",
            "https://x.example\\a",
            "https://x.example/a b",
            " https://x.example",
            "https://x.exam\tple",
            "https://x.example\n",
            "https://x.example/\u{0}",
            "https://x.example/\u{7f}",
            "https://x.example/\u{a0}",
        ] {
            assert_eq!(safe_base(u), None, "{u:?}");
        }
    }

    #[test]
    fn auth_without_token_errors() {
        assert!(parse_auth(r#"{"tokens":{}}"#).is_err());
        assert_eq!(
            parse_auth(r#"{"tokens":{"access_token":"t","account_id":"a"}}"#)
                .unwrap()
                .1
                .as_deref(),
            Some("a")
        );
    }
}

// ---- Atividade / detalhes locais (sessões em ~/.codex/sessions/AAAA/MM/DD/*.jsonl) ----

/// Arquivo de sessão mais recente (desce só pelo ano/mês/dia mais novos).
fn latest_session(root: &std::path::Path) -> Option<(PathBuf, std::time::SystemTime)> {
    fn newest_dir(p: &std::path::Path) -> Option<PathBuf> {
        std::fs::read_dir(p)
            .ok()?
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| e.path())
            .max()
    }
    let day = newest_dir(&newest_dir(&newest_dir(root)?)?)?;
    std::fs::read_dir(day)
        .ok()?
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|e| Some((e.path(), e.metadata().ok()?.modified().ok()?)))
        .max_by_key(|(_, m)| *m)
}

fn clip(s: &str, n: usize) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= n {
        one
    } else {
        format!("{}…", one.chars().take(n).collect::<String>())
    }
}

/// Extrai o detalhe de um trecho de JSONL (primeira linha = meta; resto = eventos recentes).
pub fn detail_from_lines(head: &str, tail: &str, updated: i64) -> lq_core::model::AgentDetail {
    let mut d = lq_core::model::AgentDetail {
        updated: Some(updated),
        ..Default::default()
    };
    if let Ok(v) = serde_json::from_str::<Value>(head) {
        if let Some(cwd) = v["payload"]["cwd"].as_str() {
            d.project = lq_core::model::project_from_dir(cwd);
        }
    }
    for line in tail.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let p = &v["payload"];
        match (v["type"].as_str(), p["type"].as_str()) {
            (Some("event_msg"), Some("user_message")) => {
                if let Some(m) = p["message"].as_str() {
                    d.prompt = Some(clip(m, 140));
                }
                d.tool = None;
                d.target = None;
            }
            (Some("response_item"), Some("function_call"))
            | (Some("response_item"), Some("custom_tool_call")) => {
                d.tool = p["name"].as_str().map(str::to_string);
                let args = p["arguments"]
                    .as_str()
                    .or_else(|| p["input"].as_str())
                    .unwrap_or("");
                d.target = serde_json::from_str::<Value>(args)
                    .ok()
                    .and_then(|a| {
                        a["command"].as_str().map(str::to_string).or_else(|| {
                            a["command"].as_array().map(|c| {
                                c.iter()
                                    .filter_map(Value::as_str)
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            })
                        })
                    })
                    .or_else(|| (!args.is_empty()).then(|| args.to_string()))
                    .map(|t| clip(&t, 60));
            }
            _ => {}
        }
    }
    d
}

fn read_ends(p: &std::path::Path) -> Option<(String, String)> {
    use std::io::{BufRead, Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(p).ok()?;
    let mut head = String::new();
    std::io::BufReader::new(&f).read_line(&mut head).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(96 * 1024)))
        .ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    let tail = String::from_utf8_lossy(&buf).into_owned();
    // descarta a linha cortada no início do trecho
    let tail = if len > 96 * 1024 {
        tail.split_once('\n')
            .map(|x| x.1.to_string())
            .unwrap_or_default()
    } else {
        tail
    };
    Some((head, tail))
}

fn codex_session_working(path: &std::path::Path, age_secs: u64) -> bool {
    // Arquivo recém-alterado é apenas uma heurística; nunca prova sozinho que o turno segue ativo.
    if age_secs > 8 {
        return false;
    }
    let Some((head, tail)) = read_ends(path) else {
        return true;
    };
    if let Some(started) = serde_json::from_str::<Value>(&head)
        .ok()
        .and_then(|v| v["payload"]["timestamp"].as_i64())
    {
        if now_secs().saturating_sub(started) > 30 * 60 {
            return false;
        }
    }
    let recent = tail.lines().rev().find_map(|line| {
        let v = serde_json::from_str::<Value>(line).ok()?;
        match v["type"].as_str() {
            Some("event_msg") if v["payload"]["type"] == "task_complete" => Some(false),
            Some("event_msg") if v["payload"]["type"] == "user_message" => Some(true),
            _ => None,
        }
    });
    recent.unwrap_or(true)
}

fn session_age() -> Option<(PathBuf, u64)> {
    // activity() e detail() chamam isto a cada tick: a varredura de diretórios é reaproveitada por ~1,5 s.
    type Latest = Option<(PathBuf, std::time::SystemTime)>;
    static LATEST: std::sync::Mutex<Option<(std::time::Instant, Latest)>> =
        std::sync::Mutex::new(None);
    let latest = {
        let mut c = LATEST.lock().unwrap_or_else(|e| e.into_inner());
        match c.as_ref() {
            Some((at, v)) if at.elapsed() < Duration::from_millis(1500) => v.clone(),
            _ => {
                let v = latest_session(&codex_home().join("sessions"));
                *c = Some((std::time::Instant::now(), v.clone()));
                v
            }
        }
    };
    let (p, m) = latest?;
    Some((
        p,
        std::time::SystemTime::now()
            .duration_since(m)
            .ok()?
            .as_secs(),
    ))
}

impl Codex {
    fn working(&self) -> bool {
        session_age().is_some_and(|(path, age)| codex_session_working(&path, age))
    }
}

#[cfg(test)]
mod detail_tests {
    use super::*;

    #[test]
    fn activity_ignores_old_files_and_respects_recent_completion_events() {
        let p =
            std::env::temp_dir().join(format!("lq-codex-activity-{}.jsonl", std::process::id()));
        let old = format!(
            r#"{{"type":"session_meta","payload":{{"timestamp":{}}}}}"#,
            now_secs() - 31 * 60
        );
        std::fs::write(&p, old).unwrap();
        assert!(!codex_session_working(&p, 1));
        let events = format!(
            "{{\"type\":\"session_meta\",\"payload\":{{\"timestamp\":{}}}}}\n{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"user_message\"}}}}\n{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"task_complete\"}}}}\n",
            now_secs()
        );
        std::fs::write(&p, events).unwrap();
        assert!(!codex_session_working(&p, 1));
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn parses_prompt_and_tool() {
        let head = r#"{"type":"session_meta","payload":{"cwd":"C:/x/Meu App"}}"#;
        let tail = concat!(
            r#"{"type":"event_msg","payload":{"type":"user_message","message":"corrige   o bug"}}"#,
            "\n",
            r#"{"type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"command\":[\"cargo\",\"test\"]}"}}"#,
            "\n"
        );
        let d = detail_from_lines(head, tail, 5);
        assert_eq!(d.project.as_deref(), Some("Meu App"));
        assert_eq!(d.prompt.as_deref(), Some("corrige o bug"));
        assert_eq!(
            (d.tool.as_deref(), d.target.as_deref()),
            (Some("shell"), Some("cargo test"))
        );
    }
}

// ---- Lista de chats (sessões das últimas 24 h) ----

const CHAT_WINDOW_SECS: u64 = 24 * 3600;
const MAX_CHATS: usize = 20;

/// Sessões recentes: olha os 3 dias mais novos e ordena pela última escrita.
fn recent_sessions(root: &std::path::Path) -> Vec<(PathBuf, u64)> {
    fn sorted_dirs(p: &std::path::Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(p)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        v.sort_by(|a, b| b.cmp(a));
        v
    }
    let mut days = Vec::new();
    'o: for y in sorted_dirs(root) {
        for m in sorted_dirs(&y) {
            for d in sorted_dirs(&m) {
                days.push(d);
                if days.len() >= 3 {
                    break 'o;
                }
            }
        }
    }
    let now = std::time::SystemTime::now();
    let mut out: Vec<(PathBuf, u64)> = days
        .iter()
        .flat_map(|d| std::fs::read_dir(d).ok().into_iter().flatten().flatten())
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|e| {
            let age = now
                .duration_since(e.metadata().ok()?.modified().ok()?)
                .ok()?
                .as_secs();
            (age <= CHAT_WINDOW_SECS).then(|| (e.path(), age))
        })
        .collect();
    out.sort_by_key(|(_, age)| *age);
    out.truncate(MAX_CHATS);
    out
}

/// Primeiro pedido do usuário no trecho (título do chat).
pub fn first_prompt(text: &str) -> Option<String> {
    text.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|v| v["type"] == "event_msg" && v["payload"]["type"] == "user_message")
        .and_then(|v| v["payload"]["message"].as_str().map(|m| clip(m, 48)))
}

fn read_head_text(p: &std::path::Path) -> String {
    use std::io::Read;
    let mut buf = Vec::new();
    if let Ok(f) = std::fs::File::open(p) {
        let _ = f.take(256 * 1024).read_to_end(&mut buf);
    }
    String::from_utf8_lossy(&buf).into_owned()
}

/// Nomes dos chats a partir do `session_index.jsonl` do Codex (id → nome; o último registro vale).
pub fn thread_names(index: &str) -> std::collections::HashMap<String, String> {
    let mut m = std::collections::HashMap::new();
    for l in index.lines() {
        let Ok(v) = serde_json::from_str::<Value>(l) else {
            continue;
        };
        if let (Some(id), Some(n)) = (v["id"].as_str(), v["thread_name"].as_str()) {
            let n = clip(n, 48);
            if !n.is_empty() {
                m.insert(id.to_string(), n);
            }
        }
    }
    m
}

/// O arquivo da sessão se chama `rollout-<data>-<uuid>`; o uuid é o id usado no índice.
fn session_uuid(stem: &str) -> &str {
    if stem.len() >= 36 && stem.is_char_boundary(stem.len() - 36) {
        &stem[stem.len() - 36..]
    } else {
        stem
    }
}

/// Fim do índice de nomes (limitado; os nomes mais recentes ficam no final do arquivo).
fn read_index_tail(home: &std::path::Path) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(home.join("session_index.jsonl")) else {
        return String::new();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let cap = 512 * 1024;
    let _ = f.seek(SeekFrom::Start(len.saturating_sub(cap)));
    let mut buf = Vec::new();
    let _ = f.read_to_end(&mut buf);
    let s = String::from_utf8_lossy(&buf).into_owned();
    if len > cap {
        s.split_once('\n')
            .map(|x| x.1.to_string())
            .unwrap_or_default()
    } else {
        s
    }
}

/// Parte do chat que só muda quando o arquivo da sessão muda (evita reler/parsear ~MB a cada atualização).
#[derive(Clone)]
struct ChatBase {
    detail: lq_core::model::AgentDetail,
    first: Option<String>,
}

fn load_chats() -> Vec<lq_core::model::ChatInfo> {
    /// Por arquivo: tamanho e data na última leitura, para só reler o que mudou.
    type Parsed = std::collections::HashMap<PathBuf, (u64, std::time::SystemTime, ChatBase)>;
    static PARSED: std::sync::Mutex<Option<Parsed>> = std::sync::Mutex::new(None);
    let now = now_secs();
    let names = thread_names(&read_index_tail(&codex_home()));
    let sessions = recent_sessions(&codex_home().join("sessions"));
    let mut cache = PARSED.lock().unwrap_or_else(|e| e.into_inner());
    let map = cache.get_or_insert_with(Default::default);
    map.retain(|p, _| sessions.iter().any(|(s, _)| s == p)); // não cresce: só as sessões recentes
    sessions
        .into_iter()
        .filter_map(|(p, age)| {
            let meta = std::fs::metadata(&p).ok()?;
            let key = (meta.len(), meta.modified().ok()?);
            let base = match map.get(&p) {
                Some((len, m, b)) if (*len, *m) == key => b.clone(),
                _ => {
                    let (head, tail) = read_ends(&p)?;
                    let b = ChatBase {
                        detail: detail_from_lines(&head, &tail, 0),
                        first: first_prompt(&read_head_text(&p)),
                    };
                    map.insert(p.clone(), (key.0, key.1, b.clone()));
                    b
                }
            };
            let mut d = base.detail;
            d.updated = Some(now - age as i64);
            let stem = p.file_stem()?.to_string_lossy().to_string();
            // Nome do chat; sem nome, o primeiro pedido.
            let title = names
                .get(session_uuid(&stem))
                .cloned()
                .or(base.first)
                .or_else(|| d.prompt.clone())
                .unwrap_or_else(|| "Chat".into());
            Some(lq_core::model::ChatInfo {
                id: stem,
                project: d.project.clone(),
                title,
                state: if age <= 8 {
                    AgentState::Working
                } else {
                    AgentState::Idle
                },
                detail: d,
            })
        })
        .collect()
}

static CHAT_CACHE: std::sync::OnceLock<lq_core::model::TtlCache<Vec<lq_core::model::ChatInfo>>> =
    std::sync::OnceLock::new();

pub fn chats() -> Vec<lq_core::model::ChatInfo> {
    CHAT_CACHE
        .get_or_init(|| lq_core::model::TtlCache::new(4))
        .get_or(load_chats)
}

#[cfg(test)]
mod chat_tests {
    use super::*;

    #[test]
    fn chat_name_comes_from_the_session_index() {
        let idx = concat!(
            r#"{"id":"aaaaaaaa-0000-0000-0000-000000000001","thread_name":"Velho"}"#,
            "\n",
            r#"{"id":"aaaaaaaa-0000-0000-0000-000000000001","thread_name":"Corrige   o filtro"}"#,
            "\n",
            "lixo\n"
        );
        let m = thread_names(idx);
        assert_eq!(
            m.get("aaaaaaaa-0000-0000-0000-000000000001")
                .map(String::as_str),
            Some("Corrige o filtro")
        );
        assert_eq!(
            session_uuid("rollout-2026-11-10T11-17-44-aaaaaaaa-0000-0000-0000-000000000001"),
            "aaaaaaaa-0000-0000-0000-000000000001"
        );
        assert_eq!(session_uuid("curto"), "curto");
    }

    #[test]
    fn first_prompt_is_the_title() {
        let t = concat!(
            r#"{"type":"session_meta","payload":{}}"#,
            "\n",
            r#"{"type":"event_msg","payload":{"type":"user_message","message":"  ajusta   o login "}}"#,
            "\n",
            r#"{"type":"event_msg","payload":{"type":"user_message","message":"depois"}}"#
        );
        assert_eq!(first_prompt(t).as_deref(), Some("ajusta o login"));
    }
}
