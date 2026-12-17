//! «Scansione lampo»: con l'amministratore, su un disco NTFS intero, legge
//! direttamente l'indice dei file ($MFT) invece di aprire ogni cartella
//! (come WizTree). Se qualcosa non va si torna alla scansione normale.
//! Poi il registro delle modifiche (USN) dice cosa sta cambiando adesso.

use crate::scan::{Node, Progress};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::Ordering;

/// Un file come lo descrive l'indice del disco.
#[derive(Debug, Clone)]
pub struct Flat {
    pub num: u64,
    pub parent: u64,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub attrs: u32,
    pub modified: u64,
}

/// Numero del record della cartella principale del disco in NTFS.
pub const ROOT: u64 = 5;

/// Costruisce l'albero a partire dall'elenco piatto. `root` è il percorso del disco
/// (es. "C:\\"), `cluster` la dimensione del cluster per lo spazio sul disco.
/// I record senza una cartella madre raggiungibile (file interni di NTFS) restano fuori.
pub fn build(root: &Path, flats: Vec<Flat>, cluster: u64, progress: &Progress) -> Node {
    let mut kids: HashMap<u64, Vec<usize>> = HashMap::with_capacity(flats.len() / 4);
    for (i, f) in flats.iter().enumerate() {
        if f.num != ROOT && f.num != f.parent {
            kids.entry(f.parent).or_default().push(i);
        }
    }
    let modified = flats.iter().find(|f| f.num == ROOT).map(|f| f.modified).unwrap_or(0);
    let mut visited = vec![false; flats.len()];
    let mut node = make_dir(root.to_string_lossy().into_owned(), modified, ROOT, root, &flats, &kids, &mut visited, cluster, progress, 0);
    node.name = root.to_string_lossy().into_owned().into_boxed_str();
    node
}

#[allow(clippy::too_many_arguments)]
fn make_dir(
    name: String,
    modified: u64,
    num: u64,
    path: &Path,
    flats: &[Flat],
    kids: &HashMap<u64, Vec<usize>>,
    visited: &mut [bool],
    cluster: u64,
    progress: &Progress,
    depth: usize,
) -> Node {
    let mut children = Vec::new();
    if depth < 256 {
        for &i in kids.get(&num).map(|v| v.as_slice()).unwrap_or(&[]) {
            if visited[i] {
                continue; // protezione da cicli in un indice rovinato
            }
            visited[i] = true;
            let f = &flats[i];
            let p = path.join(&f.name);
            if f.is_dir {
                // i collegamenti (giunzioni) non si seguono, come nella scansione normale
                if f.attrs & crate::disksize::REPARSE != 0 {
                    continue;
                }
                children.push(make_dir(f.name.clone(), f.modified, f.num, &p, flats, kids, visited, cluster, progress, depth + 1));
            } else {
                children.push(make_file(f, &p, cluster, progress));
            }
        }
    }
    crate::scan::sort_children(&mut children);
    Node {
        name: name.into_boxed_str(),
        size: children.iter().map(|c| c.size).sum(),
        on_disk: children.iter().map(|c| c.on_disk).sum(),
        cloud_bytes: children.iter().map(|c| c.cloud_bytes).sum(),
        is_dir: true,
        modified: children.iter().map(|c| c.modified).max().unwrap_or(0).max(modified),
        files: children.iter().map(|c| c.files).sum(),
        children,
        unreadable: false,
    }
}

fn make_file(f: &Flat, path: &Path, cluster: u64, progress: &Progress) -> Node {
    let cloud = crate::cloud::is_cloud_only(f.attrs);
    let mut on_disk = if cloud { 0 } else { crate::disksize::round_up(f.size, cluster) };
    if !cloud && crate::disksize::needs_compressed_size(f.attrs) {
        if let Some(c) = crate::disksize::compressed_size(path) {
            on_disk = c.min(on_disk);
        }
    }
    progress.files.fetch_add(1, Ordering::Relaxed);
    progress.bytes.fetch_add(on_disk, Ordering::Relaxed);
    Node {
        name: f.name.clone().into_boxed_str(),
        size: f.size,
        on_disk,
        cloud_bytes: if cloud { f.size } else { 0 },
        is_dir: false,
        modified: f.modified,
        files: 1,
        children: vec![],
        unreadable: false,
    }
}

