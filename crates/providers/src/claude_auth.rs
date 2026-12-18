//! Login do Claude pelo próprio widget (OAuth + PKCE), sem precisar do `claude` no terminal.
//! Endpoints e client_id são os do Claude Code (não documentados oficialmente).
//! O token é guardado com DPAPI e nunca aparece em logs nem em mensagens de erro.
use crate::pkce::{base64url, challenge, hex, percent_encode, random_bytes};
use crate::secure;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Duration;

const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const AUTHORIZE_URL: &str = "https://claude.ai/oauth/authorize";
const TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
const REDIRECT_URI: &str = "https://platform.claude.com/oauth/code/callback";
/// Mínimo para ler o uso. `FULL` só se o servidor recusar o mínimo (config `account.claude_full_scope`).
const SCOPE_MIN: &str = "user:profile";
const SCOPE_FULL: &str =
    "user:inference user:profile user:file_upload user:mcp_servers user:sessions:claude_code";
const REFRESH_MARGIN_MS: i64 = 120_000;

#[derive(Debug, Clone, PartialEq)]
pub struct Tokens {
    pub access: String,
    pub refresh: String,
    pub expires_at_ms: i64,
}

struct Pending {
    verifier: String,
    state: String,
    attempt: u64,
}

fn store_path() -> PathBuf {
    PathBuf::from(std::env::var("APPDATA").unwrap_or_default())
        .join("LineQuota")
        .join("claude-auth.bin")
}

// ---------- Partes puras ----------

pub fn authorize_url(challenge: &str, state: &str, full_scope: bool) -> String {
    let scope = if full_scope { SCOPE_FULL } else { SCOPE_MIN };
    format!(
        "{AUTHORIZE_URL}?response_type=code&client_id={CLIENT_ID}&redirect_uri={}&scope={}&code_challenge={challenge}&code_challenge_method=S256&state={state}",
        percent_encode(REDIRECT_URI), percent_encode(scope)
    )
}

/// A página mostra `CÓDIGO#STATE`. Retorna (código, state se presente).
pub fn parse_pasted(s: &str) -> Result<(String, Option<String>), String> {
    let s = s.trim();
    let ok = |t: &str| {
        !t.is_empty()
            && t.len() < 512
            && t.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.~%".contains(c))
    };
    let (code, state) = match s.split_once('#') {
        Some((c, st)) => (c, Some(st)),
        None => (s, None),
    };
    if !ok(code) || state.is_some_and(|x| !ok(x)) {
        return Err("O texto copiado não parece um código do Claude (formato CÓDIGO#STATE)".into());
    }
    Ok((code.to_string(), state.map(str::to_string)))
}

pub fn parse_token_response(
    json: &str,
    now_ms: i64,
    old_refresh: Option<&str>,
) -> Result<Tokens, String> {
    let v: Value =
        serde_json::from_str(json).map_err(|_| "resposta de login inválida".to_string())?;
    let access = v["access_token"]
        .as_str()
        .ok_or("resposta de login sem token")?;
    let refresh = v["refresh_token"]
        .as_str()
        .or(old_refresh)
        .ok_or("resposta de login sem refresh token")?;
    let secs = v["expires_in"].as_i64().unwrap_or(3600);
    Ok(Tokens {
        access: access.into(),
        refresh: refresh.into(),
        expires_at_ms: now_ms + secs * 1000,
    })
}

pub fn needs_refresh(t: &Tokens, now_ms: i64) -> bool {
    t.expires_at_ms - now_ms < REFRESH_MARGIN_MS
}

// ---------- Armazenamento ----------

/// O que o mesmo lock protege: o login em andamento, o arquivo do login e as mudanças de geração.
#[derive(Default)]
struct State {
    pending: Option<Pending>,
    /// Sequência da tentativa de login mais recentemente iniciada e concluída.
    attempts: u64,
    completed: u64,
}

/// Login salvo (poller, login e logout rodam em threads diferentes). O lock nunca fica preso durante a rede.
pub(crate) struct Store {
    auth: PathBuf,
    /// Snapshot de uso do Claude (`claude.json`).
    snapshot: PathBuf,
    state: Mutex<State>,
    generation: AtomicU32,
}

pub(crate) fn store() -> &'static Store {
    static STORE: LazyLock<Store> = LazyLock::new(|| {
        Store::new(
            store_path(),
            lq_activity::data_dir().join(crate::claude::SNAPSHOT),
        )
    });
    &STORE
}

