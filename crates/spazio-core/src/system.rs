//! Spazio "nascosto" di Windows: Cestino, file di ibernazione, punti di ripristino.
//! Ogni azione chiede conferma nell'interfaccia prima di essere eseguita.

use serde::Serialize;

#[derive(Debug, Clone, Serialize, Default)]
pub struct HiddenSpace {
    pub is_admin: bool,
    pub recycle_bytes: u64,
    pub recycle_items: u64,
    /// Dimensione di hiberfil.sys (0 se l'ibernazione è già spenta).
    pub hibernate_bytes: u64,
    /// Spazio usato dai punti di ripristino (None se serve l'amministratore).
    pub restore_bytes: Option<u64>,
    pub restore_points: Option<u64>,
    /// Memoria RAM del PC: serve per capire se l'ibernazione è già "ridotta".
    pub ram_bytes: u64,
    /// File di ibernazione già ridotto (circa 20% della RAM): l'avvio rapido funziona, «Iberna» no.
    pub hibernate_reduced: bool,
    /// Limite dello spazio per i punti di ripristino (None se non si sa, u64::MAX se senza limite).
    pub restore_limit: Option<u64>,
    /// Dimensione del disco di sistema, per mostrare il limite in percentuale.
    pub system_total: u64,
    /// Spazio riservato agli aggiornamenti acceso (None se serve l'amministratore).
    pub reserved_on: Option<bool>,
}

/// Il file di ibernazione è "ridotto" se è al massimo un quarto della RAM
/// (pieno è circa il 40%, ridotto circa il 20%).
pub fn is_reduced(hiberfil: u64, ram: u64) -> bool {
    hiberfil > 0 && ram > 0 && hiberfil <= ram / 4
}

/// Quanto si libera riducendo l'ibernazione: da quello che occupa ora al 20% della RAM.
pub fn reduce_saving(hiberfil: u64, ram: u64) -> u64 {
    hiberfil.saturating_sub(ram / 5)
}

/// Percentuale del disco da tenere per i punti di ripristino con «Limita».
pub const RESTORE_PCT: u64 = 5;

/// Quanto si libera limitando i punti di ripristino a `RESTORE_PCT`% del disco.
pub fn limit_saving(used: u64, total: u64) -> u64 {
    used.saturating_sub(total / 100 * RESTORE_PCT)
}

/// Il limite attuale è più alto di quello consigliato (con un po' di margine)?
pub fn limit_above(limit: u64, total: u64) -> bool {
    total > 0 && limit > total / 100 * (RESTORE_PCT + 1)
}