/// true se `root` è un disco intero ("C:\\"): la scansione lampo vale solo lì.
pub fn is_volume_root(root: &Path) -> bool {
    let s = root.to_string_lossy();
    let b = s.as_bytes();
    (b.len() == 3 && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')) || (b.len() == 2 && b[1] == b':')
}

/// Legge l'indice del disco. Serve l'amministratore e un disco NTFS.
#[cfg(windows)]
pub fn read_volume(root: &Path, progress: &Progress) -> Result<Vec<Flat>, String> {
    use ntfs_reader::{MftScan, Volume};
    if !is_volume_root(root) {
        return Err("Solo per un disco intero".into());
    }
    let letter = root.to_string_lossy().chars().next().unwrap_or('C');
    let vol = Volume::new(format!("\\\\.\\{letter}:")).map_err(|e| e.to_string())?;
    let mut scan = MftScan::new(vol).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    while let Some(chunk) = scan.next_chunk().map_err(|e| e.to_string())? {
        if progress.cancel.load(Ordering::Relaxed) {
            return Err("Annullata".into());
        }
        for file in chunk.files() {
            if file.is_deleted() || file.is_extension() {
                continue;
            }
            let Some(name) = file.best_name() else { continue };
            let si = file.standard_information();
            let is_dir = file.is_directory();
            let size = if is_dir { 0 } else { file.data_streams().find(|s| s.name.is_none()).map(|s| s.size).unwrap_or(0) };
            out.push(Flat {
                num: file.number(),
                parent: name.parent_number(),
                name: name.to_os_string().to_string_lossy().into_owned(),
                is_dir,
                size,
                attrs: si.as_ref().map(|s| s.file_attributes()).unwrap_or(0),
                modified: si.map(|s| s.modified().unix_timestamp().max(0) as u64).unwrap_or(0),
            });
            if out.len() % 4096 == 0 {
                progress.files.store(out.len() as u64, Ordering::Relaxed);
            }
        }
    }
    progress.files.store(0, Ordering::Relaxed);
    Ok(out)
}

#[cfg(not(windows))]
pub fn read_volume(_root: &Path, _progress: &Progress) -> Result<Vec<Flat>, String> {
    Err("Solo su Windows".into())
}

/// Scansione lampo completa: indice del disco -> albero. Err se non si può (si usa quella normale).
pub fn scan(root: &Path, progress: &Progress) -> Result<Node, String> {
    let flats = read_volume(root, progress)?;
    if flats.len() < 10 {
        return Err("Indice vuoto".into());
    }
    let cluster = crate::disksize::cluster_size(root);
    Ok(build(root, flats, cluster, progress))
}

// ---------- Cosa sta cambiando adesso (registro USN) ----------

/// Raggruppa i file toccati di recente per cartella e somma le loro dimensioni attuali.
/// `touched` sono percorsi completi; restituisce (cartella, byte) dalla più grande.
pub fn busiest(touched: &[(String, u64)], depth: usize) -> Vec<(String, u64)> {
    let mut by: HashMap<String, u64> = HashMap::new();
    for (p, size) in touched {
        let parts: Vec<&str> = p.split(['\\', '/']).filter(|s| !s.is_empty()).collect();
        if parts.len() < 2 {
            continue;
        }
        let n = depth.min(parts.len() - 1).max(1);
        *by.entry(parts[..n].join("\\")).or_default() += size;
    }
    let mut v: Vec<(String, u64)> = by.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}

/// Segue il registro delle modifiche di un disco: a ogni chiamata di `poll`
/// restituisce i file creati o ingranditi dall'ultima volta (percorso completo).
#[cfg(windows)]
pub struct Watcher {
    journal: ntfs_reader::Journal,
}

#[cfg(windows)]
impl Watcher {
    pub fn new(root: &Path) -> Result<Self, String> {
        use ntfs_reader::{Journal, JournalOptions, NextUsn, Reason, Volume};
        let letter = root.to_string_lossy().chars().next().unwrap_or('C');
        let vol = Volume::new(format!("\\\\.\\{letter}:")).map_err(|e| e.to_string())?;
        let opts = JournalOptions {
            reason_mask: Reason::FILE_CREATE | Reason::DATA_EXTEND | Reason::DATA_OVERWRITE | Reason::CLOSE,
            next_usn: NextUsn::Next,
            ..Default::default()
        };
        Ok(Watcher { journal: Journal::new(vol, opts).map_err(|e| e.to_string())? })
    }

    /// File toccati dall'ultima chiamata (senza ripetizioni).
    pub fn poll(&mut self) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        for _ in 0..64 {
            let Ok(r) = self.journal.read() else { break };
            for rec in &r.records {
                if rec.file_attributes & 0x10 != 0 {
                    continue; // cartelle
                }
                if let Some(p) = self.journal.resolve_path(rec) {
                    if !out.contains(&p) {
                        out.push(p);
                    }
                }
            }
            if r.caught_up {
                break;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(num: u64, parent: u64, name: &str, is_dir: bool, size: u64) -> Flat {
        Flat { num, parent, name: name.into(), is_dir, size, attrs: 0, modified: num }
    }

    #[test]
    fn builds_tree_from_index() {
        let flats = vec![
            f(ROOT, ROOT, ".", true, 0),
            f(30, ROOT, "Users", true, 0),
            f(31, 30, "Simone", true, 0),
            f(32, 31, "video.mp4", false, 5000),
            f(33, 31, "nota.txt", false, 10),
            f(34, ROOT, "pagefile.sys", false, 8000),
            f(35, 11, "$UsnJrnl", false, 99999), // dentro $Extend (record interno): resta fuori
            {
                let mut j = f(36, ROOT, "Giunzione", true, 0);
                j.attrs = crate::disksize::REPARSE;
                j
            },
            f(37, 36, "non-contare.bin", false, 7777),
        ];
        let p = Progress::default();
        let t = build(Path::new("C:\\"), flats, 4096, &p);
        assert_eq!(&*t.name, "C:\\");
        assert_eq!(t.size, 13010);
        assert_eq!(t.files, 3);
        // arrotondato ai cluster: 8192 + 8192 + 4096
        assert_eq!(t.on_disk, 8192 + 8192 + 4096);
        assert_eq!(&*t.children[0].name, "Users"); // il più pesante sul disco in cima (12 KB contro 8 KB)
        let users = t.children.iter().find(|c| &*c.name == "Users").unwrap();
        assert_eq!(users.children[0].children.len(), 2);
        assert_eq!(p.files.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn cloud_files_and_cycles() {
        let mut cloud = f(40, ROOT, "online.docx", false, 3000);
        cloud.attrs = 0x0040_0000;
        // due cartelle che si contengono a vicenda (indice rovinato) non mandano in loop
        let flats = vec![f(ROOT, ROOT, ".", true, 0), cloud, f(50, 51, "A", true, 0), f(51, 50, "B", true, 0)];
        let t = build(Path::new("D:\\"), flats, 4096, &Progress::default());
        assert_eq!(t.on_disk, 0);
        assert_eq!(t.cloud_bytes, 3000);
        assert_eq!(t.children.len(), 1);
    }

    #[test]
    fn volume_roots_and_busiest() {
        assert!(is_volume_root(Path::new("C:\\")));
        assert!(is_volume_root(Path::new("D:")));
        assert!(!is_volume_root(Path::new("C:\\Users")));
        let t = vec![
            ("C:\\Users\\S\\Downloads\\a.iso".to_string(), 2_000_000_000),
            ("C:\\Users\\S\\Downloads\\b.zip".to_string(), 100_000_000),
            ("C:\\Windows\\Temp\\x.tmp".to_string(), 50_000_000),
        ];
        let b = busiest(&t, 4);
        assert_eq!(b[0], ("C:\\Users\\S\\Downloads".to_string(), 2_100_000_000));
        assert_eq!(b[1].0, "C:\\Windows\\Temp");
    }
}
