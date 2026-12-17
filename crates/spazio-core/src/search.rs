//! Cerca nell'albero già analizzato: per nome, tipo, dimensione, età e cartella.
//! Serve anche per "i 100 file più grandi" del disco. Solo lettura, in memoria.

use serde::{Deserialize, Serialize};
use std::path::Path;

use crate::category::{Category, category_of};
use crate::scan::Node;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Query {
    /// Parte del nome (senza distinguere maiuscole). Vuoto = tutti.
    pub text: String,
    pub category: Option<Category>,
    /// Spazio sul disco minimo, in byte.
    pub min_size: u64,
    /// Solo file non modificati da almeno tanti giorni.
    pub older_days: u64,
    /// Solo dentro una cartella Download.
    pub downloads: bool,
    /// Cerca anche le cartelle (solo con un testo).
    pub folders: bool,
    pub now: u64,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Hit {
    pub path: String,
    pub name: String,
    pub on_disk: u64,
    pub size: u64,
    pub cloud_bytes: u64,
    pub modified: u64,
    pub is_dir: bool,
    pub category: Category,
}

fn is_download_dir(name: &str) -> bool {
    let n = name.to_lowercase();
    n == "downloads" || n == "download" || n == "scaricati"
}

/// Risultati dal più pesante. Con `limit` 0 restituisce al massimo 500 risultati.
pub fn search(tree: &Node, root: &Path, q: &Query) -> Vec<Hit> {
    let text = q.text.trim().to_lowercase();
    let limit = if q.limit == 0 { 500 } else { q.limit };
    let mut hits: Vec<Hit> = Vec::new();
    fn walk(n: &Node, path: &Path, in_dl: bool, text: &str, q: &Query, hits: &mut Vec<Hit>) {
        for c in &n.children {
            let p = path.join(&*c.name);
            let name_ok = text.is_empty() || c.name.to_lowercase().contains(text);
            if c.is_dir {
                let dl = in_dl || is_download_dir(&c.name);
                if q.folders && !text.is_empty() && name_ok && c.on_disk >= q.min_size && q.category.is_none() && (!q.downloads || in_dl) {
                    hits.push(hit(c, &p));
                }
                walk(c, &p, dl, text, q, hits);
                continue;
            }
            if !name_ok || c.on_disk < q.min_size || (q.downloads && !in_dl) {
                continue;
            }
            if let Some(cat) = q.category {
                if category_of(&c.name, false) != cat {
                    continue;
                }
            }
            if q.older_days > 0 && (c.modified == 0 || q.now.saturating_sub(c.modified) < q.older_days * 86_400) {
                continue;
            }
            hits.push(hit(c, &p));
        }
    }
    fn hit(c: &Node, p: &Path) -> Hit {
        Hit {
            path: p.to_string_lossy().into_owned(),
            name: c.name.to_string(),
            on_disk: c.on_disk,
            size: c.size,
            cloud_bytes: c.cloud_bytes,
            modified: c.modified,
            is_dir: c.is_dir,
            category: category_of(&c.name, c.is_dir),
        }
    }
    walk(tree, root, false, &text, q, &mut hits);
    hits.sort_unstable_by(|a, b| b.on_disk.cmp(&a.on_disk).then(b.size.cmp(&a.size)));
    hits.truncate(limit);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{Progress, scan};
    use std::fs;

    fn tree() -> (tempfile::TempDir, Node) {
        let t = tempfile::tempdir().unwrap();
        let w = |p: &str, n: usize| {
            let f = t.path().join(p);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, vec![0u8; n]).unwrap();
        };
        w("Video/Vacanze 2023.mp4", 5000);
        w("Video/compleanno.mov", 3000);
        w("Downloads/setup.exe", 800);
        w("Downloads/Foto/vacanze.jpg", 200);
        w("doc.pdf", 100);
        let tr = scan(t.path(), &Progress::default());
        (t, tr)
    }

    #[test]
    fn largest_files_first() {
        let (t, tr) = tree();
        let r = search(&tr, t.path(), &Query { limit: 3, ..Default::default() });
        let names: Vec<_> = r.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, vec!["Vacanze 2023.mp4", "compleanno.mov", "setup.exe"]);
    }

    #[test]
    fn filters() {
        let (t, tr) = tree();
        let by = |q: Query| search(&tr, t.path(), &q).into_iter().map(|h| h.name).collect::<Vec<_>>();
        assert_eq!(by(Query { text: "VACANZE".into(), ..Default::default() }), vec!["Vacanze 2023.mp4", "vacanze.jpg"]);
        assert_eq!(by(Query { category: Some(Category::Video), min_size: 4000, ..Default::default() }), vec!["Vacanze 2023.mp4"]);
        assert_eq!(by(Query { downloads: true, ..Default::default() }), vec!["setup.exe", "vacanze.jpg"]);
        assert_eq!(by(Query { text: "foto".into(), folders: true, ..Default::default() }), vec!["Foto"]);
        // "now" nel futuro: tutto è vecchio di 400 giorni
        let now = tr.modified + 400 * 86_400;
        assert_eq!(by(Query { older_days: 365, now, min_size: 1000, ..Default::default() }).len(), 2);
        assert!(by(Query { older_days: 365, now: tr.modified, ..Default::default() }).is_empty());
    }
}
