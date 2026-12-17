//! Aggiornamenti dall'app: controlla l'ultima versione pubblicata su GitHub,
//! scarica l'installer e lo avvia. L'installer chiude e riapre l'app da solo.

use serde::{Deserialize, Serialize};
use std::io::Read;

/// Repository da cui arrivano le versioni (deve essere pubblico).
const REPO: &str = "frassasimo/spazio-libero";

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    body: Option<String>,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
}

#[derive(Serialize)]
pub struct UpdateInfo {
    pub current: String,
    pub latest: String,
    pub available: bool,
    pub notes: String,
    pub url: Option<String>,
    pub size: u64,
    /// Indirizzo dell'impronta SHA-256 pubblicata insieme all'installer.
    pub checksum_url: Option<String>,
}

/// Legge un file ".sha256": la prima parola è l'impronta in esadecimale.
pub fn parse_checksum(text: &str) -> Option<String> {
    let h = text.split_whitespace().next()?.trim_start_matches('\u{feff}').to_ascii_lowercase();
    (h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit())).then_some(h)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn parse(v: &str) -> Vec<u64> {
    v.trim_start_matches('v').split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

/// true se `latest` è più nuova di `current` (confronto numerico 1.2.10 > 1.2.9).
pub fn is_newer(latest: &str, current: &str) -> bool {
    parse(latest) > parse(current)
}

fn agent() -> ureq::Agent {
    // TLS di Windows (schannel): niente librerie crittografiche in più.
    let tls = native_tls::TlsConnector::new().expect("TLS non disponibile");
    ureq::AgentBuilder::new()
        .tls_connector(std::sync::Arc::new(tls))
        .timeout(std::time::Duration::from_secs(30))
        .user_agent("SpazioLibero-updater")
        .build()
}

#[tauri::command]
pub async fn check_update() -> Result<UpdateInfo, String> {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let rel: Release = agent()
        .get(&url)
        .call()
        .map_err(|e| format!("Impossibile controllare gli aggiornamenti: {e}"))?
        .into_json()
        .map_err(|e| e.to_string())?;
    let setup = rel
        .assets
        .iter()
        .find(|a| a.name.ends_with("-setup.exe") && a.name.contains("x64"));
    let latest = rel.tag_name.trim_start_matches('v').to_string();
    Ok(UpdateInfo {
        available: is_newer(&latest, &current) && setup.is_some(),
        current,
        latest,
        notes: rel.body.unwrap_or_default(),
        url: setup.map(|a| a.browser_download_url.clone()),
        size: setup.map(|a| a.size).unwrap_or(0),
        checksum_url: setup
            .and_then(|s| rel.assets.iter().find(|a| a.name == format!("{}.sha256", s.name)))
            .map(|a| a.browser_download_url.clone()),
    })
}

/// Scarica l'installer dalla pagina delle versioni di GitHub e lo avvia.
#[tauri::command]
pub async fn install_update(url: String, checksum_url: Option<String>, app: tauri::AppHandle) -> Result<(), String> {
    let prefix = format!("https://github.com/{REPO}/releases/download/");
    if !url.starts_with(&prefix) || checksum_url.as_ref().is_some_and(|c| !c.starts_with(&prefix)) {
        return Err("Indirizzo di aggiornamento non valido".into());
    }
    let resp = agent().get(&url).call().map_err(|e| format!("Download non riuscito: {e}"))?;
    let mut bytes = Vec::new();
    resp.into_reader()
        .take(500 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Download interrotto: {e}"))?;
    if bytes.len() < 1024 || &bytes[..2] != b"MZ" {
        return Err("Il file scaricato non è un installer valido".into());
    }
    // Dalla 0.8 ogni versione pubblica anche l'impronta dell'installer:
    // se c'è, il file scaricato deve corrispondere esattamente.
    if let Some(c) = checksum_url {
        let text = agent().get(&c).call().map_err(|e| format!("Controllo non riuscito: {e}"))?.into_string().map_err(|e| e.to_string())?;
        let expected = parse_checksum(&text).ok_or("Impronta dell'aggiornamento non valida")?;
        if sha256_hex(&bytes) != expected {
            return Err("Il file scaricato non corrisponde a quello pubblicato: aggiornamento annullato. Riprova più tardi.".into());
        }
    }
    let path = std::env::temp_dir().join("SpazioLibero-aggiornamento-setup.exe");
    std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
    // /P = solo barra di avanzamento, /UPDATE = riapre l'app al termine.
    std::process::Command::new(&path)
        .args(["/P", "/UPDATE"])
        .spawn()
        .map_err(|e| format!("Impossibile avviare l'installer: {e}"))?;
    app.exit(0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{is_newer, parse_checksum, sha256_hex};

    #[test]
    fn checksums() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let line = "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD  SpazioLibero_0.8.0_x64-setup.exe\r\n";
        assert_eq!(parse_checksum(line).as_deref(), Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
        assert_eq!(parse_checksum("ciao"), None);
    }

    #[test]
    fn versions() {
        assert!(is_newer("0.3.0", "0.2.0"));
        assert!(is_newer("v0.2.10", "0.2.9"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
    }
}
