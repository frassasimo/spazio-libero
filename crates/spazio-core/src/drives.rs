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
    /// Tipo di memoria: "ssd", "hdd", "usb", "sd" o "unknown".
    pub media: &'static str,
    /// Numero di serie del volume: riconosce un disco esterno anche con un'altra lettera.
    pub serial: u32,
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
        let mut serial = 0u32;
        unsafe {
            GetVolumeInformationW(
                wide.as_ptr(),
                label.as_mut_ptr(),
                label.len() as u32,
                &mut serial,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs.as_mut_ptr(),
                fs.len() as u32,
            )
        };
        let s = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]);
        let media = media_type(letter);
        out.push(Drive { path, label: s(&label), total, free, kind, file_system: s(&fs), media, serial });
    }
    out
}

/// SSD, disco meccanico (HDD) o memoria esterna, chiedendolo direttamente al disco.
#[cfg(windows)]
fn media_type(letter: char) -> &'static str {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::IO::DeviceIoControl;
    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
    #[repr(C)]
    struct Query { property_id: u32, query_type: u32, extra: [u8; 1] }
    #[repr(C)]
    #[derive(Default)]
    struct SeekPenalty { version: u32, size: u32, incurs_seek_penalty: u8 }
    #[repr(C)]
    #[derive(Default)]
    struct DeviceDesc {
        version: u32, size: u32, device_type: u8, device_type_modifier: u8, removable_media: u8,
        command_queueing: u8, vendor_id_offset: u32, product_id_offset: u32, product_revision_offset: u32,
        serial_number_offset: u32, bus_type: u32, raw_properties_length: u32, raw: [u8; 1],
    }
    let name: Vec<u16> = format!("\\\\.\\{letter}:").encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let h = CreateFileW(name.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
        if h == INVALID_HANDLE_VALUE {
            return "unknown";
        }
        let mut ret = 0u32;
        // Tipo di collegamento: USB, SD, NVMe...
        let mut q = Query { property_id: 0, query_type: 0, extra: [0] };
        let mut dd = DeviceDesc::default();
        let bus = if DeviceIoControl(h, IOCTL_STORAGE_QUERY_PROPERTY, &mut q as *mut _ as _, std::mem::size_of::<Query>() as u32,
            &mut dd as *mut _ as _, std::mem::size_of::<DeviceDesc>() as u32, &mut ret, std::ptr::null_mut()) != 0 { dd.bus_type } else { 0 };
        // Ritardo di ricerca: solo i dischi meccanici lo hanno
        let mut q2 = Query { property_id: 7, query_type: 0, extra: [0] };
        let mut sp = SeekPenalty::default();
        let seek = DeviceIoControl(h, IOCTL_STORAGE_QUERY_PROPERTY, &mut q2 as *mut _ as _, std::mem::size_of::<Query>() as u32,
            &mut sp as *mut _ as _, std::mem::size_of::<SeekPenalty>() as u32, &mut ret, std::ptr::null_mut()) != 0;
        CloseHandle(h);
        match bus {
            7 => "usb",        // BusTypeUsb
            12 | 13 => "sd",   // BusTypeSd, BusTypeMmc
            17 => "ssd",       // BusTypeNvme
            _ if seek => if sp.incurs_seek_penalty != 0 { "hdd" } else { "ssd" },
            _ => "unknown",
        }
    }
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
        media: "unknown",
        serial: 0,
    }]
}

/// Spazio libero sul disco che contiene `path`.
#[cfg(windows)]
pub fn free_space(path: &std::path::Path) -> Option<u64> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = path.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) };
    (ok != 0).then_some(avail)
}

#[cfg(not(windows))]
pub fn free_space(_path: &std::path::Path) -> Option<u64> {
    None
}
