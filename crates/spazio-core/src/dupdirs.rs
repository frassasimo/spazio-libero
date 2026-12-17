//! Cartelle intere copiate due volte su dischi diversi (es. "Foto 2019" su C: e su D:).
//! Si confrontano le analisi già fatte: stessi nomi e stesse dimensioni di tutto il
//! contenuto. Poi si controlla un campione dei file per essere sicuri che siano uguali.
//! Non si toglie mai l'ultima copia, e si chiede sempre se è un backup voluto.

use crate::scan::Node;
use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Le cartelle più piccole non valgono la fatica.
pub const MIN_SIZE: u64 = 300_000_000;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Copy {
    pub path: String,
    pub drive: String,
    pub modified: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DirDup {
    pub name: String,
    pub size: u64,
    pub files: u64,
    pub copies: Vec<Copy>,
    /// Il campione di file letti è identico in tutte le copie.
    pub verified: bool,
}

fn drive_of(p: &Path) -> String {
    crate::programs::drive_of(&p.to_string_lossy()).unwrap_or_default()
}

/// Impronta della cartella: nomi, tipi e dimensioni di tutto il contenuto.
/// Registra in `out` le cartelle abbastanza grandi.
fn sig(node: &Node, path: &Path, out: &mut HashMap<u64, Vec<(PathBuf, u64, u64, u64)>>) -> u64 {
    let mut parts: Vec<(String, bool, u64, u64)> = node
        .children
        .iter()
        .map(|c| {
            let s = if c.is_dir { sig(c, &path.join(&*c.name), out) } else { 0 };
            (c.name.to_lowercase(), c.is_dir, c.size, s)
        })
        .collect();
    parts.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut h);
    node.size.hash(&mut h);
    let s = h.finish();
    // I file solo online non occupano spazio: toglierli non libera niente.
    // Una cartella che contiene solo un'altra cartella: si mostra quella dentro (più chiara).
    let wrapper = node.children.len() == 1 && node.children[0].is_dir;
    if node.size >= MIN_SIZE && node.files > 0 && node.cloud_bytes == 0 && !node.unreadable && !wrapper {
        out.entry(s).or_default().push((path.to_path_buf(), node.size, node.files, node.modified));
    }
    s
}

fn under(p: &Path, root: &Path) -> bool {
    crate::safety::is_under(p, root)
}

/// Cerca le cartelle uguali su dischi diversi in tutte le analisi.
pub fn find(trees: &[(&Path, &Node)]) -> Vec<DirDup> {
    let mut by_sig: HashMap<u64, Vec<(PathBuf, u64, u64, u64)>> = HashMap::new();
    for (root, node) in trees {
        sig(node, root, &mut by_sig);
    }
    let mut groups: Vec<DirDup> = Vec::new();
    for (_, mut v) in by_sig {
        // la stessa cartella in due analisi (disco intero e una sua cartella) conta una volta
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v.dedup_by(|a, b| a.0.to_string_lossy().eq_ignore_ascii_case(&b.0.to_string_lossy()));
        let mut drives: Vec<String> = v.iter().map(|x| drive_of(&x.0)).collect();
        drives.sort();
        drives.dedup();
        if v.len() < 2 || drives.len() < 2 {
            continue;
        }
        let (size, files) = (v[0].1, v[0].2);
        let name = v[0].0.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        groups.push(DirDup {
            name,
            size,
            files,
            copies: v.iter().map(|x| Copy { path: x.0.to_string_lossy().into_owned(), drive: drive_of(&x.0), modified: x.3 }).collect(),
            verified: false,
        });
    }
    // dalle più grandi; le sottocartelle di una copia già trovata non si ripetono
    let depth = |g: &DirDup| g.copies.iter().map(|c| Path::new(&c.path).components().count()).min().unwrap_or(0);
    groups.sort_by(|a, b| b.size.cmp(&a.size).then(depth(a).cmp(&depth(b))).then(a.name.cmp(&b.name)));
    let mut taken: Vec<PathBuf> = Vec::new();
    groups.retain(|g| {
        let inside = g.copies.iter().all(|c| taken.iter().any(|t| under(Path::new(&c.path), t)));
        if !inside {
            taken.extend(g.copies.iter().map(|c| PathBuf::from(&c.path)));
        }
        !inside
    });
    groups
}

/// Impronta veloce di un file: dimensione, primi e ultimi 64 KB.
fn file_print(p: &Path) -> Option<[u8; 32]> {
    let mut f = fs::File::open(p).ok()?;
    let len = f.metadata().ok()?.len();
    let mut h = blake3::Hasher::new();
    h.update(&len.to_le_bytes());
    let mut buf = vec![0u8; 64 * 1024];
    let n = f.read(&mut buf).ok()?;
    h.update(&buf[..n]);
    if len > buf.len() as u64 * 2 {
        f.seek(SeekFrom::End(-(buf.len() as i64))).ok()?;
        let n = f.read(&mut buf).ok()?;
        h.update(&buf[..n]);
    }
    Some(*h.finalize().as_bytes())
}

