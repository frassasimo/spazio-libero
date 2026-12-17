//! «Comprimi invece di cancellare»: la compressione già presente in Windows
//! (compact /EXE:XPRESS8K, la stessa di CompactGUI) su giochi e programmi.
//! I file restano usabili come prima; Windows li decomprime al volo quando servono.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// I file più piccoli di così non guadagnano niente (Windows lavora a blocchi di 8 KB).
const MIN_FILE: u64 = 8 * 1024;
const CHUNK: usize = 8 * 1024;
const CLUSTER: u64 = 4096;
/// Quanti byte leggere al massimo per la stima.
const SAMPLE_BUDGET: u64 = 64 * 1024 * 1024;
/// Quanti file campionare al massimo (i più grandi).
const SAMPLE_FILES: usize = 4000;
/// Sopra questa quantità di file nuovi non compressi la pulizia automatica ricomprime.
pub const RECOMPRESS_MIN: u64 = 500_000_000;

/// Estensioni già compresse: comprimerle non serve.
const PACKED: &[&str] = &[
    "zip", "7z", "rar", "gz", "xz", "zst", "cab", "jpg", "jpeg", "png", "webp", "gif", "mp4", "mkv", "avi", "mov", "webm", "mp3", "ogg", "opus",
    "flac", "aac", "m4a", "bik", "bk2", "usm", "wem", "xwm", "msi",
];

#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    pub size: u64,
    pub on_disk: u64,
    pub files: u64,
    /// File da 8 KB in su non ancora compressi (per sapere se un aggiornamento li ha "scompressi").
    pub plain: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Estimate {
    pub size: u64,
    pub on_disk: u64,
    /// Spazio stimato dopo la compressione.
    pub after: u64,
    /// Usa DirectStorage: meglio non comprimere.
    pub direct_storage: bool,
}

struct FileInfo {
    path: PathBuf,
    size: u64,
    on_disk: u64,
    compressed: bool,
}

fn packed(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| PACKED.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

fn walk(dir: &Path, out: &mut Vec<FileInfo>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            walk(&e.path(), out);
            continue;
        }
        let Ok(md) = e.metadata() else { continue };
        let attrs = crate::cloud::attrs_of(&md);
        if crate::cloud::is_cloud_only(attrs) {
            continue;
        }
        let size = md.len();
        let mut on_disk = crate::disksize::round_up(size, CLUSTER);
        let mut compressed = false;
        if crate::disksize::needs_compressed_size(attrs) {
            if let Some(c) = crate::disksize::compressed_size(&e.path()) {
                if c < size {
                    compressed = true;
                    on_disk = c;
                }
            }
        }
        out.push(FileInfo { path: e.path(), size, on_disk, compressed });
    }
}

/// Quanto occupa ora la cartella e quanto è già compressa.
pub fn status(dir: &Path) -> Status {
    let mut files = Vec::new();
    walk(dir, &mut files);
    let mut s = Status::default();
    for f in &files {
        s.size += f.size;
        s.on_disk += f.on_disk;
        s.files += 1;
        if !f.compressed && f.size >= MIN_FILE && !packed(&f.path) {
            s.plain += f.size;
        }
    }
    s
}

/// Byte stimati per un blocco da 8 KB dopo la compressione. Windows (WOF) mette i
/// blocchi compressi uno dopo l'altro, quindi si arrotonda solo il totale del file.
/// LZ4 comprime un po' meno di XPRESS8K: la stima è prudente.
fn chunk_after(chunk: &[u8]) -> u64 {
    (lz4_flex::compress(chunk).len() as u64).min(chunk.len() as u64)
}

/// Rapporto (dopo/prima) di un file, leggendo `want` byte a blocchi sparsi.
fn file_ratio(path: &Path, size: u64, want: u64) -> Option<f64> {
    let mut f = fs::File::open(path).ok()?;
    let n = (want / CHUNK as u64).clamp(1, 512);
    let mut buf = vec![0u8; CHUNK];
    let (mut before, mut after) = (0u64, 0u64);
    for i in 0..n {
        let off = size.saturating_sub(CHUNK as u64) * i / if n > 1 { n - 1 } else { 1 };
        f.seek(SeekFrom::Start(off)).ok()?;
        let got = f.read(&mut buf).ok()?;
        if got == 0 {
            break;
        }
        before += got as u64;
        after += chunk_after(&buf[..got]);
    }
    (before > 0).then(|| after as f64 / before as f64)
}

