//! Contenuto del Cestino di Windows: elenco, ripristino ed eliminazione definitiva.
//! Ogni disco ha una cartella "$Recycle.Bin\<utente>" con coppie di file:
//! "$I…" (da dove viene il file, quando è stato eliminato, quanto pesa) e "$R…" (il file vero).

use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
pub struct Trashed {
    /// Percorso del file "$R…" nel Cestino (identificativo).
    pub id: String,
    pub name: String,
    pub original_path: String,
    pub size: u64,
    /// Data di eliminazione, secondi dal 1970.
    pub deleted: u64,
    pub is_dir: bool,
}

/// Legge un file "$I…". Formato 1 (Windows Vista/7) e 2 (Windows 8 e successivi).
pub fn parse_info(b: &[u8]) -> Option<(u64, u64, String)> {
    if b.len() < 24 {
        return None;
    }
    let u64le = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    let version = u64le(0);
    let size = u64le(8);
    let filetime = u64le(16);
    let utf16 = |bytes: &[u8]| -> String {
        let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
        String::from_utf16_lossy(&units)
    };
    let path = match version {
        1 => utf16(b.get(24..24 + 520)?),
        2 => {
            let n = u32::from_le_bytes(b.get(24..28)?.try_into().ok()?) as usize;
            utf16(b.get(28..28 + n * 2)?)
        }
        _ => return None,
    };
    // FILETIME: intervalli di 100 ns dal 1601
    let secs = (filetime / 10_000_000).saturating_sub(11_644_473_600);
    Some((size, secs, path))
}

fn dir_size(p: &Path) -> u64 {
    crate::mover::total_size(p)
}

/// Elenca il contenuto delle cartelle del Cestino indicate (una per disco).
pub fn list_in(bins: &[PathBuf]) -> Vec<Trashed> {
    let mut out = Vec::new();
    for bin in bins {
        let Ok(rd) = fs::read_dir(bin) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(rest) = name.strip_prefix("$I") else { continue };
            let r_path = bin.join(format!("$R{rest}"));
            let Ok(md) = fs::symlink_metadata(&r_path) else { continue };
            let Ok(bytes) = fs::read(e.path()) else { continue };
            let Some((size, deleted, original)) = parse_info(&bytes) else { continue };
            let is_dir = md.is_dir();
            let fname = Path::new(&original.replace('\\', "/"))
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| original.clone());
            out.push(Trashed {
                id: r_path.to_string_lossy().into_owned(),
                name: fname,
                original_path: original,
                size: if is_dir && size == 0 { dir_size(&r_path) } else { size },
                deleted,
                is_dir,
            });
        }
    }
    out.sort_by(|a, b| b.size.cmp(&a.size));
    out
}

/// Il file "$I…" che accompagna un "$R…".
fn info_for(r_path: &Path) -> Option<PathBuf> {
    let name = r_path.file_name()?.to_string_lossy();
    let rest = name.strip_prefix("$R")?;
    Some(r_path.with_file_name(format!("$I{rest}")))
}

/// Un id valido è sempre un "$R…" dentro una cartella "$Recycle.Bin".
fn valid_id(r_path: &Path) -> bool {
    let in_bin = r_path.components().any(|c| c.as_os_str().to_string_lossy().eq_ignore_ascii_case("$Recycle.Bin"));
    let is_r = r_path.file_name().map(|n| n.to_string_lossy().starts_with("$R")).unwrap_or(false);
    in_bin && is_r
}

/// Rimette il file dov'era. Se lì c'è già un file con lo stesso nome, usa "nome (2)".
pub fn restore(id: &str) -> Result<String, String> {
    let r = PathBuf::from(id);
    if !valid_id(&r) {
        return Err("Elemento non valido".into());
    }
    let info = info_for(&r).ok_or("Elemento non valido")?;
    let bytes = fs::read(&info).map_err(|_| "Non è più nel Cestino".to_string())?;
    let (_, _, original) = parse_info(&bytes).ok_or("Dati del Cestino illeggibili")?;
    let orig = PathBuf::from(&original);
    let parent = orig.parent().ok_or("Percorso originale non valido")?;
    fs::create_dir_all(parent).map_err(|e| format!("Impossibile ricreare la cartella: {e}"))?;
    let name = orig.file_name().ok_or("Percorso originale non valido")?.to_string_lossy().into_owned();
    let target = crate::mover::unique_target(parent, &name);
    fs::rename(&r, &target).map_err(|e| format!("Ripristino non riuscito: {e}"))?;
    let _ = fs::remove_file(&info);
    Ok(target.to_string_lossy().into_owned())
}

