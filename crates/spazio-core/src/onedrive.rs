//! OneDrive "Libera spazio": i file restano visibili e su OneDrive, ma sul PC
//! diventano segnaposto che non occupano spazio. Si riscaricano quando li apri
//! (serve internet). Usa il comando ufficiale di Windows: attrib +U -P.

use serde::Serialize;
use std::path::{Path, PathBuf};

use crate::safety::is_under;
use crate::scan::Node;

/// Cartelle di OneDrive dell'utente (personale e di lavoro).
pub fn roots() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    {
        use winreg::RegKey;
        use winreg::enums::HKEY_CURRENT_USER;
        if let Ok(acc) = RegKey::predef(HKEY_CURRENT_USER).open_subkey("Software\\Microsoft\\OneDrive\\Accounts") {
            for name in acc.enum_keys().flatten() {
                if let Ok(k) = acc.open_subkey(&name) {
                    if let Ok(p) = k.get_value::<String, _>("UserFolder") {
                        out.push(PathBuf::from(p));
                    }
                }
            }
        }
    }
    for var in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
        if let Some(p) = std::env::var_os(var) {
            out.push(PathBuf::from(p));
        }
    }
    let mut uniq: Vec<PathBuf> = Vec::new();
    for p in out {
        if p.is_dir() && !uniq.iter().any(|u| crate::safety::norm(u) == crate::safety::norm(&p)) {
            uniq.push(p);
        }
    }
    uniq
}

/// La cartella di OneDrive che contiene `p`, se c'è.
pub fn root_of<'a>(p: &Path, roots: &'a [PathBuf]) -> Option<&'a PathBuf> {
    roots.iter().find(|r| is_under(p, r))
}

#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub path: String,
    /// Spazio occupato sul PC da file già scaricati.
    pub on_disk: u64,
    /// Ultima modifica di un file dentro (secondi dal 1970).
    pub last_modified: u64,
}

fn newest(n: &Node) -> u64 {
    if !n.is_dir {
        return n.modified;
    }
    n.children.iter().map(newest).max().unwrap_or(n.modified)
}

/// Le cartelle (e i file grandi) dentro OneDrive che occupano spazio sul PC,
/// dalla più pesante. `od` è il nodo della cartella OneDrive nell'albero.
pub fn candidates(od: &Node, od_path: &Path, min: u64) -> Vec<Candidate> {
    let mut v: Vec<Candidate> = od
        .children
        .iter()
        .filter(|c| c.on_disk >= min)
        .map(|c| Candidate { path: od_path.join(&*c.name).to_string_lossy().into_owned(), on_disk: c.on_disk, last_modified: newest(c) })
        .collect();
    v.sort_by(|a, b| b.on_disk.cmp(&a.on_disk));
    v
}

/// Rende "solo online" un file o una cartella (con tutto il contenuto).
/// Rifiuta ciò che non è dentro OneDrive.
pub fn free_up(p: &Path, roots: &[PathBuf]) -> Result<(), String> {
    if root_of(p, roots).is_none() {
        return Err("Non è dentro OneDrive".into());
    }
    #[cfg(windows)]
    {
        let s = p.to_string_lossy().into_owned();
        crate::system::run_hidden("attrib", &["+U", "-P", &s])?;
        if p.is_dir() {
            let inner = format!("{}\\*", s.trim_end_matches('\\'));
            crate::system::run_hidden("attrib", &["+U", "-P", &inner, "/S", "/D"])?;
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err("Solo su Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{Progress, scan};

    #[test]
    fn finds_heavy_folders_inside_onedrive() {
        let t = tempfile::tempdir().unwrap();
        let od = t.path().join("OneDrive");
        std::fs::create_dir_all(od.join("Foto")).unwrap();
        std::fs::create_dir_all(od.join("Vuota")).unwrap();
        std::fs::write(od.join("Foto/a.jpg"), vec![0u8; 5000]).unwrap();
        std::fs::write(od.join("nota.txt"), vec![0u8; 10]).unwrap();
        let tree = scan(&od, &Progress::default());
        let c = candidates(&tree, &od, 100);
        assert_eq!(c.len(), 1);
        assert!(c[0].path.ends_with("Foto"));
        assert_eq!(c[0].on_disk, 5000);
        assert!(c[0].last_modified > 0);
    }

    #[test]
    fn refuses_outside_onedrive() {
        let t = tempfile::tempdir().unwrap();
        let od = t.path().join("OneDrive");
        std::fs::create_dir_all(&od).unwrap();
        let roots = vec![od.clone()];
        assert!(free_up(&t.path().join("Altro"), &roots).is_err());
        assert!(root_of(&od.join("Foto"), &roots).is_some());
        assert!(root_of(&od, &roots).is_some());
        assert!(root_of(&t.path().join("OneDriveX"), &roots).is_none());
    }
}
