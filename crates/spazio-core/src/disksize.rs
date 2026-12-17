//! Lo spazio che un file occupa davvero sul disco ("Dimensioni su disco" di Windows).
//! Può essere diverso dalla dimensione del file:
//! - i file solo nel cloud occupano zero (vedi `cloud`);
//! - i file compressi da Windows (NTFS) occupano meno;
//! - lo spazio si assegna a blocchi interi (cluster, di solito 4 KB);
//! - un file con più nomi (collegamenti fisici, tipici in C:\Windows\WinSxS)
//!   occupa spazio una volta sola.

use std::path::Path;

pub const COMPRESSED: u32 = 0x0000_0800;
pub const SPARSE: u32 = 0x0000_0200;
/// I file compressi con «compact /EXE» (e i file di sistema CompactOS) sono
/// "reparse point" senza l'attributo COMPRESSED: anche per loro serve la dimensione compressa.
pub const REPARSE: u32 = 0x0000_0400;

/// Arrotonda al cluster intero: un file di 1 byte occupa un cluster.
pub fn round_up(bytes: u64, cluster: u64) -> u64 {
    if cluster <= 1 || bytes == 0 {
        return bytes;
    }
    bytes.div_ceil(cluster) * cluster
}

/// true se conviene chiedere a Windows la dimensione compressa.
pub fn needs_compressed_size(attrs: u32) -> bool {
    attrs & (COMPRESSED | SPARSE | REPARSE) != 0
}

#[cfg(windows)]
fn wide(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

/// Dimensione del cluster del disco che contiene `path` (1 se sconosciuta).
pub fn cluster_size(path: &Path) -> u64 {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceW, GetVolumePathNameW};
        let w = wide(path);
        let mut vol = [0u16; 300];
        if unsafe { GetVolumePathNameW(w.as_ptr(), vol.as_mut_ptr(), vol.len() as u32) } == 0 {
            return 1;
        }
        let (mut spc, mut bps, mut free, mut total) = (0u32, 0u32, 0u32, 0u32);
        if unsafe { GetDiskFreeSpaceW(vol.as_ptr(), &mut spc, &mut bps, &mut free, &mut total) } == 0 {
            return 1;
        }
        (spc as u64 * bps as u64).max(1)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        1
    }
}

/// Spazio occupato da un file compresso o "sparse" (non apre il contenuto).
pub fn compressed_size(path: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{GetCompressedFileSizeW, INVALID_FILE_SIZE};
        let w = wide(path);
        let mut high = 0u32;
        let low = unsafe { GetCompressedFileSizeW(w.as_ptr(), &mut high) };
        if low == INVALID_FILE_SIZE && std::io::Error::last_os_error().raw_os_error().unwrap_or(0) != 0 {
            return None;
        }
        Some(((high as u64) << 32) | low as u64)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

/// Identità del file sul disco e numero dei suoi nomi (collegamenti fisici).
/// Apre il file solo per leggere le informazioni, senza leggerne il contenuto.
/// Va usato solo per la cartella di Windows, dove i collegamenti sono tanti.
pub fn link_info(path: &Path) -> Option<((u32, u64), u32)> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle, OPEN_EXISTING,
        };
        let w = wide(path);
        let h = unsafe {
            CreateFileW(
                w.as_ptr(),
                0, // nessun accesso ai dati
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                std::ptr::null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetFileInformationByHandle(h, &mut info) };
        unsafe { CloseHandle(h) };
        if ok == 0 {
            return None;
        }
        let index = ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64;
        Some(((info.dwVolumeSerialNumber, index), info.nNumberOfLinks))
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::MetadataExt;
        let md = std::fs::symlink_metadata(path).ok()?;
        Some(((md.dev() as u32, md.ino()), md.nlink() as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_to_cluster() {
        assert_eq!(round_up(0, 4096), 0);
        assert_eq!(round_up(1, 4096), 4096);
        assert_eq!(round_up(4096, 4096), 4096);
        assert_eq!(round_up(4097, 4096), 8192);
        assert_eq!(round_up(123, 1), 123);
    }

    #[test]
    fn compressed_flags() {
        assert!(needs_compressed_size(COMPRESSED | 0x20));
        assert!(needs_compressed_size(SPARSE));
        assert!(needs_compressed_size(REPARSE | 0x20));
        assert!(!needs_compressed_size(0x20));
    }
}
