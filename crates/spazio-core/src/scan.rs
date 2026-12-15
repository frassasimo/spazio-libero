//! Scansione di un disco o di una cartella: costruisce in memoria l'albero
//! con le dimensioni di ogni cartella. Solo lettura: non modifica nulla.

use rayon::prelude::*;
use serde::Serialize;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use crate::category::{Category, category_of};

/// Un file o una cartella nell'albero scansionato.
#[derive(Debug, Clone)]
pub struct Node {
    pub name: Box<str>,
    /// Dimensione in byte (per le cartelle: somma di tutto il contenuto).
    pub size: u64,
    pub is_dir: bool,
    /// Ultima modifica, secondi dal 1970 (0 se sconosciuta).
    pub modified: u64,
    /// Numero di file contenuti (1 per un file).
    pub files: u64,
    pub children: Vec<Node>,
    /// true se non è stato possibile leggere la cartella (permessi).
    pub unreadable: bool,
}

/// Avanzamento condiviso tra la scansione e l'interfaccia.
#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub cancel: AtomicBool,
}

fn mtime_secs(md: &fs::Metadata) -> u64 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Scansiona `root` e restituisce l'albero completo.
/// I collegamenti simbolici e le giunzioni non vengono seguiti, per evitare
/// cicli e per non contare due volte lo stesso spazio.
pub fn scan(root: &Path, progress: &Progress) -> Node {
    let name = root.to_string_lossy().into_owned().into_boxed_str();
    let modified = fs::metadata(root).map(|m| mtime_secs(&m)).unwrap_or(0);
    scan_dir(root, name, modified, progress)
}

fn scan_dir(path: &Path, name: Box<str>, modified: u64, progress: &Progress) -> Node {
    let mut node = Node {
        name,
        size: 0,
        is_dir: true,
        modified,
        files: 0,
        children: Vec::new(),
        unreadable: false,
    };
    if progress.cancel.load(Ordering::Relaxed) {
        return node;
    }
    let entries = match fs::read_dir(path) {
        Ok(e) => e,
        Err(_) => {
            node.unreadable = true;
            return node;
        }
    };

    let mut subdirs: Vec<(PathBuf, Box<str>, u64)> = Vec::new();
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue; // include anche le giunzioni NTFS su Windows
        }
        let Ok(md) = entry.metadata() else { continue };
        let name = entry.file_name().to_string_lossy().into_owned().into_boxed_str();
        if ft.is_dir() {
            subdirs.push((entry.path(), name, mtime_secs(&md)));
        } else if ft.is_file() {
            let size = md.len();
            progress.files.fetch_add(1, Ordering::Relaxed);
            progress.bytes.fetch_add(size, Ordering::Relaxed);
            node.size += size;
            node.files += 1;
            node.children.push(Node {
                name,
                size,
                is_dir: false,
                modified: mtime_secs(&md),
                files: 1,
                children: Vec::new(),
                unreadable: false,
            });
        }
    }

    let dirs: Vec<Node> = subdirs
        .into_par_iter()
        .map(|(p, n, m)| scan_dir(&p, n, m, progress))
        .collect();
    for d in dirs {
        node.size += d.size;
        node.files += d.files;
        node.children.push(d);
    }
    node.children.sort_unstable_by(|a, b| b.size.cmp(&a.size));
    node
}

/// Vista di un elemento, pronta per l'interfaccia.
#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
    pub modified: u64,
    pub files: u64,
    pub category: Category,
    /// Quota sul contenuto della cartella genitore, da 0 a 1.
    pub share: f64,
    pub unreadable: bool,
}

/// Trova il nodo che corrisponde a `target`, dentro l'albero con radice `root_path`.
pub fn find<'a>(tree: &'a Node, root_path: &Path, target: &Path) -> Option<&'a Node> {
    let rel = target.strip_prefix(root_path).ok()?;
    let mut node = tree;
    for comp in rel.components() {
        let Component::Normal(part) = comp else { continue };
        let part = part.to_string_lossy();
        node = node
            .children
            .iter()
            .find(|c| c.is_dir && eq_name(&c.name, &part))?;
    }
    Some(node)
}

fn eq_name(a: &str, b: &str) -> bool {
    // Su Windows i nomi non distinguono maiuscole e minuscole.
    if cfg!(windows) { a.eq_ignore_ascii_case(b) } else { a == b }
}

/// Elenca il contenuto di una cartella già scansionata, dal più grande.
pub fn list_children(tree: &Node, root_path: &Path, dir: &Path) -> Option<Vec<Item>> {
    let node = find(tree, root_path, dir)?;
    let total = node.size.max(1) as f64;
    Some(
        node.children
            .iter()
            .map(|c| Item {
                name: c.name.to_string(),
                path: dir.join(&*c.name).to_string_lossy().into_owned(),
                size: c.size,
                is_dir: c.is_dir,
                modified: c.modified,
                files: c.files,
                category: category_of(&c.name, c.is_dir),
                share: c.size as f64 / total,
                unreadable: c.unreadable,
            })
            .collect(),
    )
}

/// Spazio per tipo di file (video, foto, ...) in tutta la cartella, sottocartelle comprese.
pub fn categories(node: &Node) -> Vec<(Category, u64)> {
    fn walk(n: &Node, acc: &mut std::collections::HashMap<Category, u64>) {
        for c in &n.children {
            if c.is_dir {
                walk(c, acc);
            } else {
                *acc.entry(category_of(&c.name, false)).or_default() += c.size;
            }
        }
    }
    let mut acc = std::collections::HashMap::new();
    walk(node, &mut acc);
    let mut v: Vec<_> = acc.into_iter().filter(|(_, s)| *s > 0).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1));
    v
}

