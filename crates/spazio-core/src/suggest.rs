//! Suggerimenti su cosa eliminare, calcolati sull'albero già scansionato.
//! Non elimina nulla: propone, e decide sempre l'utente.

use rayon::prelude::*;
use serde::Serialize;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use crate::category::{Category, category_of, extension};
use crate::safety::{Env, protection_reason};
use crate::scan::{Node, for_each_file};

const DAY: u64 = 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    LargeFile,
    OldFile,
    OldDownload,
    Duplicate,
}

#[derive(Debug, Clone, Serialize)]
pub struct Suggestion {
    pub kind: Kind,
    pub path: String,
    pub size: u64,
    pub modified: u64,
    pub category: Category,
    pub reason: String,
    /// Per i duplicati: gli elementi con lo stesso numero sono copie identiche.
    pub group: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct Options {
    pub now: u64,
    pub large_min: u64,
    pub old_min_size: u64,
    pub old_days: u64,
    pub download_days: u64,
    pub duplicate_min: u64,
    pub limit: usize,
}

impl Default for Options {
    fn default() -> Self {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Options {
            now,
            large_min: 1 << 30,       // 1 GB
            old_min_size: 100 << 20,  // 100 MB
            old_days: 365,
            download_days: 30,
            duplicate_min: 1 << 20,   // 1 MB
            limit: 200,
        }
    }
}

pub fn human(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 { format!("{:.1} GB", b / 1e9) }
    else if b >= 1e6 { format!("{:.0} MB", b / 1e6) }
    else { format!("{:.0} KB", b / 1e3) }
}

fn in_downloads(path: &Path) -> bool {
    path.components().any(|c| match c {
        Component::Normal(n) => {
            let n = n.to_string_lossy().to_lowercase();
            n == "downloads" || n == "download" || n == "scaricati"
        }
        _ => false,
    })
}

const INSTALLER_EXT: &[&str] = &["exe", "msi", "msix", "iso", "zip", "rar", "7z", "img", "dmg"];

/// File grandi, file vecchi e installer dimenticati in Download.
/// I file protetti (sistema, programmi, AppData) non vengono mai proposti.
pub fn basic(tree: &Node, root: &Path, env: &Env, o: &Options) -> Vec<Suggestion> {
    let mut large = Vec::new();
    let mut old = Vec::new();
    let mut downloads = Vec::new();

    for_each_file(tree, root, &mut |p, n| {
        // I file solo nel cloud non occupano spazio qui: eliminarli non libera nulla
        // e li toglierebbe anche da OneDrive.
        if n.cloud_bytes > 0 || protection_reason(p, env).is_some() {
            return;
        }
        let age_days = if n.modified > 0 { o.now.saturating_sub(n.modified) / DAY } else { 0 };
        let mk = |kind, reason: String| Suggestion {
            kind,
            path: p.to_string_lossy().into_owned(),
            size: n.on_disk,
            modified: n.modified,
            category: category_of(&n.name, false),
            reason,
            group: None,
        };
        let ext = extension(&n.name).unwrap_or_default();
        if in_downloads(p) && INSTALLER_EXT.contains(&ext.as_str()) && age_days >= o.download_days {
            downloads.push(mk(
                Kind::OldDownload,
                format!("Installer o archivio in Download da {age_days} giorni: di solito non serve più"),
            ));
        } else if n.on_disk >= o.large_min {
            large.push(mk(Kind::LargeFile, format!("File molto grande ({})", human(n.on_disk))));
        } else if n.on_disk >= o.old_min_size && age_days >= o.old_days {
            old.push(mk(
                Kind::OldFile,
                format!("Non modificato da {} anni", age_days / 365),
            ));
        }
    });

    let mut out = Vec::new();
    for mut v in [downloads, large, old] {
        v.sort_unstable_by(|a, b| b.size.cmp(&a.size));
        v.truncate(o.limit);
        out.extend(v);
    }
    out
}

fn hash_file(p: &Path, max_bytes: Option<u64>) -> Option<[u8; 32]> {
    let f = File::open(p).ok()?;
    let mut h = blake3::Hasher::new();
    let mut reader: Box<dyn Read> = match max_bytes {
        Some(m) => Box::new(f.take(m)),
        None => Box::new(f),
    };
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = reader.read(&mut buf).ok()?;
        if n == 0 { break; }
        h.update(&buf[..n]);
    }
    Some(*h.finalize().as_bytes())
}

