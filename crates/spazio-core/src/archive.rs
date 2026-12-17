//! «Archivia su un disco esterno, con catalogo»: foto e video vecchi vanno su un
//! disco esterno, la copia viene controllata byte per byte, e un catalogo sul PC
//! ricorda dove sono finiti anche quando il disco è scollegato.

use crate::category::{Category, category_of};
use crate::scan::Node;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Cartella sul disco esterno.
pub const FOLDER: &str = "Archivio SpazioLibero";

#[derive(Debug, Clone, Serialize)]
pub struct CandFolder {
    pub folder: String,
    pub size: u64,
    pub count: u64,
    /// File più recente della cartella (secondi Unix).
    pub newest: u64,
    pub videos: u64,
    pub photos: u64,
    #[serde(skip)]
    pub files: Vec<(PathBuf, u64)>,
}

/// Parti del percorso che non sono file personali.
fn personal(p: &Path) -> bool {
    let s = p.to_string_lossy().to_lowercase().replace('/', "\\");
    s.contains("\\users\\") && !s.contains("\\appdata\\") && !s.contains("\\$recycle.bin")
}

/// Foto e video non modificati da almeno `older_days` giorni, raggruppati per cartella.
pub fn candidates(tree: &Node, root: &Path, older_days: u64, now: u64) -> Vec<CandFolder> {
    let limit = now.saturating_sub(older_days * 86_400);
    let mut by: HashMap<PathBuf, CandFolder> = HashMap::new();
    crate::scan::for_each_file(tree, root, &mut |p, n| {
        if n.cloud_bytes > 0 || n.modified == 0 || n.modified > limit || !personal(p) {
            return;
        }
        let cat = category_of(&n.name, false);
        let (photo, min) = match cat {
            Category::Image => (true, 300_000),
            Category::Video => (false, 5_000_000),
            _ => return,
        };
        if n.size < min {
            return;
        }
        let Some(dir) = p.parent() else { return };
        let e = by.entry(dir.to_path_buf()).or_insert_with(|| CandFolder {
            folder: dir.to_string_lossy().into_owned(),
            size: 0,
            count: 0,
            newest: 0,
            videos: 0,
            photos: 0,
            files: vec![],
        });
        e.size += n.size;
        e.count += 1;
        e.newest = e.newest.max(n.modified);
        if photo {
            e.photos += 1;
        } else {
            e.videos += 1;
        }
        e.files.push((p.to_path_buf(), n.size));
    });
    let mut v: Vec<CandFolder> = by.into_values().filter(|f| f.size >= 50_000_000).collect();
    v.sort_by(|a, b| b.size.cmp(&a.size));
    v
}

/// Percorso nell'archivio: toglie la lettera e "Users\<nome>\" (resta "Videos\2018\x.mp4").
pub fn archive_rel(src: &Path) -> PathBuf {
    // si separa a mano su \\ e / perché il percorso è sempre di Windows
    let text = src.to_string_lossy();
    let parts: Vec<String> = text.split(['\\', '/']).filter(|p| !p.is_empty() && !p.ends_with(':')).map(String::from).collect();
    let skip = if parts.first().is_some_and(|p| p.eq_ignore_ascii_case("users")) && parts.len() > 2 { 2 } else { 0 };
    parts[skip..].iter().collect()
}

fn hash_file(p: &Path) -> Option<[u8; 32]> {
    let mut f = fs::File::open(p).ok()?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Some(*h.finalize().as_bytes())
}

#[derive(Debug, Clone, Serialize)]
pub struct Copied {
    pub source: String,
    /// Percorso sul disco esterno, senza la lettera (es. "\\Archivio SpazioLibero\\Videos\\x.mp4").
    pub dest: String,
    pub size: u64,
    pub ok: bool,
    pub message: String,
}

