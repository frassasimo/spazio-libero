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
        if h.is_admin {
            h.restore_bytes = powershell("(Get-CimInstance Win32_ShadowStorage | Measure-Object -Property UsedSpace -Sum).Sum")
                .ok()
                .map(|s| first_number(&s).unwrap_or(0));
            h.restore_points = powershell("@(Get-CimInstance Win32_ShadowCopy).Count").ok().and_then(|s| first_number(&s));
        }
        h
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
pub use win::{delete_old_restore_points, disable_hibernation, empty_recycle_bin, is_admin, measure, recycle_bytes_on, relaunch_as_admin};

#[cfg(not(windows))]
mod other {
    use super::HiddenSpace;
    pub fn is_admin() -> bool { false }
    pub fn measure() -> HiddenSpace { HiddenSpace::default() }
    pub fn recycle_bytes_on(_root: &str) -> u64 { 0 }
    /// Byte nel Cestino di un solo disco (es. "C:\\").
    pub fn recycle_bytes_on(root: &str) -> u64 {
        let w: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        let mut info: SHQUERYRBINFO = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<SHQUERYRBINFO>() as u32;
        if unsafe { SHQueryRecycleBinW(w.as_ptr(), &mut info) } == 0 { info.i64Size.max(0) as u64 } else { 0 }
    }

    pub fn empty_recycle_bin() -> Result<(), String> { Err("Solo su Windows".into()) }
    pub fn disable_hibernation() -> Result<(), String> { Err("Solo su Windows".into()) }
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
}