/// Copie identiche: stessa dimensione, poi stesso inizio, poi stesso contenuto
/// completo (impronta BLAKE3). Il primo file di ogni gruppo è quello da tenere
/// (il più vecchio, cioè probabilmente l'originale) e non viene proposto.
pub fn duplicates(tree: &Node, root: &Path, env: &Env, o: &Options) -> Vec<Suggestion> {
    let mut by_size: HashMap<u64, Vec<(PathBuf, u64, Box<str>)>> = HashMap::new();
    for_each_file(tree, root, &mut |p, n| {
        // Mai aprire i file solo nel cloud: Windows li riscaricherebbe.
        if n.cloud_bytes == 0 && n.size >= o.duplicate_min && protection_reason(p, env).is_none() {
            by_size.entry(n.size).or_default().push((p.to_path_buf(), n.modified, n.name.clone()));
        }
    });
    let candidates: Vec<_> = by_size.into_iter().filter(|(_, v)| v.len() > 1).collect();

    let groups: Vec<Vec<(PathBuf, u64, u64, Box<str>)>> = candidates
        .into_par_iter()
        .flat_map(|(size, files)| {
            let mut by_head: HashMap<[u8; 32], Vec<_>> = HashMap::new();
            for f in files {
                if let Some(h) = hash_file(&f.0, Some(64 * 1024)) {
                    by_head.entry(h).or_default().push(f);
                }
            }
            let mut out = Vec::new();
            for (_, same_head) in by_head.into_iter().filter(|(_, v)| v.len() > 1) {
                let mut by_full: HashMap<[u8; 32], Vec<_>> = HashMap::new();
                for f in same_head {
                    let full = if size <= 64 * 1024 { hash_file(&f.0, Some(size)) } else { hash_file(&f.0, None) };
                    if let Some(h) = full {
                        by_full.entry(h).or_default().push(f);
                    }
                }
                for (_, g) in by_full.into_iter().filter(|(_, v)| v.len() > 1) {
                    out.push(g.into_iter().map(|(p, m, n)| (p, size, m, n)).collect());
                }
            }
            out
        })
        .collect();

    let mut groups = groups;
    groups.sort_unstable_by_key(|g| std::cmp::Reverse(g[0].1 * (g.len() as u64 - 1)));
    groups.truncate(o.limit);

    let mut out = Vec::new();
    for (i, mut g) in groups.into_iter().enumerate() {
        g.sort_by_key(|f| (f.2, f.0.clone()));
        let keep = g[0].0.to_string_lossy().into_owned();
        for (p, size, m, n) in g.into_iter().skip(1) {
            out.push(Suggestion {
                kind: Kind::Duplicate,
                path: p.to_string_lossy().into_owned(),
                size,
                modified: m,
                category: category_of(&n, false),
                reason: format!("Copia identica di {keep}"),
                group: Some(i as u32),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{Progress, scan};
    use std::fs;

    #[test]
    fn finds_duplicates_by_content() {
        let t = tempfile::tempdir().unwrap();
        let a = vec![1u8; 200_000];
        let mut b = a.clone();
        *b.last_mut().unwrap() = 2; // stessa dimensione e inizio, contenuto diverso
        fs::create_dir_all(t.path().join("x")).unwrap();
        fs::write(t.path().join("orig.bin"), &a).unwrap();
        fs::write(t.path().join("x/copia.bin"), &a).unwrap();
        fs::write(t.path().join("x/diverso.bin"), &b).unwrap();

        let tree = scan(t.path(), &Progress::default());
        let o = Options { duplicate_min: 1, ..Default::default() };
        let d = duplicates(&tree, t.path(), &Env::default(), &o);
        assert_eq!(d.len(), 1);
        assert!(!d[0].path.ends_with("diverso.bin"));
    }

    #[test]
    fn skips_cloud_only_files() {
        let t = tempfile::tempdir().unwrap();
        let a = vec![1u8; 200_000];
        fs::create_dir_all(t.path().join("OneDrive")).unwrap();
        fs::write(t.path().join("orig.bin"), &a).unwrap();
        fs::write(t.path().join("OneDrive/copia.bin"), &a).unwrap();
        let mut tree = scan(t.path(), &Progress::default());
        crate::scan::mark_cloud(&mut tree, t.path(), &t.path().join("OneDrive/copia.bin"));
        let o = Options { duplicate_min: 1, large_min: 10, ..Default::default() };
        assert!(duplicates(&tree, t.path(), &Env::default(), &o).is_empty());
        let b = basic(&tree, t.path(), &Env::default(), &o);
        assert_eq!(b.len(), 1);
        assert!(b[0].path.ends_with("orig.bin"));
    }

    #[test]
    fn basic_rules() {
        let t = tempfile::tempdir().unwrap();
        let dl = t.path().join("Downloads");
        fs::create_dir_all(&dl).unwrap();
        fs::write(dl.join("setup.exe"), vec![0u8; 10]).unwrap();
        fs::write(t.path().join("film.mkv"), vec![0u8; 5000]).unwrap();
        fs::write(t.path().join("piccolo.txt"), vec![0u8; 5]).unwrap();

        let tree = scan(t.path(), &Progress::default());
        // "now" nel futuro: tutti i file risultano vecchi di 400 giorni
        let o = Options {
            now: tree.modified + 400 * DAY,
            large_min: 1000,
            old_min_size: 100,
            ..Default::default()
        };
        let s = basic(&tree, t.path(), &Env::default(), &o);
        let kinds: Vec<_> = s.iter().map(|x| (x.kind, x.path.rsplit(['/', '\\']).next().unwrap().to_string())).collect();
        assert!(kinds.contains(&(Kind::OldDownload, "setup.exe".into())));
        assert!(kinds.contains(&(Kind::LargeFile, "film.mkv".into())));
        assert_eq!(s.len(), 2);
    }

    #[test]
    fn never_suggests_protected() {
        let t = tempfile::tempdir().unwrap();
        let w = t.path().join("Windows");
        fs::create_dir_all(&w).unwrap();
        fs::write(w.join("enorme.bin"), vec![0u8; 5000]).unwrap();
        let tree = scan(t.path(), &Progress::default());
        let env = Env { windir: Some(w), ..Default::default() };
        let o = Options { large_min: 10, ..Default::default() };
        assert!(basic(&tree, t.path(), &env, &o).is_empty());
    }
}
