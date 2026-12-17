//! Spostare le cartelle personali (Documenti, Download, Immagini...) su un altro
//! disco nel modo giusto: copia tutto, controlla, dice a Windows il nuovo percorso
//! (come la scheda "Percorso" nelle proprietà della cartella) e solo alla fine
//! toglie l'originale. Se qualcosa va storto, l'originale resta com'era.

use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Documents,
    Downloads,
    Pictures,
    Videos,
    Music,
    Desktop,
}

pub const ALL: [Kind; 6] = [Kind::Documents, Kind::Downloads, Kind::Pictures, Kind::Videos, Kind::Music, Kind::Desktop];

impl Kind {
    pub fn id(self) -> &'static str {
        match self {
            Kind::Documents => "documents",
            Kind::Downloads => "downloads",
            Kind::Pictures => "pictures",
            Kind::Videos => "videos",
            Kind::Music => "music",
            Kind::Desktop => "desktop",
        }
    }
    /// Nome della cartella nuova sull'altro disco.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Documents => "Documenti",
            Kind::Downloads => "Download",
            Kind::Pictures => "Immagini",
            Kind::Videos => "Video",
            Kind::Music => "Musica",
            Kind::Desktop => "Desktop",
        }
    }
    pub fn from_id(id: &str) -> Option<Kind> {
        ALL.into_iter().find(|k| k.id() == id)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Folder {
    pub id: &'static str,
    pub label: &'static str,
    pub path: String,
    pub size: u64,
    /// Disco dove si trova, es. "C:\\".
    pub drive: String,
    /// Perché non si può spostare (vuoto se si può).
    pub blocked: String,
}

#[cfg(windows)]
mod win {
    use super::Kind;
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Videos,
        SHGetKnownFolderPath, SHSetKnownFolderPath,
    };
    use windows_sys::core::GUID;

    fn guid(k: Kind) -> &'static GUID {
        match k {
            Kind::Documents => &FOLDERID_Documents,
            Kind::Downloads => &FOLDERID_Downloads,
            Kind::Pictures => &FOLDERID_Pictures,
            Kind::Videos => &FOLDERID_Videos,
            Kind::Music => &FOLDERID_Music,
            Kind::Desktop => &FOLDERID_Desktop,
        }
    }

    pub fn get(k: Kind) -> Option<PathBuf> {
        let mut p: windows_sys::core::PWSTR = std::ptr::null_mut();
        let hr = unsafe { SHGetKnownFolderPath(guid(k), 0, std::ptr::null_mut(), &mut p) };
        let mut out = None;
        if hr == 0 && !p.is_null() {
            let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
            out = Some(PathBuf::from(String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })));
        }
        if !p.is_null() {
            unsafe { CoTaskMemFree(p as *const _) };
        }
        out
    }

    pub fn set(k: Kind, path: &Path) -> Result<(), String> {
        use std::os::windows::ffi::OsStrExt;
        let w: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let hr = unsafe { SHSetKnownFolderPath(guid(k), 0, std::ptr::null_mut(), w.as_ptr()) };
        if hr == 0 { Ok(()) } else { Err(format!("Windows non ha accettato il nuovo percorso (errore 0x{:08X})", hr as u32)) }
    }
}

pub fn get(k: Kind) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        win::get(k)
    }
    #[cfg(not(windows))]
    {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        Some(home.join(match k {
            Kind::Documents => "Documents",
            Kind::Downloads => "Downloads",
            Kind::Pictures => "Pictures",
            Kind::Videos => "Videos",
            Kind::Music => "Music",
            Kind::Desktop => "Desktop",
        }))
    }
}

fn set(k: Kind, path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        win::set(k, path)
    }
    #[cfg(not(windows))]
    {
        let _ = (k, path);
        Err("Solo su Windows".into())
    }
}

fn drive_of(p: &Path) -> String {
    match p.components().next() {
        Some(std::path::Component::Prefix(pre)) => format!("{}\\", pre.as_os_str().to_string_lossy()),
        _ => "/".into(),
    }
}

/// Le cartelle personali con dimensione e se si possono spostare.
pub fn list(onedrive_roots: &[PathBuf]) -> Vec<Folder> {
    use rayon::prelude::*;
    ALL.par_iter()
        .filter_map(|&k| {
            let p = get(k)?;
            if !p.is_dir() {
                return None;
            }
            let blocked = if onedrive_roots.iter().any(|r| crate::safety::is_under(&p, r)) {
                "È sotto il backup di OneDrive: per spostarla usa le impostazioni di OneDrive (Gestisci backup).".to_string()
            } else {
                String::new()
            };
            Some(Folder { id: k.id(), label: k.label(), size: crate::mover::total_size(&p), drive: drive_of(&p), path: p.to_string_lossy().into_owned(), blocked })
        })
        .collect()
}

