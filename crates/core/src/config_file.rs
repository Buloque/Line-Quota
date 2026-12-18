//! O `config.toml` no disco. A regra que importa: o app só grava por cima de um arquivo cujo
//! conteúdo ele conhece. Um erro de digitação ou uma edição feita fora do app nunca é apagado.

use crate::config::Config;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub enum SaveError {
    /// O arquivo no disco não é o que o app leu ou gravou por último: é preciso recarregar.
    Changed(String),
    /// Falha ao abrir ou gravar (permissão, arquivo em uso, disco cheio): dá para tentar de novo.
    Io(String),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveError::Changed(e) | SaveError::Io(e) => f.write_str(e),
        }
    }
}

pub struct ConfigFile {
    path: PathBuf,
    /// Conteúdo do arquivo na última leitura ou gravação que deu certo; `None` se não houve.
    known: Mutex<Option<Vec<u8>>>,
}

impl ConfigFile {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            known: Mutex::new(None),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// `Ok(None)`: o arquivo não existe. `Err`: existe e não pôde ser lido (fica intocado).
    pub fn load(&self) -> Result<Option<Config>, String> {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        // Numa falha, `known` fica como estava: `save` só grava se o disco voltar a ser aquele conteúdo.
        let Some(bytes) = read(&self.path).map_err(|e| format!("não foi possível abrir: {e}"))?
        else {
            *known = None;
            return Ok(None);
        };
        let config = parse(&bytes)?;
        *known = Some(bytes);
        Ok(Some(config))
    }

    /// Grava de forma atômica (arquivo temporário + troca). Recusa se o arquivo existir com um
    /// conteúdo que o app não conhece.
    pub fn save(&self, config: &Config) -> Result<(), SaveError> {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        let disk =
            read(&self.path).map_err(|e| SaveError::Io(format!("não foi possível abrir: {e}")))?;
        // Arquivo apagado ou primeira execução: não há o que perder.
        if let Some(bytes) = disk.filter(|b| known.as_ref() != Some(b)) {
            let why = parse(&bytes)
                .err()
                .unwrap_or_else(|| "o arquivo foi alterado fora do app".into());
            return Err(SaveError::Changed(why));
        }
        let text = config.to_toml().into_bytes();
        write_atomic(&self.path, &text)
            .map_err(|e| SaveError::Io(format!("não foi possível gravar: {e}")))?;
        *known = Some(text);
        Ok(())
    }
}

/// `Ok(None)` se o arquivo não existe.
fn read(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn parse(bytes: &[u8]) -> Result<Config, String> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "o arquivo não está em UTF-8: salve-o como UTF-8".to_string())?;
    Config::from_toml(text).map_err(|e| e.to_string())
}

fn write_atomic(path: &Path, text: &[u8]) -> std::io::Result<()> {
    let target = link_target(path)?;
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = target.with_extension("toml.tmp");
    // `sync_all` antes da troca: numa queda de energia, o nome novo não aponta para um arquivo vazio.
    std::fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(text).and_then(|_| f.sync_all()))
        .and_then(|_| rename_retrying(&tmp, &target))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
}

/// Atalho simbólico (config sincronizada em outra pasta): grava no destino, sem desfazer o atalho.
fn link_target(path: &Path) -> std::io::Result<PathBuf> {
    if !std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Ok(path.to_path_buf());
    }
    match std::fs::canonicalize(path) {
        // Destino ainda não existe: resolve o atalho à mão (relativo à pasta dele).
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let to = std::fs::read_link(path)?;
            Ok(path
                .parent()
                .map_or_else(|| to.clone(), |dir| dir.join(&to)))
        }
        r => r,
    }
}

