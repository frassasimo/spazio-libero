//! Regole di sicurezza: cosa non si può mai eliminare, ed eliminazione nel Cestino.

use serde::Serialize;
use std::path::{Component, Path, PathBuf};

/// Cartelle di sistema dell'utente e di Windows. Si legge dalle variabili
/// d'ambiente in produzione; nei test si costruisce a mano.
#[derive(Debug, Clone, Default)]
pub struct Env {
    pub windir: Option<PathBuf>,
    pub program_files: Vec<PathBuf>,
    pub program_data: Option<PathBuf>,
    pub user_profile: Option<PathBuf>,
    pub local_appdata: Option<PathBuf>,
    pub appdata: Option<PathBuf>,
    pub temp: Option<PathBuf>,
}

impl Env {
    pub fn from_system() -> Self {
        let v = |k: &str| std::env::var_os(k).map(PathBuf::from);
        Env {
            windir: v("WINDIR").or_else(|| v("SystemRoot")),
            program_files: ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
                .iter()
                .filter_map(|k| v(k))
                .collect(),
            program_data: v("ProgramData"),
            user_profile: v("USERPROFILE"),
            local_appdata: v("LOCALAPPDATA"),
            appdata: v("APPDATA"),
            temp: v("TEMP").or_else(|| v("TMP")),
        }
    }
}

/// Confronto di percorsi che su Windows ignora maiuscole/minuscole.
pub fn norm(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\");
    let s = s.trim_end_matches('\\').to_string();
    if cfg!(windows) { s.to_lowercase() } else { s }
}

pub fn is_under(path: &Path, base: &Path) -> bool {
    let (p, b) = (norm(path), norm(base));
    p == b || p.starts_with(&(b + "\\"))
}

/// Numero di componenti "normali" (cartelle) del percorso, esclusa l'unità.
fn depth(p: &Path) -> usize {
    p.components().filter(|c| matches!(c, Component::Normal(_))).count()
}

/// Nomi che non vanno mai toccati, ovunque si trovino.
const PROTECTED_NAMES: &[&str] = &[
    "$recycle.bin",
    "system volume information",
    "pagefile.sys",
    "hiberfil.sys",
    "swapfile.sys",
    "bootmgr",
    "boot",
    "recovery",
    "$windows.~bt",
    "$windows.~ws",
];

/// Motivo per cui un percorso è protetto, oppure None se si può eliminare.
pub fn protection_reason(path: &Path, env: &Env) -> Option<&'static str> {
    if !path.is_absolute() {
        return Some("percorso non assoluto");
    }
    if depth(path) == 0 {
        return Some("è la radice di un disco");
    }
    for c in path.components() {
        if let Component::Normal(n) = c {
            let n = n.to_string_lossy().to_lowercase();
            if PROTECTED_NAMES.contains(&n.as_str()) {
                return Some("file o cartella di sistema");
            }
        }
    }
    if let Some(w) = &env.windir {
        if is_under(path, w) {
            return Some("cartella di Windows");
        }
    }
    for pf in &env.program_files {
        if is_under(path, pf) {
            return Some("programmi installati: usa Disinstalla programmi");
        }
    }
    if let Some(pd) = &env.program_data {
        if is_under(path, pd) {
            return Some("dati dei programmi (ProgramData)");
        }
    }
    for base in [&env.local_appdata, &env.appdata].into_iter().flatten() {
        if is_under(path, base) {
            return Some("dati delle app (AppData): usa la sezione Pulizia");
        }
    }
    if let Some(up) = &env.user_profile {
        if norm(path) == norm(up) {
            return Some("è la cartella del tuo utente");
        }
        if let Some(parent) = up.parent() {
            if norm(path) == norm(parent) {
                return Some("è la cartella di tutti gli utenti");
            }
        }
    }
    None
}

#[derive(Debug, Clone, Serialize)]
pub struct DeleteOutcome {
    pub path: String,
    pub ok: bool,
    pub message: String,
}

/// Sposta i percorsi nel Cestino, dopo aver controllato che nessuno sia protetto.
/// Non elimina mai in modo definitivo.
pub fn move_to_trash(paths: &[PathBuf], env: &Env) -> Vec<DeleteOutcome> {
    paths
        .iter()
        .map(|p| {
            let path = p.to_string_lossy().into_owned();
            if let Some(r) = protection_reason(p, env) {
                return DeleteOutcome { path, ok: false, message: format!("Protetto: {r}") };
            }
            if std::fs::symlink_metadata(p).is_err() {
                return DeleteOutcome { path, ok: false, message: "Non esiste più".into() };
            }
            match trash::delete(p) {
                Ok(()) => DeleteOutcome { path, ok: true, message: "Spostato nel Cestino".into() },
                Err(e) => DeleteOutcome { path, ok: false, message: format!("Errore: {e}") },
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abs;

    fn env() -> Env {
        Env {
            windir: Some(abs("/w/Windows")),
            program_files: vec![abs("/w/Program Files")],
            program_data: Some(abs("/w/ProgramData")),
            user_profile: Some(abs("/w/Users/simo")),
            local_appdata: Some(abs("/w/Users/simo/AppData/Local")),
            appdata: Some(abs("/w/Users/simo/AppData/Roaming")),
            temp: None,
        }
    }

    #[test]
    fn protects_system_paths() {
        let e = env();
        assert!(protection_reason(&abs("/"), &e).is_some());
        assert!(protection_reason(&abs("/w/Windows/System32"), &e).is_some());
        assert!(protection_reason(&abs("/w/Program Files/App"), &e).is_some());
        assert!(protection_reason(&abs("/w/Users/simo"), &e).is_some());
        assert!(protection_reason(&abs("/w/Users"), &e).is_some());
        assert!(protection_reason(&abs("/w/Users/simo/AppData/Local/x"), &e).is_some());
        assert!(protection_reason(&abs("/d/$Recycle.Bin/x"), &e).is_some());
        assert!(protection_reason(Path::new("relative/x"), &e).is_some());
    }

    #[test]
    fn allows_user_files() {
        let e = env();
        assert!(protection_reason(&abs("/w/Users/simo/Downloads/film.mkv"), &e).is_none());
        assert!(protection_reason(&abs("/w/Windowsxx/a"), &e).is_none());
    }

    #[test]
    fn refuses_protected_without_touching() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("Windows").join("a.txt");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, "x").unwrap();
        let e = Env { windir: Some(t.path().join("Windows")), ..Default::default() };
        let out = move_to_trash(&[f.clone()], &e);
        assert!(!out[0].ok);
        assert!(f.exists());
    }
}
