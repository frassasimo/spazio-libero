//! Voce «Analizza con SpazioLibero» nel tasto destro di Esplora file.
//! Si scrive solo nella parte del registro dell'utente (HKCU), senza amministratore.
//! Senza firma digitale, su Windows 11 compare sotto «Mostra altre opzioni».

/// Le tre chiavi: cartella, sfondo di una cartella aperta, disco.
pub const KEYS: [(&str, &str); 3] = [
    ("Software\\Classes\\Directory\\shell\\SpazioLibero", "%1"),
    ("Software\\Classes\\Directory\\Background\\shell\\SpazioLibero", "%V"),
    ("Software\\Classes\\Drive\\shell\\SpazioLibero", "%1"),
];

pub const LABEL: &str = "Analizza con SpazioLibero";

/// Riga di comando registrata: l'eseguibile con --analizza e il percorso.
pub fn command(exe: &str, arg: &str) -> String {
    format!("\"{exe}\" --analizza \"{arg}\"")
}

/// Il percorso passato da Esplora file dopo --analizza.
pub fn path_from_args<I: IntoIterator<Item = String>>(args: I) -> Option<String> {
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a == "--analizza" {
            // "C:\" diventa C:" se Esplora chiude le virgolette male: lo ripara
            return it.next().map(|p| p.trim_end_matches('"').to_string()).filter(|p| !p.is_empty()).map(|p| if p.len() == 2 && p.ends_with(':') { p + "\\" } else { p });
        }
    }
    None
}

#[cfg(windows)]
pub fn set(enabled: bool, exe: &str) -> Result<(), String> {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    for (key, arg) in KEYS {
        if enabled {
            let (k, _) = hkcu.create_subkey(key).map_err(|e| e.to_string())?;
            k.set_value("", &LABEL).map_err(|e| e.to_string())?;
            k.set_value("Icon", &format!("\"{exe}\",0")).map_err(|e| e.to_string())?;
            let (c, _) = k.create_subkey("command").map_err(|e| e.to_string())?;
            c.set_value("", &command(exe, arg)).map_err(|e| e.to_string())?;
        } else {
            // Tocco il registro solo se la voce c'è davvero.
            if hkcu.open_subkey(key).is_ok() {
                let _ = hkcu.delete_subkey_all(key);
            }
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn set(_enabled: bool, _exe: &str) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args() {
        let a = |v: &[&str]| path_from_args(v.iter().map(|s| s.to_string()));
        assert_eq!(a(&["app.exe", "--analizza", "D:\\Foto"]).as_deref(), Some("D:\\Foto"));
        assert_eq!(a(&["app.exe", "--analizza", "C:\\\""]).as_deref(), Some("C:\\"));
        assert_eq!(a(&["app.exe", "--analizza", "E:"]).as_deref(), Some("E:\\"));
        assert_eq!(a(&["app.exe"]), None);
        assert_eq!(a(&["app.exe", "--analizza"]), None);
        assert_eq!(command("C:\\P\\SpazioLibero.exe", "%1"), "\"C:\\P\\SpazioLibero.exe\" --analizza \"%1\"");
    }
}