fn encrypt(t: &Tokens) -> Result<Vec<u8>, String> {
    secure::protect(
        json!({"a": t.access, "r": t.refresh, "e": t.expires_at_ms})
            .to_string()
            .as_bytes(),
    )
}

impl Store {
    pub(crate) fn new(auth: PathBuf, snapshot: PathBuf) -> Self {
        Self {
            auth,
            snapshot,
            state: Default::default(),
            generation: Default::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn generation(&self) -> u32 {
        self.generation.load(Ordering::Acquire)
    }

    /// Executa `f` só se não houve login/logout desde `gen`; nenhum dos dois acontece enquanto `f` roda.
    pub(crate) fn if_current<T>(&self, gen: u32, f: impl FnOnce() -> T) -> Option<T> {
        let _g = self.lock();
        (self.generation() == gen).then(f)
    }

    /// Só chamar com o lock preso.
    fn write(&self, enc: &[u8]) -> Result<(), String> {
        if let Some(d) = self.auth.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        // Atômico: um disco cheio ou um desligamento no meio não corrompe o login (o refresh token já foi rotacionado).
        let tmp = self.auth.with_extension("bin.tmp");
        std::fs::write(&tmp, enc)
            .and_then(|_| std::fs::rename(&tmp, &self.auth))
            .map_err(|_| {
                let _ = std::fs::remove_file(&tmp);
                "não foi possível salvar o login".to_string()
            })
    }

    fn load(&self) -> Option<Result<Tokens, String>> {
        let enc = std::fs::read(&self.auth).ok()?;
        Some((|| {
            let plain = secure::unprotect(&enc)?;
            let v: Value =
                serde_json::from_slice(&plain).map_err(|_| "login salvo corrompido".to_string())?;
            Ok(Tokens {
                access: v["a"].as_str().unwrap_or("").into(),
                refresh: v["r"].as_str().unwrap_or("").into(),
                expires_at_ms: v["e"].as_i64().unwrap_or(0),
            })
        })())
    }

    /// O uso salvo via OAuth é da conta anterior; o do statusLine vem do próprio Claude Code e fica.
    fn drop_oauth_snapshot(&self) {
        let v = std::fs::read_to_string(&self.snapshot)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok());
        if v.is_some_and(|v| v["src"] == "oauth") {
            let _ = std::fs::remove_file(&self.snapshot);
        }
    }

    pub(crate) fn logout(&self) {
        let mut st = self.lock();
        st.pending = None;
        let _ = std::fs::remove_file(&self.auth);
        self.drop_oauth_snapshot();
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    fn begin(&self, full_scope: bool) -> Result<String, String> {
        let verifier = base64url(&random_bytes::<32>()?);
        let state = hex(&random_bytes::<16>()?);
        let url = authorize_url(&challenge(&verifier), &state, full_scope);
        let mut st = self.lock();
        st.attempts += 1;
        let attempt = st.attempts;
        st.pending = Some(Pending {
            verifier,
            state,
            attempt,
        });
        Ok(url)
    }

    /// `exchange` recebe (código, state, verifier).
    fn complete(
        &self,
        pasted: &str,
        exchange: impl FnOnce(&str, &str, &str) -> Result<Tokens, String>,
    ) -> Result<(), String> {
        let gen_before_exchange = self.generation();
        let (pending, gen0) = {
            let mut st = self.lock();
            if self.generation() != gen_before_exchange {
                return Err("Login cancelado: a conta mudou enquanto o login era iniciado.".into());
            }
            (
                st.pending
                    .take()
                    .ok_or("Clique primeiro em \"Entrar no Claude\"")?,
                gen_before_exchange,
            )
        };
        let (code, state) = parse_pasted(pasted)?;
        // O state é obrigatório (CSRF): o texto colado precisa ser CÓDIGO#STATE.
        if state.as_deref() != Some(pending.state.as_str()) {
            return Err(
                "O código não corresponde a este login (state diferente). Tente entrar de novo."
                    .into(),
            );
        }
        let enc = encrypt(&exchange(&code, &pending.state, &pending.verifier)?)?;
        let mut st = self.lock();
        let current_generation = self.generation();
        // Logout durante a troca invalida a resposta; um login mais novo vence a tentativa antiga.
        if current_generation != gen0 && st.pending.is_none() && st.attempts == pending.attempt {
            return Err("Login cancelado: a conta mudou enquanto o login era concluído.".into());
        }
        // Uma tentativa antiga que demorou não desfaz a mais nova.
        if st.attempts != pending.attempt || st.completed > pending.attempt {
            return Err("Login ignorado: uma tentativa mais nova já foi iniciada.".into());
        }
        self.write(&enc)?;
        st.completed = pending.attempt;
        self.drop_oauth_snapshot();
        self.generation.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }

    fn access_token(
        &self,
        now_ms: i64,
        load: impl FnOnce() -> Option<Result<Tokens, String>>,
        refresh: impl FnOnce(&Tokens) -> Result<Tokens, String>,
    ) -> Option<Result<String, String>> {
        // Antes de ler o login: uma troca de conta depois daqui impede a gravação.
        let gen_before_load = self.generation();
        let t = match load()? {
            Ok(t) => t,
            Err(e) => return Some(Err(e)),
        };
        // Mudança durante a leitura indica que o arquivo pode pertencer a outra conta.
        let gen0 = self.generation();
        if gen0 != gen_before_load {
            return Some(Err(
                "A conta Claude mudou durante a leitura; tente atualizar novamente.".into(),
            ));
        }
        if !needs_refresh(&t, now_ms) {
            return Some(Ok(t.access));
        }
        Some(refresh(&t).and_then(|n| {
            // O lock cobre conferência da geração, proteção e gravação: renovações antigas não sobrescrevem um login novo.
            let _guard = self.lock();
            if self.generation() == gen0 && self.auth.exists() {
                let enc = encrypt(&n)?;
                self.write(&enc)?;
            }
            Ok(n.access)
        }))
    }
}

/// Muda a cada login/logout; quem guarda cache de uso o descarta quando muda.
pub fn generation() -> u32 {
    store().generation()
}

pub fn logged_in() -> bool {
    store().auth.exists()
}

pub fn logout() {
    store().logout()
}

// ---------- Rede ----------

/// Mensagem segura de erro: só o código de erro do servidor (ex.: invalid_grant), nunca o corpo inteiro.
fn http_err(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(c, resp) => {
            let code = resp
                .into_string()
                .ok()
                .and_then(|b| serde_json::from_str::<Value>(&b).ok())
                .and_then(|v| {
                    v["error"]
                        .as_str()
                        .map(str::to_string)
                        .or_else(|| v["error"]["type"].as_str().map(str::to_string))
                });
            match code {
                Some(k) if k.len() < 40 => format!("HTTP {c} ({k})"),
                _ => format!("HTTP {c}"),
            }
        }
        ureq::Error::Transport(_) => "sem conexão".to_string(),
    }
}

fn token_call(body: Result<ureq::Response, ureq::Error>) -> Result<String, String> {
    body.map_err(http_err)?
        .into_string()
        .map_err(|_| "resposta ilegível".to_string())
}

fn exchange(code: &str, state: &str, verifier: &str, now_ms: i64) -> Result<Tokens, String> {
    let body = ureq::post(TOKEN_URL)
        .timeout(Duration::from_secs(15))
        .set("anthropic-version", "2023-06-01")
        .send_json(json!({
            "grant_type": "authorization_code", "code": code, "state": state,
            "redirect_uri": REDIRECT_URI, "client_id": CLIENT_ID, "code_verifier": verifier,
        }));
    let txt = token_call(body).map_err(|e| format!("Falha no login: {e}"))?;
    parse_token_response(&txt, now_ms, None)
}

fn refresh(old: &Tokens, now_ms: i64) -> Result<Tokens, String> {
    let body = ureq::post(TOKEN_URL)
        .timeout(Duration::from_secs(15))
        .send_form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", &old.refresh),
            ("client_id", CLIENT_ID),
        ]);
    let txt =
        token_call(body).map_err(|e| format!("Claude: sessão expirada ({e}) — entre novamente"))?;
    parse_token_response(&txt, now_ms, Some(&old.refresh))
}