/// Elimina per sempre un elemento del Cestino.
pub fn purge(id: &str) -> Result<u64, String> {
    let r = PathBuf::from(id);
    if !valid_id(&r) {
        return Err("Elemento non valido".into());
    }
    let size = dir_size(&r);
    let res = if fs::symlink_metadata(&r).map(|m| m.is_dir()).unwrap_or(false) {
        fs::remove_dir_all(&r)
    } else {
        fs::remove_file(&r)
    };
    res.map_err(|e| format!("Eliminazione non riuscita: {e}"))?;
    if let Some(i) = info_for(&r) {
        let _ = fs::remove_file(i);
    }
    Ok(size)
}

/// Cartelle del Cestino dell'utente attuale su tutti i dischi.
#[cfg(windows)]
pub fn user_bins() -> Vec<PathBuf> {
    let Some(sid) = current_sid() else { return vec![] };
    crate::drives::list()
        .into_iter()
        .filter(|d| d.kind == "fixed" || d.kind == "removable")
        .map(|d| PathBuf::from(&d.path).join("$Recycle.Bin").join(&sid))
        .filter(|p| p.is_dir())
        .collect()
}

#[cfg(windows)]
fn current_sid() -> Option<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut len = 0u32;
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
        let mut buf = vec![0u8; len as usize];
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr() as *mut _, len, &mut len);
        CloseHandle(token);
        if ok == 0 {
            return None;
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut s: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut s) == 0 {
            return None;
        }
        let mut n = 0;
        while *s.add(n) != 0 {
            n += 1;
        }
        let out = String::from_utf16_lossy(std::slice::from_raw_parts(s, n));
        LocalFree(s as _);
        Some(out)
    }
}

#[cfg(not(windows))]
pub fn user_bins() -> Vec<PathBuf> {
    vec![]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info_v2(size: u64, path: &str) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend(2u64.to_le_bytes());
        b.extend(size.to_le_bytes());
        // 2024-01-31 00:00 UTC in FILETIME
        b.extend(((1706659200u64 + 11_644_473_600) * 10_000_000).to_le_bytes());
        let u: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        b.extend((u.len() as u32).to_le_bytes());
        for x in u {
            b.extend(x.to_le_bytes());
        }
        b
    }

    #[test]
    fn parses_v2() {
        let (s, t, p) = parse_info(&info_v2(1234, "C:\\Users\\simo\\foto.jpg")).unwrap();
        assert_eq!((s, t, p.as_str()), (1234, 1706659200, "C:\\Users\\simo\\foto.jpg"));
        assert!(parse_info(&[0u8; 10]).is_none());
    }

    #[test]
    fn list_restore_purge() {
        let t = tempfile::tempdir().unwrap();
        let bin = t.path().join("$Recycle.Bin").join("S-1-5-21-test");
        fs::create_dir_all(&bin).unwrap();
        let orig = t.path().join("Documenti").join("nota.txt");
        fs::write(bin.join("$IABC123.txt"), info_v2(5, &orig.to_string_lossy())).unwrap();
        fs::write(bin.join("$RABC123.txt"), "ciao!").unwrap();
        fs::write(bin.join("$IXYZ.bin"), info_v2(3, "/x/y.bin")).unwrap();
        fs::write(bin.join("$RXYZ.bin"), "abc").unwrap();

        let items = list_in(&[bin.clone()]);
        assert_eq!(items.len(), 2);
        let nota = items.iter().find(|i| i.name == "nota.txt").unwrap();
        let back = restore(&nota.id).unwrap();
        assert_eq!(fs::read_to_string(&back).unwrap(), "ciao!");
        assert!(!bin.join("$IABC123.txt").exists());

        let other = items.iter().find(|i| i.name == "y.bin").unwrap();
        assert_eq!(purge(&other.id).unwrap(), 3);
        assert!(list_in(&[bin]).is_empty());
        assert!(purge("/etc/passwd").is_err());
    }
}