/// Controlli prima di spostare `src` nel disco `dest_root`.
pub fn check(src: &Path, size: u64, dest_root: &Path, dest_free: u64, dest_kind: &str, dest_media: &str) -> Result<(), String> {
    if drive_of(src).eq_ignore_ascii_case(&drive_of(dest_root)) {
        return Err("È già su questo disco".into());
    }
    if dest_kind != "fixed" || dest_media == "usb" || dest_media == "sd" {
        return Err("Le cartelle personali vanno solo su un disco interno: una chiavetta o un disco esterno può essere scollegato.".into());
    }
    if dest_free < size + size / 20 + 1_000_000_000 {
        return Err(format!(
            "Spazio insufficiente su {}: servono {}, liberi {}",
            drive_of(dest_root).trim_end_matches('\\'),
            crate::suggest::human(size + size / 20 + 1_000_000_000),
            crate::suggest::human(dest_free)
        ));
    }
    let n = crate::cloud::count_cloud_files(src);
    if n > 0 {
        return Err(format!("Contiene {n} file solo su OneDrive: spostandola verrebbero riscaricati."));
    }
    Ok(())
}

/// Copia il contenuto di `src` in `target` (cartella nuova) e controlla che sia tutto.
/// In caso di errore toglie la copia parziale.
pub fn copy_all(src: &Path, target: &Path, on_bytes: &mut dyn FnMut(u64)) -> Result<(), String> {
    fs::create_dir_all(target).map_err(|e| format!("Impossibile creare {}: {e}", target.display()))?;
    let res = (|| -> std::io::Result<()> {
        for e in fs::read_dir(src)? {
            let e = e?;
            crate::mover::copy_tree(&e.path(), &target.join(e.file_name()), on_bytes)?;
        }
        Ok(())
    })();
    let ok = res.is_ok() && crate::mover::total_size(target) == crate::mover::total_size(src);
    if !ok {
        let _ = fs::remove_dir_all(target);
        let why = res.err().map(|e| e.to_string()).unwrap_or_else(|| "copia incompleta".into());
        return Err(format!("Non spostata, l'originale è intatto: {why}"));
    }
    Ok(())
}

/// Toglie il contenuto della cartella originale (la cartella vuota resta).
/// Restituisce quanti elementi non si sono potuti togliere (in uso).
pub fn remove_contents(src: &Path) -> u64 {
    let mut left = 0;
    if let Ok(rd) = fs::read_dir(src) {
        for e in rd.flatten() {
            let p = e.path();
            let r = if e.file_type().map(|t| t.is_dir() && !t.is_symlink()).unwrap_or(false) { fs::remove_dir_all(&p) } else { fs::remove_file(&p) };
            if r.is_err() {
                left += 1;
            }
        }
    }
    left
}

#[derive(Debug, Clone, Serialize)]
pub struct Moved {
    pub from: String,
    pub to: String,
    pub bytes: u64,
    /// Elementi rimasti nella cartella vecchia perché in uso.
    pub left: u64,
}

/// Sposta una cartella personale. I controlli (`check`) vanno fatti prima.
pub fn move_folder(k: Kind, dest_root: &Path, on_bytes: &mut dyn FnMut(u64)) -> Result<Moved, String> {
    let src = get(k).ok_or("Cartella non trovata")?;
    let target = crate::mover::unique_target(dest_root, k.label());
    let bytes = crate::mover::total_size(&src);
    copy_all(&src, &target, on_bytes)?;
    if let Err(e) = set(k, &target) {
        let _ = fs::remove_dir_all(&target);
        return Err(format!("{e}. Non ho spostato niente."));
    }
    let left = remove_contents(&src);
    Ok(Moved { from: src.to_string_lossy().into_owned(), to: target.to_string_lossy().into_owned(), bytes, left })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_then_remove_keeps_everything() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("Documents");
        fs::create_dir_all(src.join("Lavoro")).unwrap();
        fs::write(src.join("a.txt"), "ciao").unwrap();
        fs::write(src.join("Lavoro/b.pdf"), vec![1u8; 2000]).unwrap();
        let target = t.path().join("D/Documenti");
        let mut n = 0;
        copy_all(&src, &target, &mut |b| n += b).unwrap();
        assert_eq!(n, 2004);
        assert_eq!(fs::read(target.join("Lavoro/b.pdf")).unwrap(), vec![1u8; 2000]);
        assert_eq!(remove_contents(&src), 0);
        assert!(src.is_dir(), "la cartella vecchia resta, vuota");
        assert_eq!(fs::read_dir(&src).unwrap().count(), 0);
    }

    #[test]
    fn refuses_usb_same_drive_and_small_disks() {
        let t = tempfile::tempdir().unwrap();
        let d = Path::new(if cfg!(windows) { "D:\\" } else { "/mnt/d" });
        let c = Path::new(if cfg!(windows) { "C:\\Users\\s\\Documents" } else { "/x" });
        assert!(check(c, 10, d, 500_000_000_000, "removable", "usb").is_err());
        assert!(check(c, 10, d, 500_000_000_000, "fixed", "usb").is_err());
        assert!(check(c, 100_000_000_000, d, 50_000_000_000, "fixed", "hdd").is_err());
        if cfg!(windows) {
            assert!(check(c, 10, Path::new("C:\\"), 500_000_000_000, "fixed", "ssd").is_err());
            assert!(check(t.path(), 10, d, 500_000_000_000, "fixed", "hdd").is_ok());
        }
    }
}