// ---------- API usada pelo app ----------

/// Passo 1: gera PKCE/state e devolve a URL para abrir no navegador.
pub fn begin(full_scope: bool) -> Result<String, String> {
    store().begin(full_scope)
}

/// Passo 2: recebe o texto colado, valida o state, troca por token e salva.
pub fn complete(pasted: &str, now_ms: i64) -> Result<(), String> {
    store().complete(pasted, |code, state, verifier| {
        exchange(code, state, verifier, now_ms)
    })
}

/// Token de acesso válido do login do widget (renova se perto de vencer).
/// `None` = não há login do widget; `Some(Err)` = há, mas falhou.
pub fn access_token(now_ms: i64) -> Option<Result<String, String>> {
    let s = store();
    s.access_token(now_ms, || s.load(), |t| refresh(t, now_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Login em pasta temporária própria (nunca o APPDATA real).
    fn temp(name: &str) -> (Store, PathBuf) {
        let d = std::env::temp_dir().join(format!("lq-auth-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        (
            Store::new(d.join("claude-auth.bin"), d.join("claude.json")),
            d,
        )
    }

    fn tokens(name: &str, expires_at_ms: i64) -> Tokens {
        Tokens {
            access: format!("{name}-a"),
            refresh: format!("{name}-r"),
            expires_at_ms,
        }
    }

    /// Conclui um login falso, sem rede.
    fn login(s: &Store, name: &str) {
        s.begin(false).unwrap();
        let state = s.lock().pending.as_ref().unwrap().state.clone();
        s.complete(&format!("code#{state}"), |_, _, _| Ok(tokens(name, 0)))
            .unwrap();
    }

    fn saved(s: &Store) -> Option<String> {
        s.load().map(|t| t.unwrap().access)
    }

    #[test]
    fn url_has_pkce_and_minimal_scope() {
        let u = authorize_url("CH", "ST", false);
        assert!(u.starts_with("https://claude.ai/oauth/authorize?response_type=code&client_id="));
        assert!(u.contains("scope=user%3Aprofile&"));
        assert!(u.contains("code_challenge=CH&code_challenge_method=S256&state=ST"));
        assert!(
            u.contains("redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback")
        );
        assert!(authorize_url("CH", "ST", true).contains("user%3Ainference"));
    }

    #[test]
    fn pasted_code_parsing() {
        assert_eq!(
            parse_pasted("  abc-DEF_1#st4te \n").unwrap(),
            ("abc-DEF_1".into(), Some("st4te".into()))
        );
        assert_eq!(parse_pasted("abc").unwrap(), ("abc".into(), None));
        assert!(parse_pasted("").is_err());
        assert!(parse_pasted("rm -rf /; echo").is_err());
        assert!(parse_pasted(&"a".repeat(600)).is_err());
    }

    #[test]
    fn token_response_and_refresh_logic() {
        let t = parse_token_response(
            r#"{"access_token":"A","refresh_token":"R","expires_in":3600}"#,
            1000,
            None,
        )
        .unwrap();
        assert_eq!(
            t,
            Tokens {
                access: "A".into(),
                refresh: "R".into(),
                expires_at_ms: 3_601_000
            }
        );
        // refresh sem novo refresh_token mantém o antigo
        let n =
            parse_token_response(r#"{"access_token":"B","expires_in":60}"#, 0, Some("R")).unwrap();
        assert_eq!((n.access.as_str(), n.refresh.as_str()), ("B", "R"));
        assert!(parse_token_response(r#"{"access_token":"B"}"#, 0, None).is_err());
        assert!(!needs_refresh(&t, 1000));
        assert!(needs_refresh(&t, 3_600_000 - 100_000));
    }

    #[test]
    fn account_change_during_load_does_not_return_old_token() {
        let (s, d) = temp("change-during-load");
        login(&s, "old");
        let result = s.access_token(
            0,
            || {
                login(&s, "new");
                s.load()
            },
            |_| unreachable!(),
        );
        assert!(result.unwrap().is_err());
        assert_eq!(saved(&s).as_deref(), Some("new-a"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn complete_rejects_wrong_state_without_network() {
        let (s, d) = temp("state");
        s.lock().pending = Some(Pending {
            verifier: "v".into(),
            state: "good".into(),
            attempt: 1,
        });
        let e = s
            .complete("code#evil", |_, _, _| unreachable!())
            .unwrap_err();
        assert!(e.contains("state"));
        assert!(s.lock().pending.is_none()); // pendência é consumida
        assert!(s.complete("code#good", |_, _, _| unreachable!()).is_err()); // sem pendência
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn begin_creates_distinct_pending_each_time() {
        let (s, d) = temp("begin");
        let a = s.begin(false).unwrap();
        let b = s.begin(false).unwrap();
        assert_ne!(a, b);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn refresh_is_saved_when_nothing_changed() {
        let (s, d) = temp("refresh");
        login(&s, "velho");
        let r = s.access_token(0, || s.load(), |_| Ok(tokens("renovado", 0)));
        assert_eq!(r, Some(Ok("renovado-a".into())));
        assert_eq!(saved(&s).as_deref(), Some("renovado-a"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn logout_during_refresh_stays_logged_out() {
        let (s, d) = temp("logout-refresh");
        login(&s, "velho");
        let _ = s.access_token(
            0,
            || s.load(),
            |_| {
                s.logout();
                Ok(tokens("renovado", 0))
            },
        );
        assert_eq!(saved(&s), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn new_login_during_refresh_is_kept() {
        let (s, d) = temp("login-refresh");
        login(&s, "velho");
        let _ = s.access_token(
            0,
            || s.load(),
            |_| {
                login(&s, "novo");
                Ok(tokens("renovado", 0))
            },
        );
        assert_eq!(saved(&s).as_deref(), Some("novo-a"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn new_login_right_after_load_is_kept() {
        let (s, d) = temp("login-load");
        login(&s, "velho");
        let _ = s.access_token(
            0,
            || {
                let t = s.load();
                login(&s, "novo");
                t
            },
            |_| Ok(tokens("renovado", 0)),
        );
        assert_eq!(saved(&s).as_deref(), Some("novo-a"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn logout_during_code_exchange_wins() {
        let (s, d) = temp("logout-exchange");
        s.lock().attempts = 1;
        s.lock().pending = Some(Pending {
            verifier: "v".into(),
            state: "st".into(),
            attempt: 1,
        });
        let e = s
            .complete("code#st", |_, _, _| {
                s.logout();
                Ok(tokens("novo", 0))
            })
            .unwrap_err();
        assert!(e.contains("cancelado"));
        assert_eq!(saved(&s), None);
        login(&s, "depois"); // um logout antigo não atrapalha o próximo login
        assert_eq!(saved(&s).as_deref(), Some("depois-a"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_older_login_attempt_does_not_replace_a_newer_one() {
        let (s, d) = temp("attempts");
        s.begin(false).unwrap();
        let state = s.lock().pending.as_ref().unwrap().state.clone();
        let old = s.complete(&format!("code#{state}"), |_, _, _| {
            login(&s, "novo");
            Ok(tokens("antigo", 0))
        });
        let err = old.unwrap_err();
        assert!(err.contains("tentativa mais nova"), "{err}");
        assert_eq!(saved(&s).as_deref(), Some("novo-a"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Roda `work` e deixa a "rede" responder com o lock preso aqui; enquanto isso nada
    /// pode ser gravado. Depois faz um logout "por dentro" do lock e solta.
    fn logout_while_locked(s: &Store, work: impl FnOnce(&dyn Fn()) + Send) {
        let (reached, in_network) = std::sync::mpsc::channel::<()>();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                work(&|| {
                    reached.send(()).unwrap();
                    wait.recv().unwrap();
                })
            });
            // O lock só é tomado com `work` já na rede (o login o usa antes disso).
            in_network.recv().unwrap();
            let _st = s.lock();
            go.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            assert_ne!(saved(s).as_deref(), Some("renovado-a"));
            let _ = std::fs::remove_file(&s.auth);
            s.generation.fetch_add(1, Ordering::AcqRel);
        });
    }

    #[test]
    fn refresh_checks_and_writes_under_the_lock() {
        let (s, d) = temp("refresh-lock");
        login(&s, "velho");
        logout_while_locked(&s, |network| {
            let _ = s.access_token(
                0,
                || s.load(),
                |_| {
                    network();
                    Ok(tokens("renovado", 0))
                },
            );
        });
        assert_eq!(saved(&s), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn login_checks_and_writes_under_the_lock() {
        let (s, d) = temp("login-lock");
        s.begin(false).unwrap();
        let state = s.lock().pending.as_ref().unwrap().state.clone();
        logout_while_locked(&s, |network| {
            assert!(s
                .complete(&format!("code#{state}"), |_, _, _| {
                    network();
                    Ok(tokens("renovado", 0))
                })
                .is_err());
        });
        assert_eq!(saved(&s), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn logout_waits_for_a_conditional_write() {
        let (s, d) = temp("lock");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            s.if_current(s.generation(), || {
                scope.spawn(|| {
                    s.logout();
                    tx.send(()).unwrap();
                });
                // Entre a checagem e a gravação o logout não pode passar.
                assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
            })
            .unwrap();
        });
        assert_eq!(s.generation(), 1);
        assert!(s.if_current(0, || ()).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn login_and_logout_drop_only_the_oauth_snapshot() {
        let (s, d) = temp("snapshot");
        let write = |t: &str| std::fs::write(&s.snapshot, t).unwrap();
        write(r#"{"src":"oauth"}"#);
        s.logout();
        assert!(!s.snapshot.exists());
        write(r#"{"src":"oauth"}"#);
        login(&s, "novo");
        assert!(!s.snapshot.exists());
        write(r#"{"ts":1}"#); // statusLine
        login(&s, "outro");
        s.logout();
        assert!(s.snapshot.exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