/// I file più grandi della cartella (percorsi relativi), per il controllo a campione.
fn largest_files(dir: &Path, n: usize) -> Vec<(PathBuf, u64)> {
    let mut all = Vec::new();
    fn walk(base: &Path, d: &Path, all: &mut Vec<(PathBuf, u64)>) {
        let Ok(rd) = fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                walk(base, &e.path(), all);
            } else if let Ok(md) = e.metadata() {
                if crate::cloud::is_cloud_only(crate::cloud::attrs_of(&md)) {
                    continue;
                }
                if let Ok(rel) = e.path().strip_prefix(base) {
                    all.push((rel.to_path_buf(), md.len()));
                }
            }
        }
    }
    walk(dir, dir, &mut all);
    all.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    all.truncate(n);
    all
}

/// Controlla che le copie siano davvero uguali: stessi file più grandi, stesso contenuto
/// all'inizio e alla fine. Non legge i file solo online.
pub fn verify(copies: &[&Path]) -> bool {
    let Some(first) = copies.first() else { return false };
    if copies.len() < 2 || copies.iter().any(|c| !c.is_dir()) {
        return false;
    }
    let sample = largest_files(first, 24);
    if sample.is_empty() {
        return false;
    }
    sample.iter().all(|(rel, size)| {
        let a = file_print(&first.join(rel));
        a.is_some()
            && copies[1..].iter().all(|c| {
                let p = c.join(rel);
                fs::metadata(&p).map(|m| m.len() == *size).unwrap_or(false) && file_print(&p) == a
            })
    })
}

/// Quale copia togliere: quella sul disco più pieno (in percentuale).
/// `fill` dà la percentuale occupata di un disco. Restituisce l'indice in `copies`.
pub fn suggest_remove(copies: &[Copy], fill: &dyn Fn(&str) -> f64) -> usize {
    copies
        .iter()
        .enumerate()
        .max_by(|a, b| fill(&a.1.drive).partial_cmp(&fill(&b.1.drive)).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(i, _)| i)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, size: u64) -> Node {
        Node { name: name.into(), size, on_disk: size, cloud_bytes: 0, is_dir: false, modified: 0, files: 1, children: vec![], unreadable: false }
    }
    fn dir(name: &str, children: Vec<Node>) -> Node {
        let size = children.iter().map(|c| c.size).sum();
        let files = children.iter().map(|c| c.files).sum();
        Node { name: name.into(), size, on_disk: size, cloud_bytes: 0, is_dir: true, modified: 0, files, children, unreadable: false }
    }
    fn photos() -> Node {
        dir("Foto 2019", vec![file("a.jpg", 200_000_000), dir("Mare", vec![file("b.jpg", 250_000_000)])])
    }

    #[test]
    fn finds_whole_folder_on_two_drives() {
        let c = dir("C:\\", vec![dir("Users", vec![photos()])]);
        let d = dir("D:\\", vec![dir("Backup", vec![photos()]), dir("Altro", vec![file("x.bin", 400_000_000)])]);
        let g = find(&[(Path::new("C:\\"), &c), (Path::new("D:\\"), &d)]);
        assert_eq!(g.len(), 1, "{g:?}");
        assert_eq!(g[0].name, "Foto 2019");
        assert_eq!(g[0].size, 450_000_000);
        assert_eq!(g[0].copies.len(), 2);
        let drives: Vec<_> = g[0].copies.iter().map(|c| c.drive.as_str()).collect();
        assert!(drives.contains(&"C:\\") && drives.contains(&"D:\\"));
        // un file con lo stesso nome ma dimensione diversa rompe l'uguaglianza
        let mut other = photos();
        other.children[0].size += 1;
        other.size += 1;
        let d2 = dir("D:\\", vec![other]);
        assert!(find(&[(Path::new("C:\\"), &c), (Path::new("D:\\"), &d2)]).is_empty());
    }

    #[test]
    fn same_drive_or_same_folder_twice_is_not_a_dup() {
        let c = dir("C:\\", vec![dir("A", vec![photos()]), dir("B", vec![photos()])]);
        assert!(find(&[(Path::new("C:\\"), &c)]).is_empty());
        // la stessa cartella vista da due analisi diverse
        let users = dir("Users", vec![photos()]);
        let c2 = dir("C:\\", vec![users.clone()]);
        assert!(find(&[(Path::new("C:\\"), &c2), (Path::new("C:\\Users"), &users)]).is_empty());
    }

    #[test]
    fn verify_reads_content() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("C/Foto"), t.path().join("D/Foto"));
        for d in [&a, &b] {
            fs::create_dir_all(d.join("Mare")).unwrap();
            fs::write(d.join("Mare/b.jpg"), vec![7u8; 300_000]).unwrap();
            fs::write(d.join("a.jpg"), vec![1u8; 1000]).unwrap();
        }
        assert!(verify(&[&a, &b]));
        // stessa dimensione, contenuto diverso
        fs::write(b.join("Mare/b.jpg"), vec![8u8; 300_000]).unwrap();
        assert!(!verify(&[&a, &b]));
        // una copia sparita: mai togliere l'ultima
        fs::remove_dir_all(&b).unwrap();
        assert!(!verify(&[&a, &b]));
    }

    #[test]
    fn removes_from_fullest_drive() {
        let copies = vec![
            Copy { path: "C:\\Foto".into(), drive: "C:\\".into(), modified: 0 },
            Copy { path: "D:\\Foto".into(), drive: "D:\\".into(), modified: 0 },
        ];
        let fill = |d: &str| if d == "C:\\" { 94.0 } else { 36.0 };
        assert_eq!(suggest_remove(&copies, &fill), 0);
    }
}