/// Estrae il primo numero intero da un testo (output di PowerShell).
pub fn first_number(s: &str) -> Option<u64> {
    let digits: String = s.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use windows_sys::Win32::UI::Shell::{
        IsUserAnAdmin, SHEmptyRecycleBinW, SHQueryRecycleBinW, SHQUERYRBINFO, ShellExecuteW,
    };

    const NO_WINDOW: u32 = 0x0800_0000;
    const SHERB_NOCONFIRMATION: u32 = 0x1;
    const SHERB_NOPROGRESSUI: u32 = 0x2;
    const SHERB_NOSOUND: u32 = 0x4;

    pub fn is_admin() -> bool {
        unsafe { IsUserAnAdmin() != 0 }
    }

    pub fn powershell(script: &str) -> Result<String, String> {
        let out = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .creation_flags(NO_WINDOW)
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    }

    pub fn measure() -> HiddenSpace {
        let mut h = HiddenSpace { is_admin: is_admin(), ..Default::default() };
        let mut info: SHQUERYRBINFO = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<SHQUERYRBINFO>() as u32;
        if unsafe { SHQueryRecycleBinW(std::ptr::null(), &mut info) } == 0 {
            h.recycle_bytes = info.i64Size.max(0) as u64;
            h.recycle_items = info.i64NumItems.max(0) as u64;
        }
        let sysdrive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        h.hibernate_bytes = std::fs::metadata(format!("{sysdrive}\\hiberfil.sys")).map(|m| m.len()).unwrap_or(0);
        h.ram_bytes = ram();
        h.hibernate_reduced = is_reduced(h.hibernate_bytes, h.ram_bytes);
        h.system_total = crate::drives::list()
            .iter()
            .find(|d| d.path.to_lowercase().starts_with(&sysdrive.to_lowercase()))
            .map(|d| d.total)
            .unwrap_or(0);
        if h.is_admin {
            h.restore_bytes = powershell("(Get-CimInstance Win32_ShadowStorage | Measure-Object -Property UsedSpace -Sum).Sum")
                .ok()
                .map(|s| first_number(&s).unwrap_or(0));
            h.restore_points = powershell("@(Get-CimInstance Win32_ShadowCopy).Count").ok().and_then(|s| first_number(&s));
            h.restore_limit = restore_limit();
            h.reserved_on = powershell("(Get-WindowsReservedStorageState).ReservedStorageState")
                .ok()
                .map(|s| s.trim().eq_ignore_ascii_case("Enabled"));
        }
        h
    }

    fn ram() -> u64 {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if unsafe { GlobalMemoryStatusEx(&mut m) } != 0 { m.ullTotalPhys } else { 0 }
    }

    /// Limite più alto tra quelli dei dischi con punti di ripristino.
    pub fn restore_limit() -> Option<u64> {
        let s = powershell("Get-CimInstance Win32_ShadowStorage | ForEach-Object { $_.MaxSpace }").ok()?;
        s.lines().filter_map(|l| l.trim().parse::<u64>().ok()).max()
    }

    /// Riduce il file di ibernazione (powercfg /h /type reduced): l'avvio rapido
    /// continua a funzionare, sparisce solo «Iberna» dal menu.
    pub fn reduce_hibernation() -> Result<(), String> {
        if !is_admin() {
            return Err("Serve l'amministratore".into());
        }
        super::run_hidden("powercfg", &["/hibernate", "/type", "reduced"]).map(|_| ())
    }

    /// Limita lo spazio dei punti di ripristino del disco di sistema a RESTORE_PCT%.
    /// Windows cancella da solo i punti più vecchi che non ci stanno.
    /// Restituisce il limite riletto dopo la modifica (per controllare che Windows l'abbia preso).
    pub fn limit_restore_space() -> Result<Option<u64>, String> {
        if !is_admin() {
            return Err("Serve l'amministratore".into());
        }
        let sys = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        super::run_hidden(
            "vssadmin",
            &["resize", "shadowstorage", &format!("/for={sys}"), &format!("/on={sys}"), &format!("/maxsize={}%", super::RESTORE_PCT)],
        )?;
        Ok(restore_limit())
    }

    /// Byte nel Cestino di un solo disco (es. "C:\\").
    pub fn recycle_bytes_on(root: &str) -> u64 {
        let w: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        let mut info: SHQUERYRBINFO = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<SHQUERYRBINFO>() as u32;
        if unsafe { SHQueryRecycleBinW(w.as_ptr(), &mut info) } == 0 { info.i64Size.max(0) as u64 } else { 0 }
    }

    pub fn empty_recycle_bin() -> Result<(), String> {
        let r = unsafe {
            SHEmptyRecycleBinW(std::ptr::null_mut(), std::ptr::null(), SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND)
        };
        // S_OK, oppure Cestino già vuoto (E_UNEXPECTED su alcune versioni)
        if r == 0 || r as u32 == 0x8000_FFFF { Ok(()) } else { Err(format!("Errore 0x{:08X}", r as u32)) }
    }

    pub fn disable_hibernation() -> Result<(), String> {
        if !is_admin() {
            return Err("Serve l'amministratore".into());
        }
        let out = Command::new("powercfg").args(["/hibernate", "off"]).creation_flags(NO_WINDOW).output().map_err(|e| e.to_string())?;
        if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stdout).trim().to_string()) }
    }

    /// Elimina tutti i punti di ripristino tranne il più recente (come fa Pulizia disco).
    pub fn delete_old_restore_points() -> Result<u64, String> {
        if !is_admin() {
            return Err("Serve l'amministratore".into());
        }
        let s = powershell(
            "$old = @(Get-CimInstance Win32_ShadowCopy | Sort-Object InstallDate | Select-Object -SkipLast 1); \
             $old | Remove-CimInstance; $old.Count",
        )?;
        Ok(first_number(&s).unwrap_or(0))
    }

    /// Riapre SpazioLibero come amministratore (Windows chiede conferma) e chiude questa copia.
    pub fn relaunch_as_admin() -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let w = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (verb, file) = (w("runas"), w(&exe.to_string_lossy()));
        let r = unsafe {
            ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), 1)
        };
        if (r as isize) > 32 { Ok(()) } else { Err("Avvio come amministratore annullato".into()) }
    }
}