/// Copia un file nell'archivio e controlla che la copia sia identica.
/// In caso di problemi toglie la copia: l'originale non viene mai toccato qui.
pub fn copy_verified(src: &Path, dest_root: &Path, on_bytes: &mut dyn FnMut(u64)) -> Copied {
    let rel = archive_rel(src);
    let mut target = dest_root.join(FOLDER).join(&rel);
    let size = fs::metadata(src).map(|m| m.len()).unwrap_or(0);
    let fail = |m: String| Copied { source: src.to_string_lossy().into_owned(), dest: String::new(), size, ok: false, message: m };
    if crate::cloud::path_is_cloud_only(src) {
        return fail("È solo su OneDrive".into());
    }
    // un file diverso con lo stesso nome è già nell'archivio: nome nuovo
    if target.exists() {
        if fs::metadata(&target).map(|m| m.len()).ok() == Some(size) && hash_file(&target) == hash_file(src) {
            on_bytes(size);
            return Copied { source: src.to_string_lossy().into_owned(), dest: strip_root(&target, dest_root), size, ok: true, message: "Già nell'archivio".into() };
        }
        let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        target = crate::mover::unique_target(target.parent().unwrap_or(dest_root), &name);
    }
    if let Some(parent) = target.parent() {
        if let Err(e) = fs::create_dir_all(parent) {
            return fail(format!("Impossibile creare la cartella: {e}"));
        }
    }
    if let Err(e) = fs::copy(src, &target) {
        let _ = fs::remove_file(&target);
        return fail(format!("Copia non riuscita: {e}"));
    }
    on_bytes(size);
    if hash_file(src).is_none() || hash_file(src) != hash_file(&target) {
        let _ = fs::remove_file(&target);
        return fail("La copia non è identica all'originale: l'originale resta dov'è.".into());
    }
    // stessa data di modifica dell'originale
    if let Ok(t) = fs::metadata(src).and_then(|m| m.modified()) {
        let _ = fs::File::options().write(true).open(&target).and_then(|f| f.set_modified(t));
    }
    Copied { source: src.to_string_lossy().into_owned(), dest: strip_root(&target, dest_root), size, ok: true, message: String::new() }
}

fn strip_root(p: &Path, root: &Path) -> String {
    format!("\\{}", p.strip_prefix(root).unwrap_or(p).to_string_lossy().trim_start_matches(['\\', '/']))
}

// ---------- Catalogo ----------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub name: String,
    /// Dove era sul PC.
    pub original: String,
    /// Dove è sul disco esterno, senza lettera.
    pub dest: String,
    pub size: u64,
    pub modified: u64,
    pub disk_label: String,
    pub disk_serial: u32,
    pub archived: u64,
    /// Nome del file dell'anteprima nella cartella del catalogo ("" se non c'è).
    #[serde(default)]
    pub thumb: String,
}

pub fn load(file: &Path) -> Vec<Entry> {
    fs::read_to_string(file).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn save(file: &Path, list: &[Entry]) {
    let tmp = file.with_extension("json.tmp");
    if fs::write(&tmp, serde_json::to_string(list).unwrap_or_default()).is_ok() {
        let _ = fs::rename(&tmp, file);
    }
}

/// Cerca nel catalogo: tutte le parole devono comparire nel nome o nei percorsi.
pub fn search<'a>(list: &'a [Entry], q: &str, limit: usize) -> Vec<&'a Entry> {
    let words: Vec<String> = q.split_whitespace().map(|w| w.to_lowercase()).collect();
    let mut out: Vec<&Entry> = list
        .iter()
        .filter(|e| {
            let hay = format!("{} {} {} {}", e.name, e.original, e.dest, e.disk_label).to_lowercase();
            words.iter().all(|w| hay.contains(w))
        })
        .collect();
    out.sort_by(|a, b| b.modified.cmp(&a.modified));
    out.truncate(limit);
    out
}

/// Anteprima piccola di una foto, salvata come .jpg nella cartella del catalogo.
pub fn make_thumb(src: &Path, dir: &Path) -> String {
    if category_of(&src.to_string_lossy(), false) != Category::Image || fs::metadata(src).map(|m| m.len() > 40_000_000).unwrap_or(true) {
        return String::new();
    }
    let Ok(img) = image::open(src) else { return String::new() };
    let name = format!("{}.jpg", &blake3::hash(src.to_string_lossy().as_bytes()).to_hex()[..16]);
    let _ = fs::create_dir_all(dir);
    if img.thumbnail(120, 120).to_rgb8().save_with_format(dir.join(&name), image::ImageFormat::Jpeg).is_ok() { name } else { String::new() }
}

