//! File "solo nel cloud" (OneDrive, iCloud, Dropbox con file su richiesta).
//! Sul disco c'è solo un segnaposto: il contenuto è online. Appena un programma
//! apre il file per leggerlo, Windows lo riscarica. Per questo SpazioLibero
//! guarda solo gli attributi (che arrivano con l'elenco della cartella) e non
//! apre mai questi file.

use std::fs;
use std::path::Path;

/// Il contenuto si scarica quando qualcuno lo legge (OneDrive "solo online").
pub const RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
/// Il file si scarica appena viene aperto.
pub const RECALL_ON_OPEN: u32 = 0x0004_0000;
/// Contenuto non disponibile subito (vecchi sistemi di archiviazione).
pub const OFFLINE: u32 = 0x0000_1000;

/// true se gli attributi indicano un file che è solo nel cloud.
pub fn is_cloud_only(attrs: u32) -> bool {
    attrs & (RECALL_ON_DATA_ACCESS | RECALL_ON_OPEN | OFFLINE) != 0
}

/// Attributi di Windows dai metadati (0 sugli altri sistemi).
pub fn attrs_of(md: &fs::Metadata) -> u32 {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        md.file_attributes()
    }
    #[cfg(not(windows))]
    {
        let _ = md;
        0
    }
}

/// Attributi di un percorso, letti senza aprire il file.
pub fn path_attrs(p: &Path) -> Option<u32> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{GetFileAttributesW, INVALID_FILE_ATTRIBUTES};
        let w: Vec<u16> = p.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let a = unsafe { GetFileAttributesW(w.as_ptr()) };
        (a != INVALID_FILE_ATTRIBUTES).then_some(a)
    }
    #[cfg(not(windows))]
    {
        fs::symlink_metadata(p).ok().map(|_| 0)
    }
}

/// true se `p` è un file che è solo nel cloud.
pub fn path_is_cloud_only(p: &Path) -> bool {
    const DIRECTORY: u32 = 0x10;
    path_attrs(p).map(|a| a & DIRECTORY == 0 && is_cloud_only(a)).unwrap_or(false)
}

/// Quanti file solo nel cloud ci sono dentro `dir` (sottocartelle comprese).
/// Non segue i collegamenti e non apre nessun file.
pub fn count_cloud_files(dir: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(dir) else { return 0 };
    let mut n = 0;
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            n += count_cloud_files(&e.path());
        } else if let Ok(md) = e.metadata() {
            if is_cloud_only(attrs_of(&md)) {
                n += 1;
            }
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_cloud_bits() {
        // Attributi reali di OneDrive: file "solo online" (pinned no, unpinned sì).
        assert!(is_cloud_only(0x0040_0000 | 0x0010_0000 | 0x20)); // RECALL_ON_DATA_ACCESS + UNPINNED + ARCHIVE
        assert!(is_cloud_only(RECALL_ON_OPEN));
        assert!(is_cloud_only(OFFLINE | 0x20));
        // File scaricato e "sempre disponibile": nessuno dei tre bit.
        assert!(!is_cloud_only(0x0008_0000 | 0x20)); // PINNED + ARCHIVE
        assert!(!is_cloud_only(0x20));
        assert!(!is_cloud_only(0));
    }

    #[test]
    fn local_files_are_not_cloud() {
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join("a.txt"), "x").unwrap();
        assert!(!path_is_cloud_only(&t.path().join("a.txt")));
        assert_eq!(count_cloud_files(t.path()), 0);
    }
}
