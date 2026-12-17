//! Le cartelle personali vere dell'utente (Immagini, Video, Desktop, Download).
//! Con il backup di OneDrive, Immagini può essere in %USERPROFILE%\OneDrive\Immagini
//! invece che in %USERPROFILE%\Pictures: Windows sa dove sono, e lo chiediamo a lui.

use std::path::PathBuf;

#[cfg(windows)]
pub fn media_folders() -> Vec<PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_Downloads, FOLDERID_Pictures, FOLDERID_Videos, SHGetKnownFolderPath,
    };
    let mut out = Vec::new();
    for id in [&FOLDERID_Pictures, &FOLDERID_Videos, &FOLDERID_Desktop, &FOLDERID_Downloads] {
        let mut p: windows_sys::core::PWSTR = std::ptr::null_mut();
        let hr = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut p) };
        if hr == 0 && !p.is_null() {
            let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
            let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) });
            out.push(PathBuf::from(s));
        }
        if !p.is_null() {
            unsafe { CoTaskMemFree(p as *const _) };
        }
    }
    finish(out)
}

#[cfg(not(windows))]
pub fn media_folders() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return vec![] };
    finish(["Pictures", "Videos", "Desktop", "Downloads"].iter().map(|d| home.join(d)).collect())
}

/// La cartella Video vera dell'utente.
pub fn videos() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Com::CoTaskMemFree;
        use windows_sys::Win32::UI::Shell::{FOLDERID_Videos, SHGetKnownFolderPath};
        let mut p: windows_sys::core::PWSTR = std::ptr::null_mut();
        let hr = unsafe { SHGetKnownFolderPath(&FOLDERID_Videos, 0, std::ptr::null_mut(), &mut p) };
        let mut out = None;
        if hr == 0 && !p.is_null() {
            let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
            out = Some(PathBuf::from(String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })));
        }
        if !p.is_null() {
            unsafe { CoTaskMemFree(p as *const _) };
        }
        out.filter(|p| p.is_dir())
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Videos")).filter(|p| p.is_dir())
    }
}

/// Solo cartelle che esistono, senza doppioni.
fn finish(v: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for p in v {
        if p.is_dir() && !out.iter().any(|o| crate::safety::norm(o) == crate::safety::norm(&p)) {
            out.push(p);
        }
    }
    out
}
