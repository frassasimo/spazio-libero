//! Elenco delle unità (dischi interni, USB, esterni) con spazio totale e libero.

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Drive {
    /// Es. "C:\\"
    pub path: String,
    pub label: String,
    pub total: u64,
    pub free: u64,
    /// "fixed", "removable", "network", "cdrom" o "unknown".
    pub kind: &'static str,
    pub file_system: String,
}

#[cfg(windows)]
pub fn list() -> Vec<Drive> {
    use windows_sys::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    };
    // Valori di GetDriveTypeW
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_REMOTE: u32 = 4;
    const DRIVE_CDROM: u32 = 5;

    let mask = unsafe { GetLogicalDrives() };
    let mut out = Vec::new();
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = (b'A' + i as u8) as char;
        let path = format!("{letter}:\\");
        let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let kind = match unsafe { GetDriveTypeW(wide.as_ptr()) } {
            DRIVE_FIXED => "fixed",
            DRIVE_REMOVABLE => "removable",
            DRIVE_REMOTE => "network",
            DRIVE_CDROM => "cdrom",
            _ => "unknown",
        };
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) };
        if ok == 0 {
            continue; // es. lettore vuoto
        }
        let mut label = [0u16; 261];
        let mut fs = [0u16; 261];
        unsafe {
            GetVolumeInformationW(
                wide.as_ptr(),
                label.as_mut_ptr(),
                label.len() as u32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs.as_mut_ptr(),
                fs.len() as u32,
            )
        };
        let s = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]);
        out.push(Drive { path, label: s(&label), total, free, kind, file_system: s(&fs) });
    }
    out
}

/// Su sistemi diversi da Windows (solo per lo sviluppo) mostra la radice.
#[cfg(not(windows))]
pub fn list() -> Vec<Drive> {
    vec![Drive {
        path: "/".into(),
        label: "Radice".into(),
        total: 0,
        free: 0,
        kind: "fixed",
        file_system: String::new(),
    }]
}