/// No Windows a troca falha enquanto outro programa (antivírus, sincronizador) tem o arquivo
/// aberto; costuma durar milissegundos.
fn rename_retrying(from: &Path, to: &Path) -> std::io::Result<()> {
    for _ in 0..10 {
        match std::fs::rename(from, to) {
            Err(e) if e.kind() == ErrorKind::PermissionDenied || e.raw_os_error() == Some(32) => {
                std::thread::sleep(Duration::from_millis(30))
            }
            r => return r,
        }
    }
    std::fs::rename(from, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pasta própria por teste, removida no fim.
    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("lq-config-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Self(d)
        }
        fn file(&self) -> ConfigFile {
            ConfigFile::new(self.0.join("config.toml"))
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn changed() -> Config {
        let mut c = Config::default();
        c.ui.monitor = 2;
        c
    }

    fn refused(r: Result<(), SaveError>) -> bool {
        matches!(r, Err(SaveError::Changed(_)))
    }

    #[test]
    fn missing_file_is_created_with_its_folder() {
        let d = Dir::new("missing");
        let f = ConfigFile::new(d.0.join("sub").join("config.toml"));
        assert_eq!(f.load(), Ok(None));
        f.save(&changed()).unwrap();
        assert_eq!(f.load(), Ok(Some(changed())));
    }

    #[test]
    fn save_replaces_a_known_file_and_leaves_no_temporary() {
        let d = Dir::new("replace");
        let f = d.file();
        f.save(&Config::default()).unwrap();
        f.save(&changed()).unwrap();
        assert_eq!(f.load(), Ok(Some(changed())));
        assert_eq!(std::fs::read_dir(&d.0).unwrap().count(), 1);
    }

    #[test]
    fn unreadable_files_are_never_overwritten() {
        let utf16: Vec<u8> = "\u{feff}[ui]\nmonitor = 2\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let cases: [(&str, &[u8]); 4] = [
            ("typo", b"[ui]\nmonitor = 2\ndisplay = \"numbr\"\n"),
            ("syntax", b"[ui\nmonitor = 2\n"),
            ("ansi", b"# configura\xe7\xe3o\n[ui]\nmonitor = 2\n"),
            ("utf16", &utf16),
        ];
        for (name, bytes) in cases {
            let d = Dir::new(name);
            let f = d.file();
            std::fs::write(f.path(), bytes).unwrap();
            assert!(f.load().is_err(), "{name}");
            assert!(refused(f.save(&Config::default())), "{name}");
            assert_eq!(std::fs::read(f.path()).unwrap(), bytes, "{name}");
        }
    }

    #[test]
    fn a_fixed_file_is_kept_until_it_is_reloaded() {
        let d = Dir::new("fixed");
        let f = d.file();
        std::fs::write(f.path(), "[ui\n").unwrap();
        assert!(f.load().is_err());
        // O usuário corrige no editor; o app ainda tem os padrões na memória.
        std::fs::write(f.path(), "[ui]\nmonitor = 2\n").unwrap();
        assert!(refused(f.save(&Config::default())));
        let loaded = f.load().unwrap().unwrap();
        assert_eq!(loaded.ui.monitor, 2);
        f.save(&loaded).unwrap();
    }

    #[test]
    fn edits_made_outside_the_app_are_not_overwritten() {
        let d = Dir::new("outside");
        let f = d.file();
        f.save(&changed()).unwrap();
        for edit in [
            "# meu comentário\n[ui]\nmonitor = 7\n",
            "[ui]\nmonitor = \n",
        ] {
            std::fs::write(f.path(), edit).unwrap();
            assert!(refused(f.save(&changed())), "{edit}");
            assert_eq!(std::fs::read_to_string(f.path()).unwrap(), edit);
        }
    }

    #[test]
    fn deleting_a_broken_file_allows_saving_again() {
        let d = Dir::new("deleted");
        let f = d.file();
        std::fs::write(f.path(), "[ui\n").unwrap();
        assert!(f.load().is_err());
        std::fs::remove_file(f.path()).unwrap();
        f.save(&changed()).unwrap();
        assert_eq!(f.load(), Ok(Some(changed())));
    }

    #[test]
    fn utf8_with_bom_loads_and_saves() {
        let d = Dir::new("bom");
        let f = d.file();
        std::fs::write(f.path(), "\u{feff}[ui]\nmonitor = 2\n").unwrap();
        let c = f.load().unwrap().unwrap();
        assert_eq!(c.ui.monitor, 2);
        f.save(&c).unwrap();
    }

    /// Abre `path` como outro programa faria, com o compartilhamento do Windows dado.
    #[cfg(windows)]
    fn hold(path: &Path, share: u32) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(share)
            .open(path)
            .unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn a_file_in_use_for_a_moment_does_not_lock_saving() {
        let d = Dir::new("busy");
        let f = d.file();
        f.save(&Config::default()).unwrap();
        // Exclusivo: nem a leitura passa. Depois de solto, grava normalmente.
        let exclusive = hold(f.path(), 0);
        assert!(matches!(f.save(&changed()), Err(SaveError::Io(_))));
        drop(exclusive);
        f.save(&changed()).unwrap();
        // Compartilha leitura e escrita, mas não a troca: some em instantes.
        let reader = hold(f.path(), 1 | 2);
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            drop(reader);
        });
        f.save(&Config::default()).unwrap();
        release.join().unwrap();
    }
}