/// Percorre tutti i file dell'albero chiamando `f(percorso, nodo)`.
pub fn for_each_file(tree: &Node, root_path: &Path, f: &mut dyn FnMut(&Path, &Node)) {
    fn walk(node: &Node, path: &Path, f: &mut dyn FnMut(&Path, &Node)) {
        for c in &node.children {
            let p = path.join(&*c.name);
            if c.is_dir {
                walk(c, &p, f);
            } else {
                f(&p, c);
            }
        }
    }
    walk(tree, root_path, f);
}

/// Toglie dall'albero un elemento eliminato e aggiorna le dimensioni delle
/// cartelle che lo contenevano. Restituisce false se non lo trova.
pub fn remove(tree: &mut Node, root_path: &Path, target: &Path) -> bool {
    let Ok(rel) = target.strip_prefix(root_path) else { return false };
    let parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(p) => Some(p.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    fn go(node: &mut Node, parts: &[String]) -> Option<(u64, u64)> {
        let (first, rest) = parts.split_first()?;
        let idx = node.children.iter().position(|c| eq_name(&c.name, first))?;
        let removed = if rest.is_empty() {
            let c = node.children.remove(idx);
            (c.size, c.files)
        } else {
            let child = &mut node.children[idx];
            if !child.is_dir {
                return None;
            }
            go(child, rest)?
        };
        node.size -= removed.0;
        node.files -= removed.1;
        Some(removed)
    }
    go(tree, &parts).is_some()
}

/// Aggiunge all'albero un elemento arrivato in `parent_dir` (es. dopo uno spostamento)
/// e aggiorna le dimensioni. Restituisce false se la cartella non è nell'albero.
pub fn insert(tree: &mut Node, root_path: &Path, parent_dir: &Path, node: Node) -> bool {
    let Ok(rel) = parent_dir.strip_prefix(root_path) else { return false };
    let parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(p) => Some(p.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    fn go(n: &mut Node, parts: &[String], node: Node) -> bool {
        let (size, files) = (node.size, node.files);
        let ok = match parts.split_first() {
            None => {
                n.children.push(node);
                n.children.sort_unstable_by(|a, b| b.size.cmp(&a.size));
                true
            }
            Some((first, rest)) => match n.children.iter_mut().find(|c| c.is_dir && eq_name(&c.name, first)) {
                Some(child) => go(child, rest, node),
                None => false,
            },
        };
        if ok {
            n.size += size;
            n.files += files;
        }
        ok
    }
    go(tree, &parts, node)
}

/// Copia del nodo che corrisponde a `target` (file o cartella).
pub fn take_copy(tree: &Node, root_path: &Path, target: &Path) -> Option<Node> {
    let parent = target.parent()?;
    let name = target.file_name()?.to_string_lossy();
    let dir = find(tree, root_path, parent)?;
    dir.children.iter().find(|c| eq_name(&c.name, &name)).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write(p: &Path, bytes: usize) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::File::create(p).unwrap().write_all(&vec![7u8; bytes]).unwrap();
    }

    #[test]
    fn sums_sizes_and_sorts() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("a/big.mp4"), 5000);
        write(&t.path().join("a/b/small.txt"), 10);
        write(&t.path().join("c.jpg"), 300);
        let p = Progress::default();
        let tree = scan(t.path(), &p);
        assert_eq!(tree.size, 5310);
        assert_eq!(tree.files, 3);
        assert_eq!(&*tree.children[0].name, "a");
        assert_eq!(p.files.load(Ordering::Relaxed), 3);

        let items = list_children(&tree, t.path(), &t.path().join("a")).unwrap();
        assert_eq!(items[0].name, "big.mp4");
        assert_eq!(items[0].category, Category::Video);
        assert!((items[0].share - 5000.0 / 5010.0).abs() < 1e-9);
        assert_eq!(items[1].category, Category::Folder);
    }

    #[test]
    fn remove_updates_sizes() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("a/b/x.bin"), 100);
        write(&t.path().join("a/y.bin"), 10);
        let mut tree = scan(t.path(), &Progress::default());
        assert!(remove(&mut tree, t.path(), &t.path().join("a/b/x.bin")));
        assert_eq!((tree.size, tree.files), (10, 1));
        assert_eq!(find(&tree, t.path(), &t.path().join("a/b")).unwrap().size, 0);
        assert!(!remove(&mut tree, t.path(), &t.path().join("nope")));
    }

    #[test]
    fn categories_count_whole_subtree() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("a/b/film.mp4"), 500);
        write(&t.path().join("a/foto.jpg"), 50);
        let tree = scan(t.path(), &Progress::default());
        assert_eq!(categories(&tree), vec![(Category::Video, 500), (Category::Image, 50)]);
    }

    #[test]
    fn insert_adds_sizes() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("a/x.bin"), 100);
        write(&t.path().join("b/y.bin"), 10);
        let mut tree = scan(t.path(), &Progress::default());
        let moved = take_copy(&tree, t.path(), &t.path().join("a/x.bin")).unwrap();
        assert!(remove(&mut tree, t.path(), &t.path().join("a/x.bin")));
        assert!(insert(&mut tree, t.path(), &t.path().join("b"), moved));
        assert_eq!(tree.size, 110);
        assert_eq!(find(&tree, t.path(), &t.path().join("b")).unwrap().size, 110);
    }

    #[test]
    fn cancel_stops_early() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("a/x.bin"), 10);
        let p = Progress::default();
        p.cancel.store(true, Ordering::Relaxed);
        assert_eq!(scan(t.path(), &p).size, 0);
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_symlinks() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("real/x.bin"), 100);
        std::os::unix::fs::symlink(t.path().join("real"), t.path().join("link")).unwrap();
        let tree = scan(t.path(), &Progress::default());
        assert_eq!(tree.size, 100);
    }
}
