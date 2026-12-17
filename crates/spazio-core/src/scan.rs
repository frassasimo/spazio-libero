//! Scansione di un disco o di una cartella: costruisce in memoria l'albero
//! con le dimensioni di ogni cartella. Solo lettura: non modifica nulla.

use rayon::prelude::*;
use serde::Serialize;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use crate::category::{Category, category_of};
use crate::cloud::{attrs_of, is_cloud_only};

/// Un file o una cartella nell'albero scansionato.
#[derive(Debug, Clone)]
pub struct Node {
    pub name: Box<str>,
    /// Dimensione dei file in byte (per le cartelle: somma di tutto il contenuto).
    pub size: u64,
    /// Spazio occupato davvero sul disco (i file solo nel cloud contano zero).
    pub on_disk: u64,
    /// Byte dei file che sono solo nel cloud (OneDrive "solo online").
    /// Per un file: uguale a `size` se è solo nel cloud, altrimenti 0.
    pub cloud_bytes: u64,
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
    /// Spazio sul disco trovato finora.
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

/// Come misurare lo spazio sul disco.
#[derive(Debug, Clone, Default)]
pub struct ScanOptions {
    /// Dimensione del cluster (1 = nessun arrotondamento).
    pub cluster: u64,
    /// Cartelle dove contare una volta sola i file con più nomi
    /// (collegamenti fisici). Di solito solo C:\Windows.
    pub link_dirs: Vec<PathBuf>,
}

impl ScanOptions {
    /// Impostazioni giuste per il disco che contiene `root`.
    pub fn for_root(root: &Path) -> Self {
        let windir = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("windir")).map(PathBuf::from);
        // Nei test le dimensioni restano esatte (l'arrotondamento ha il suo test).
        let cluster = if cfg!(test) { 1 } else { crate::disksize::cluster_size(root) };
        ScanOptions { cluster, link_dirs: windir.into_iter().collect() }
    }
}

struct Ctx<'a> {
    progress: &'a Progress,
    opts: &'a ScanOptions,
    /// File con più nomi già contati (disco, numero del file).
    seen_links: Mutex<HashSet<(u32, u64)>>,
}

/// Scansiona `root` e restituisce l'albero completo.
/// I collegamenti simbolici e le giunzioni non vengono seguiti, per evitare
/// cicli e per non contare due volte lo stesso spazio.
pub fn scan(root: &Path, progress: &Progress) -> Node {
    scan_with(root, progress, &ScanOptions::for_root(root))
}

pub fn scan_with(root: &Path, progress: &Progress, opts: &ScanOptions) -> Node {
    let name = root.to_string_lossy().into_owned().into_boxed_str();
    let modified = fs::metadata(root).map(|m| mtime_secs(&m)).unwrap_or(0);
    let ctx = Ctx { progress, opts, seen_links: Mutex::new(HashSet::new()) };
    let in_links = in_link_dir(root, opts);
    scan_dir(root, name, modified, in_links, &ctx)
}

fn in_link_dir(p: &Path, opts: &ScanOptions) -> bool {
    opts.link_dirs.iter().any(|d| crate::safety::is_under(p, d))
}

/// Spazio sul disco di un file. Restituisce (sul disco, solo nel cloud).
fn file_disk_size(path: &Path, md: &fs::Metadata, in_links: bool, ctx: &Ctx) -> (u64, bool) {
    let size = md.len();
    // Gli attributi arrivano con l'elenco della cartella: il file non viene aperto.
    let attrs = attrs_of(md);
    if is_cloud_only(attrs) {
        return (0, true);
    }
    let mut physical = size;
    if crate::disksize::needs_compressed_size(attrs) {
        if let Some(c) = crate::disksize::compressed_size(path) {
            physical = c.min(size);
        }
    }
    if in_links {
        if let Some((key, links)) = crate::disksize::link_info(path) {
            if links > 1 && !ctx.seen_links.lock().unwrap().insert(key) {
                return (0, false); // già contato con un altro nome
            }
        }
    }
    (crate::disksize::round_up(physical, ctx.opts.cluster), false)
}