/// Stima quanto spazio si libera comprimendo la cartella. Legge solo un campione
/// (al massimo 64 MB), non modifica niente.
pub fn estimate(dir: &Path) -> Estimate {
    let mut files = Vec::new();
    walk(dir, &mut files);
    let mut e = Estimate { direct_storage: has_direct_storage(dir), ..Default::default() };
    let mut todo: Vec<&FileInfo> = Vec::new();
    for f in &files {
        e.size += f.size;
        e.on_disk += f.on_disk;
        if f.compressed || f.size < MIN_FILE || packed(&f.path) {
            e.after += f.on_disk;
        } else {
            todo.push(f);
        }
    }
    todo.sort_by(|a, b| b.size.cmp(&a.size));
    let todo_total: u64 = todo.iter().map(|f| f.size).sum();
    let (mut ratio_sum, mut ratio_w) = (0f64, 0f64);
    let mut rest = 0u64;
    for (i, f) in todo.iter().enumerate() {
        if i >= SAMPLE_FILES {
            rest += f.on_disk;
            continue;
        }
        let want = if todo_total > 0 { (SAMPLE_BUDGET as f64 * f.size as f64 / todo_total as f64) as u64 } else { 0 };
        match file_ratio(&f.path, f.size, want.max(CHUNK as u64)) {
            Some(r) => {
                e.after += crate::disksize::round_up((f.size as f64 * r) as u64, CLUSTER).min(f.on_disk);
                ratio_sum += r * f.size as f64;
                ratio_w += f.size as f64;
            }
            None => e.after += f.on_disk, // non leggibile: conto che non cambi
        }
    }
    let avg = if ratio_w > 0.0 { ratio_sum / ratio_w } else { 1.0 };
    e.after += (rest as f64 * avg) as u64;
    e.after = e.after.min(e.on_disk);
    e
}

/// Cerca i file di DirectStorage (giochi che caricano i dati direttamente dall'SSD).
pub fn has_direct_storage(dir: &Path) -> bool {
    fn look(d: &Path, depth: u32) -> bool {
        let Ok(rd) = fs::read_dir(d) else { return false };
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_lowercase();
            if n == "dstorage.dll" || n == "dstoragecore.dll" {
                return true;
            }
            if depth > 0 && e.file_type().map(|t| t.is_dir() && !t.is_symlink()).unwrap_or(false) && look(&e.path(), depth - 1) {
                return true;
            }
        }
        false
    }
    look(dir, 4)
}

/// Controlli prima di comprimere. `file_system` è quello del disco della cartella.
pub fn check(dir: &Path, file_system: &str, windir: Option<&Path>, onedrive_roots: &[PathBuf]) -> Result<(), String> {
    if dir.is_file() {
        return Err("Si comprimono le cartelle (un gioco, un programma), non i singoli file.".into());
    }
    if !dir.is_dir() {
        return Err("Cartella non trovata".into());
    }
    if !file_system.eq_ignore_ascii_case("NTFS") {
        return Err(format!("La compressione di Windows funziona solo sui dischi NTFS (questo è {file_system})."));
    }
    if dir.parent().is_none() {
        return Err("Scegli una cartella, non un disco intero.".into());
    }
    if let Some(w) = windir {
        if crate::safety::is_under(dir, w) || crate::safety::is_under(w, dir) {
            return Err("La cartella di Windows non si tocca: per quella c'è la pulizia dei componenti.".into());
        }
    }
    if onedrive_roots.iter().any(|r| crate::safety::is_under(dir, r)) {
        return Err("È dentro OneDrive: per liberare spazio lì usa «Lascia solo online».".into());
    }
    if has_direct_storage(dir) {
        return Err("Questo gioco usa DirectStorage: compresso potrebbe scattare. Meglio lasciarlo com'è.".into());
    }
    Ok(())
}

/// Cartelle compresse da SpazioLibero, per ricomprimerle dopo gli aggiornamenti.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub path: String,
    pub at: u64,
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

