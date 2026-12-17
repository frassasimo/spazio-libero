//! Letture di sola informazione da WMI, direttamente (senza aprire PowerShell).
//! Dalla 0.8.1 SpazioLibero non avvia più script PowerShell nascosti:
//! Windows Defender li scambiava per comandi di un intruso.
#![allow(non_snake_case, non_camel_case_types)]

use serde::Deserialize;

/// Esegue `f` in un thread nuovo: WMI vuole COM inizializzato per thread
/// e il thread principale di Tauri lo usa già in un'altra modalità.
fn in_thread<T: Send + 'static>(f: impl FnOnce() -> Option<T> + Send + 'static) -> Option<T> {
    std::thread::spawn(f).join().ok().flatten()
}

#[derive(Deserialize)]
struct Win32_ShadowStorage {
    MaxSpace: Option<u64>,
    UsedSpace: Option<u64>,
}

/// (limite, usato) di ogni area dei punti di ripristino. Serve l'amministratore.
pub fn shadow_storage() -> Option<Vec<(u64, u64)>> {
    in_thread(|| {
        let con = wmi::WMIConnection::new().ok()?;
        let rows: Vec<Win32_ShadowStorage> = con.query().ok()?;
        Some(rows.into_iter().map(|r| (r.MaxSpace.unwrap_or(0), r.UsedSpace.unwrap_or(0))).collect())
    })
}

#[derive(Deserialize)]
struct MSFT_PhysicalDisk {
    __Path: String,
    DeviceId: Option<String>,
    FriendlyName: Option<String>,
    MediaType: Option<u16>,
    BusType: Option<u16>,
    HealthStatus: Option<u16>,
    Size: Option<u64>,
}

#[derive(Deserialize)]
struct MSFT_StorageReliabilityCounter {
    Wear: Option<u8>,
    Temperature: Option<u16>,
    TemperatureMax: Option<u16>,
    PowerOnHours: Option<u32>,
    ReadErrorsUncorrected: Option<u64>,
    WriteErrorsUncorrected: Option<u64>,
}

#[derive(Deserialize)]
struct MSFT_Partition {
    DiskNumber: Option<u32>,
    /// Char16: arriva come testo di un carattere ("\0" se il disco non ha lettera).
    DriveLetter: Option<String>,
}

fn bus_name(b: u16) -> &'static str {
    match b {
        1 => "SCSI",
        3 => "ATA",
        7 => "USB",
        8 => "RAID",
        10 => "SAS",
        11 => "SATA",
        12 => "SD",
        13 => "MMC",
        17 => "NVMe",
        _ => "",
    }
}

fn health_name(h: u16) -> &'static str {
    match h {
        0 => "Healthy",
        1 => "Warning",
        2 => "Unhealthy",
        _ => "Unknown",
    }
}

/// I dati grezzi dei dischi fisici, come li dava Get-PhysicalDisk.
pub fn physical_disks() -> Vec<crate::health::Raw> {
    in_thread(|| {
        let con = wmi::WMIConnection::with_namespace_path("ROOT\\Microsoft\\Windows\\Storage").ok()?;
        let disks: Vec<MSFT_PhysicalDisk> = con.query().ok()?;
        let parts: Vec<MSFT_Partition> = con.query().unwrap_or_default();
        let out = disks
            .into_iter()
            .map(|d| {
                let number: i64 = d.DeviceId.as_deref().and_then(|s| s.trim().parse().ok()).unwrap_or(-1);
                let c: Option<MSFT_StorageReliabilityCounter> = con
                    .raw_query(format!(
                        "ASSOCIATORS OF {{{}}} WHERE AssocClass = MSFT_PhysicalDiskToStorageReliabilityCounter ResultClass = MSFT_StorageReliabilityCounter",
                        d.__Path
                    ))
                    .ok()
                    .and_then(|v: Vec<MSFT_StorageReliabilityCounter>| v.into_iter().next());
                let letters = parts
                    .iter()
                    .filter(|p| p.DiskNumber.map(i64::from) == Some(number))
                    .filter_map(|p| p.DriveLetter.as_deref().and_then(|l| l.chars().next()).filter(|c| c.is_ascii_alphabetic()))
                    .map(|c| c.to_string())
                    .collect();
                crate::health::Raw {
                    number,
                    name: d.FriendlyName,
                    media: d.MediaType.map(|m| m.to_string()),
                    bus: d.BusType.map(|b| bus_name(b).to_string()),
                    health: d.HealthStatus.map(|h| health_name(h).to_string()),
                    size: d.Size,
                    wear: c.as_ref().and_then(|c| c.Wear).map(u64::from),
                    temp: c.as_ref().and_then(|c| c.Temperature).map(u64::from).filter(|&t| t > 0),
                    temp_max: c.as_ref().and_then(|c| c.TemperatureMax).map(u64::from).filter(|&t| t > 0),
                    hours: c.as_ref().and_then(|c| c.PowerOnHours).map(u64::from),
                    read_err: c.as_ref().and_then(|c| c.ReadErrorsUncorrected),
                    write_err: c.as_ref().and_then(|c| c.WriteErrorsUncorrected),
                    letters,
                }
            })
            .collect();
        Some(out)
    })
    .unwrap_or_default()
}