#[cfg(windows)]
pub(crate) use win::powershell;

/// Esegue un programma di Windows senza finestra. Restituisce l'output o l'errore.
#[cfg(windows)]
pub(crate) fn run_hidden(exe: &str, args: &[&str]) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new(exe)
        .args(args)
        .creation_flags(0x0800_0000)
        .output()
        .map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    if out.status.success() { Ok(text) } else { Err(format!("{}{}", text.trim(), String::from_utf8_lossy(&out.stderr).trim())) }
}

#[cfg(windows)]
pub use win::{
    delete_old_restore_points, disable_hibernation, empty_recycle_bin, is_admin, limit_restore_space, measure, recycle_bytes_on, reduce_hibernation,
    relaunch_as_admin,
};

#[cfg(not(windows))]
mod other {
    use super::HiddenSpace;
    pub fn is_admin() -> bool { false }
    pub fn measure() -> HiddenSpace { HiddenSpace::default() }
    pub fn recycle_bytes_on(_root: &str) -> u64 { 0 }
    pub fn empty_recycle_bin() -> Result<(), String> { Err("Solo su Windows".into()) }
    pub fn disable_hibernation() -> Result<(), String> { Err("Solo su Windows".into()) }
    pub fn reduce_hibernation() -> Result<(), String> { Err("Solo su Windows".into()) }
    pub fn limit_restore_space() -> Result<Option<u64>, String> { Err("Solo su Windows".into()) }
    pub fn delete_old_restore_points() -> Result<u64, String> { Err("Solo su Windows".into()) }
    pub fn relaunch_as_admin() -> Result<(), String> { Err("Solo su Windows".into()) }
}
#[cfg(not(windows))]
pub use other::*;

#[cfg(test)]
mod tests {
    #[test]
    fn numbers() {
        assert_eq!(super::first_number("  12345678\r\n"), Some(12345678));
        assert_eq!(super::first_number(""), None);
    }

    #[test]
    fn gentle_options() {
        use super::*;
        const G: u64 = 1 << 30;
        // 16 GB di RAM: pieno ~6,4 GB, ridotto ~3,2 GB
        assert!(!is_reduced(6 * G + G / 2, 16 * G));
        assert!(is_reduced(3 * G, 16 * G));
        assert!(!is_reduced(0, 16 * G));
        assert_eq!(reduce_saving(6 * G, 16 * G), 6 * G - 16 * G / 5);
        assert_eq!(reduce_saving(G, 16 * G), 0);
        // disco da 500 GB: il 5% sono 25 GB
        let total = 500 * G;
        assert_eq!(limit_saving(40 * G, total), 40 * G - total / 100 * 5);
        assert_eq!(limit_saving(10 * G, total), 0);
        assert!(limit_above(u64::MAX, total));
        assert!(limit_above(total / 10, total));
        assert!(!limit_above(total / 20, total));
    }
}