/// Aggiunge (o aggiorna) una cartella nell'elenco.
pub fn remember(list: &mut Vec<Entry>, path: &str, at: u64) {
    list.retain(|e| !e.path.eq_ignore_ascii_case(path));
    list.push(Entry { path: path.to_string(), at });
}

pub fn forget(list: &mut Vec<Entry>, path: &str) {
    list.retain(|e| !e.path.eq_ignore_ascii_case(path));
}

#[cfg(windows)]
fn compact(dir: &Path, args: &[&str]) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("compact.exe")
        .args(args)
        .current_dir(dir)
        .creation_flags(0x0800_0000 | 0x0000_4000) // senza finestra, priorità bassa
        .output()
        .map_err(|e| e.to_string())?;
    // Con /I compact continua anche se alcuni file sono in uso: il risultato si misura dopo.
    if out.status.success() || out.status.code() == Some(1) {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stdout).lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("Errore di compact").trim().to_string())
    }
}

/// Comprime la cartella con XPRESS8K. I file già compressi vengono saltati.
#[cfg(windows)]
pub fn compress(dir: &Path) -> Result<(), String> {
    compact(dir, &["/C", "/S", "/A", "/I", "/Q", "/EXE:XPRESS8K", "*"])
}

/// Toglie la compressione (per esempio se un gioco non si aggiorna più).
#[cfg(windows)]
pub fn decompress(dir: &Path) -> Result<(), String> {
    compact(dir, &["/U", "/S", "/A", "/I", "/Q", "/EXE", "*"])
}

#[cfg(not(windows))]
pub fn compress(_dir: &Path) -> Result<(), String> {
    Err("Solo su Windows".into())
}
#[cfg(not(windows))]
pub fn decompress(_dir: &Path) -> Result<(), String> {
    Err("Solo su Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates_text_smaller_than_random() {
        let t = tempfile::tempdir().unwrap();
        // testo ripetuto: si comprime molto
        let text = "SpazioLibero comprime bene i testi ripetuti. ".repeat(20_000);
        fs::write(t.path().join("dati.txt"), &text).unwrap();
        // dati casuali: non si comprimono
        let mut x: u64 = 12345;
        let rnd: Vec<u8> = (0..400_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect();
        fs::write(t.path().join("casuale.bin"), &rnd).unwrap();
        fs::write(t.path().join("video.mp4"), vec![0u8; 100_000]).unwrap();
        fs::write(t.path().join("piccolo.ini"), "a=1").unwrap();
        let e = estimate(t.path());
        let s = status(t.path());
        assert_eq!(e.size, s.size);
        assert!(!e.direct_storage);
        assert!(e.after < e.on_disk, "{e:?}");
        // il testo (~900 KB) scende tanto, i dati casuali e il video restano
        assert!(e.after > 400_000 + 100_000, "{e:?}");
        assert!(e.after < 400_000 + 100_000 + 300_000, "{e:?}");
        // il video e il file piccolo non contano tra i "non compressi"
        assert_eq!(s.plain, text.len() as u64 + 400_000);
    }

    #[test]
    fn refuses_direct_storage_and_windows() {
        let t = tempfile::tempdir().unwrap();
        let game = t.path().join("Gioco");
        fs::create_dir_all(game.join("bin/x64")).unwrap();
        assert!(check(&game, "NTFS", None, &[]).is_ok());
        assert!(check(&game, "exFAT", None, &[]).is_err());
        assert!(check(&game, "NTFS", Some(t.path()), &[]).is_err());
        assert!(check(&game, "NTFS", None, &[t.path().to_path_buf()]).is_err());
        fs::write(game.join("bin/x64/dstorage.dll"), "x").unwrap();
        assert!(has_direct_storage(&game));
        assert!(check(&game, "NTFS", None, &[]).unwrap_err().contains("DirectStorage"));
    }

    #[test]
    fn remembers_folders() {
        let mut l = Vec::new();
        remember(&mut l, "D:\\Giochi\\A", 1);
        remember(&mut l, "d:\\giochi\\a", 2);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].at, 2);
        forget(&mut l, "D:\\GIOCHI\\A");
        assert!(l.is_empty());
    }
}