/// L'anteprima salvata, pronta da mostrare ("" se non c'è).
pub fn thumb_data(dir: &Path, name: &str) -> String {
    use base64::Engine;
    if name.is_empty() || name.contains(['\\', '/']) {
        return String::new();
    }
    fs::read(dir.join(name)).map(|b| format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(b))).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, size: u64, modified: u64) -> Node {
        Node { name: name.into(), size, on_disk: size, cloud_bytes: 0, is_dir: false, modified, files: 1, children: vec![], unreadable: false }
    }
    fn dir(name: &str, children: Vec<Node>) -> Node {
        let size = children.iter().map(|c| c.size).sum();
        Node { name: name.into(), size, on_disk: size, cloud_bytes: 0, is_dir: true, modified: 0, files: 1, children, unreadable: false }
    }

    #[test]
    fn picks_old_personal_media() {
        let now = 2_000_000_000;
        let old = now - 800 * 86_400;
        let tree = dir(
            "C:\\",
            vec![
                dir("Users", vec![dir("Simone", vec![
                    dir("Videos", vec![dir("2018", vec![file("matrimonio.mp4", 60_000_000, old), file("nuovo.mp4", 80_000_000, now - 10)])]),
                    dir("AppData", vec![file("cache.mp4", 90_000_000, old)]),
                ])]),
                dir("Program Files", vec![file("demo.mp4", 90_000_000, old)]),
            ],
        );
        let c = candidates(&tree, Path::new("C:\\"), 365, now);
        assert_eq!(c.len(), 1, "{c:?}");
        assert_eq!(c[0].count, 1);
        assert_eq!(c[0].videos, 1);
        assert!(c[0].folder.ends_with("2018"));
    }

    #[test]
    fn rel_paths() {
        assert_eq!(archive_rel(Path::new("C:\\Users\\Simone\\Videos\\2018\\a.mp4")), PathBuf::from("Videos").join("2018").join("a.mp4"));
        assert_eq!(archive_rel(Path::new("D:\\Foto\\a.jpg")), PathBuf::from("Foto").join("a.jpg"));
    }

    #[test]
    fn copies_and_verifies() {
        let t = tempfile::tempdir().unwrap();
        let src_dir = t.path().join("Users/Simone/Videos");
        fs::create_dir_all(&src_dir).unwrap();
        let src = src_dir.join("festa.mp4");
        fs::write(&src, vec![5u8; 100_000]).unwrap();
        let ext = t.path().join("E");
        fs::create_dir_all(&ext).unwrap();
        let mut n = 0;
        let c = copy_verified(&src, &ext, &mut |b| n += b);
        assert!(c.ok, "{c:?}");
        assert_eq!(n, 100_000);
        assert!(src.exists(), "l'originale resta finché non lo toglie chi chiama");
        let copied = ext.join(c.dest.trim_start_matches('\\'));
        assert_eq!(fs::read(&copied).unwrap(), vec![5u8; 100_000]);
        // la seconda volta riconosce la copia già fatta
        let again = copy_verified(&src, &ext, &mut |_| {});
        assert!(again.ok && again.message.contains("Già"));
        // un file diverso con lo stesso nome non sovrascrive
        fs::write(&src, vec![6u8; 100_000]).unwrap();
        let other = copy_verified(&src, &ext, &mut |_| {});
        assert!(other.ok);
        assert_ne!(other.dest, c.dest);
        assert_eq!(fs::read(&copied).unwrap(), vec![5u8; 100_000]);
    }

    #[test]
    fn catalog_search() {
        let e = |name: &str, label: &str| Entry {
            name: name.into(),
            original: format!("C:\\Users\\S\\Videos\\2018\\{name}"),
            dest: format!("\\{FOLDER}\\Videos\\2018\\{name}"),
            size: 1,
            modified: 1,
            disk_label: label.into(),
            disk_serial: 7,
            archived: 1,
            thumb: String::new(),
        };
        let list = vec![e("matrimonio Luca.mp4", "Sandisk"), e("vacanze.mp4", "WD")];
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("catalogo.json");
        save(&f, &list);
        let back = load(&f);
        assert_eq!(back, list);
        assert_eq!(search(&back, "Matrimonio", 10).len(), 1);
        assert_eq!(search(&back, "2018 wd", 10)[0].name, "vacanze.mp4");
        assert!(search(&back, "compleanno", 10).is_empty());
    }
}
