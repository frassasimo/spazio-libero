//! "Annulla per 7 giorni": registro di quello che SpazioLibero ha messo nel Cestino.
//! Nella vista Cestino questi elementi mostrano "si svuota da solo tra N giorni";
//! dopo 7 giorni la pulizia li toglie dal Cestino (solo quelli messi da SpazioLibero).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::recycle::Trashed;

pub const KEEP_SECS: u64 = 7 * 86_400;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    /// Dove si trovava l'elemento.
    pub path: String,
    pub size: u64,
    /// Quando è stato messo nel Cestino.
    pub t: u64,
    /// Da quale pulizia (es. "Download di Windows Update").
    pub label: String,
}

pub fn load(file: &Path) -> Vec<Entry> {
    std::fs::read_to_string(file).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn save(file: &Path, list: &[Entry]) {
    if let Some(d) = file.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = file.with_extension("json.tmp");
    if std::fs::write(&tmp, serde_json::to_string(list).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&tmp, file);
    }
}

/// Aggiunge al registro gli elementi appena messi nel Cestino.
pub fn add(file: &Path, items: &[(PathBuf, u64)], label: &str, t: u64) {
    if items.is_empty() {
        return;
    }
    let mut list = load(file);
    list.extend(items.iter().map(|(p, s)| Entry { path: p.to_string_lossy().into_owned(), size: *s, t, label: label.to_string() }));
    save(file, &list);
}

/// L'elemento del Cestino corrisponde alla voce del registro?
/// Stesso percorso d'origine ed eliminato non prima della voce (tolleranza 10 minuti).
pub fn matches(e: &Entry, item: &Trashed) -> bool {
    e.path.eq_ignore_ascii_case(&item.original_path) && item.deleted + 600 >= e.t
}

/// Decide cosa togliere dal Cestino: gli elementi messi da SpazioLibero da più di 7 giorni.
/// Restituisce gli id da eliminare e il registro aggiornato (senza le voci scadute
/// e senza quelle che non sono più nel Cestino, perché rimesse a posto o svuotate).
pub fn expire(journal: &[Entry], bin: &[Trashed], now: u64) -> (Vec<String>, Vec<Entry>) {
    let mut purge = Vec::new();
    let mut keep = Vec::new();
    for e in journal {
        let found: Vec<&Trashed> = bin.iter().filter(|i| matches(e, i)).collect();
        if found.is_empty() {
            continue;
        }
        if now >= e.t + KEEP_SECS {
            purge.extend(found.iter().map(|i| i.id.clone()));
        } else {
            keep.push(e.clone());
        }
    }
    purge.sort();
    purge.dedup();
    (purge, keep)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, path: &str, deleted: u64) -> Trashed {
        Trashed { id: id.into(), name: String::new(), original_path: path.into(), size: 10, deleted, is_dir: false }
    }
    fn entry(path: &str, t: u64) -> Entry {
        Entry { path: path.into(), size: 10, t, label: "x".into() }
    }

    #[test]
    fn expires_only_our_old_items() {
        let day = 86_400;
        let journal = vec![entry("C:\\a", 0), entry("C:\\b", 5 * day), entry("C:\\gone", 0)];
        let bin = vec![
            item("ra", "c:\\A", 10),           // nostro, scaduto
            item("rb", "C:\\b", 5 * day + 5), // nostro, recente
            item("rx", "C:\\x", 0),           // dell'utente: mai toccato
            item("ra2", "C:\\a", 0),          // stesso percorso e stessa ora: è anche questo nostro
        ];
        let (purge, keep) = expire(&journal, &bin, 8 * day);
        assert_eq!(purge, vec!["ra".to_string(), "ra2".to_string()]);
        assert_eq!(keep, vec![entry("C:\\b", 5 * day)]);
    }

    #[test]
    fn older_user_deletion_is_not_ours() {
        let e = entry("C:\\a", 10_000);
        assert!(!matches(&e, &item("r", "C:\\a", 1_000)));
        assert!(matches(&e, &item("r", "C:\\a", 9_500)));
    }

    #[test]
    fn journal_roundtrip() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("annullabili.json");
        add(&f, &[(PathBuf::from("C:\\x"), 5)], "Prova", 7);
        add(&f, &[], "vuoto", 8);
        assert_eq!(load(&f), vec![Entry { path: "C:\\x".into(), size: 5, t: 7, label: "Prova".into() }]);
    }
}