fn scan_dir(path: &Path, name: Box<str>, modified: u64, in_links: bool, ctx: &Ctx) -> Node {
    let progress = ctx.progress;
    let mut node = Node {
        name,
        size: 0,
        on_disk: 0,
        cloud_bytes: 0,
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
            let (on_disk, cloud) = file_disk_size(&entry.path(), &md, in_links, ctx);
            let cloud_bytes = if cloud { size } else { 0 };
            progress.files.fetch_add(1, Ordering::Relaxed);
            progress.bytes.fetch_add(on_disk, Ordering::Relaxed);
            node.size += size;
            node.on_disk += on_disk;
            node.cloud_bytes += cloud_bytes;
            node.files += 1;
            node.children.push(Node {
                name,
                size,
                on_disk,
                cloud_bytes,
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
        .map(|(p, n, m)| {
            let links = in_links || in_link_dir(&p, ctx.opts);
            scan_dir(&p, n, m, links, ctx)
        })
        .collect();
    for d in dirs {
        node.size += d.size;
        node.on_disk += d.on_disk;
        node.cloud_bytes += d.cloud_bytes;
        node.files += d.files;
        node.children.push(d);
    }
    sort_children(&mut node.children);
    node
}

/// Ordine delle tessere: prima chi occupa più spazio sul disco, poi la dimensione dei file.
pub fn sort_children(children: &mut [Node]) {
    children.sort_unstable_by(|a, b| b.on_disk.cmp(&a.on_disk).then(b.size.cmp(&a.size)));
}

/// Vista di un elemento, pronta per l'interfaccia.
#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub on_disk: u64,
    pub cloud_bytes: u64,
    pub is_dir: bool,
    pub modified: u64,
    pub files: u64,
    pub category: Category,
    /// Quota dello spazio sul disco della cartella genitore, da 0 a 1.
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
    let total = node.on_disk.max(1) as f64;
    Some(
        node.children
            .iter()
            .map(|c| Item {
                name: c.name.to_string(),
                path: dir.join(&*c.name).to_string_lossy().into_owned(),
                size: c.size,
                on_disk: c.on_disk,
                cloud_bytes: c.cloud_bytes,
                is_dir: c.is_dir,
                modified: c.modified,
                files: c.files,
                category: category_of(&c.name, c.is_dir),
                share: c.on_disk as f64 / total,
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
                *acc.entry(category_of(&c.name, false)).or_default() += c.on_disk;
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
    fn go(node: &mut Node, parts: &[String]) -> Option<Sizes> {
        let (first, rest) = parts.split_first()?;
        let idx = node.children.iter().position(|c| eq_name(&c.name, first))?;
        let removed = if rest.is_empty() {
            Sizes::of(&node.children.remove(idx))
        } else {
            let child = &mut node.children[idx];
            if !child.is_dir {
                return None;
            }
            go(child, rest)?
        };
        removed.sub_from(node);
        sort_children(&mut node.children);
        Some(removed)
    }
    go(tree, &parts).is_some()
}

/// Le dimensioni di un nodo, da togliere o aggiungere alle cartelle che lo contengono.
#[derive(Clone, Copy)]
struct Sizes {
    size: u64,
    on_disk: u64,
    cloud: u64,
    files: u64,
}

impl Sizes {
    fn of(n: &Node) -> Self {
        Sizes { size: n.size, on_disk: n.on_disk, cloud: n.cloud_bytes, files: n.files }
    }
    fn sub_from(self, n: &mut Node) {
        n.size -= self.size;
        n.on_disk -= self.on_disk;
        n.cloud_bytes -= self.cloud;
        n.files -= self.files;
    }
    fn add_to(self, n: &mut Node) {
        n.size += self.size;
        n.on_disk += self.on_disk;
        n.cloud_bytes += self.cloud;
        n.files += self.files;
    }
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
        let sizes = Sizes::of(&node);
        let ok = match parts.split_first() {
            None => {
                n.children.push(node);
                sort_children(&mut n.children);
                true
            }
            Some((first, rest)) => match n.children.iter_mut().find(|c| c.is_dir && eq_name(&c.name, first)) {
                Some(child) => go(child, rest, node),
                None => false,
            },
        };
        if ok {
            sizes.add_to(n);
            sort_children(&mut n.children);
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

/// Nei test: trasforma un file dell'albero in un file "solo nel cloud"
/// (come farebbe OneDrive), aggiornando le cartelle che lo contengono.
#[cfg(test)]
pub(crate) fn mark_cloud(tree: &mut Node, root: &Path, file: &Path) {
    let mut n = take_copy(tree, root, file).expect("file nell'albero");
    assert!(remove(tree, root, file));
    n.cloud_bytes = n.size;
    n.on_disk = 0;
    assert!(insert(tree, root, file.parent().unwrap(), n));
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
    fn cloud_files_take_no_disk_space() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("OneDrive/Foto/a.jpg"), 4000);
        write(&t.path().join("OneDrive/Foto/b.jpg"), 1000);
        write(&t.path().join("Video/film.mp4"), 3000);
        let mut tree = scan(t.path(), &Progress::default());
        assert_eq!((tree.size, tree.on_disk), (8000, 8000));
        mark_cloud(&mut tree, t.path(), &t.path().join("OneDrive/Foto/a.jpg"));
        assert_eq!((tree.size, tree.on_disk, tree.cloud_bytes), (8000, 4000, 4000));
        // Video (3000 sul disco) ora viene prima di OneDrive (1000 sul disco, 5000 di file).
        let items = list_children(&tree, t.path(), t.path()).unwrap();
        assert_eq!(items[0].name, "Video");
        assert_eq!((items[1].size, items[1].on_disk, items[1].cloud_bytes), (5000, 1000, 4000));
        assert!((items[0].share - 0.75).abs() < 1e-9);
    }

    #[test]
    fn rounds_to_clusters() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("a.txt"), 10);
        write(&t.path().join("b.bin"), 5000);
        let o = ScanOptions { cluster: 4096, link_dirs: vec![] };
        let tree = scan_with(t.path(), &Progress::default(), &o);
        assert_eq!(tree.size, 5010);
        assert_eq!(tree.on_disk, 4096 + 8192);
    }

    #[test]
    fn hard_links_counted_once_only_in_link_dirs() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("Windows/WinSxS/x.dll"), 3000);
        fs::create_dir_all(t.path().join("Windows/System32")).unwrap();
        fs::hard_link(t.path().join("Windows/WinSxS/x.dll"), t.path().join("Windows/System32/x.dll")).unwrap();
        let p = Progress::default();
        let o = ScanOptions { cluster: 1, link_dirs: vec![t.path().join("Windows")] };
        let tree = scan_with(t.path(), &p, &o);
        assert_eq!((tree.size, tree.on_disk), (6000, 3000));
        // Fuori dalle cartelle indicate si conta come prima (nessuna apertura in più).
        let o = ScanOptions { cluster: 1, link_dirs: vec![] };
        assert_eq!(scan_with(t.path(), &p, &o).on_disk, 6000);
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
