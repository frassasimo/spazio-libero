//! Spostamento di file e cartelle su un'altra memoria.
//! Sullo stesso disco è un semplice cambio di posto. Tra dischi diversi:
//! copia tutto, controlla che la copia sia completa, e solo dopo elimina l'originale.
//! Se qualcosa va storto, la copia parziale viene tolta e l'originale resta intatto.

use serde::Serialize;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::safety::{Env, is_under, protection_reason};

#[derive(Debug, Clone, Serialize)]
pub struct MoveOutcome {
    pub from: String,
    pub to: String,
    pub ok: bool,
    pub message: String,
    pub bytes: u64,
}

/// Dimensione totale di un file o di una cartella (senza seguire i collegamenti).
pub fn total_size(p: &Path) -> u64 {
    let Ok(md) = fs::symlink_metadata(p) else { return 0 };
    if md.file_type().is_symlink() {
        return 0;
    }
    if md.is_file() {
        return md.len();
    }
    fs::read_dir(p)
        .map(|rd| rd.flatten().map(|e| total_size(&e.path())).sum())
        .unwrap_or(0)
}

/// "foto.jpg" -> "foto (2).jpg" se esiste già.
pub fn unique_target(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if fs::symlink_metadata(&first).is_err() {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    (2..)
        .map(|i| dir.join(format!("{stem} ({i}){ext}")))
        .find(|p| fs::symlink_metadata(p).is_err())
        .unwrap()
}

pub(crate) fn copy_tree(src: &Path, dst: &Path, on_bytes: &mut dyn FnMut(u64)) -> io::Result<()> {
    let md = fs::symlink_metadata(src)?;
    if md.file_type().is_symlink() {
        return Ok(()); // i collegamenti non si copiano
    }
    if md.is_file() {
        let n = fs::copy(src, dst)?;
        if let Ok(t) = md.modified() {
            if let Ok(f) = fs::File::options().write(true).open(dst) {
                let _ = f.set_modified(t);
            }
        }
        on_bytes(n);
        return Ok(());
    }
    fs::create_dir(dst)?;
    for e in fs::read_dir(src)? {
        let e = e?;
        copy_tree(&e.path(), &dst.join(e.file_name()), on_bytes)?;
    }
    Ok(())
}

/// Controlla che si possa spostare `src` dentro `dest_dir`.
pub fn check(src: &Path, dest_dir: &Path, env: &Env) -> Result<(), String> {
    if let Some(r) = protection_reason(src, env) {
        return Err(format!("Protetto: {r}"));
    }
    if fs::symlink_metadata(src).is_err() {
        return Err("Non esiste più".into());
    }
    // Copiare un file solo nel cloud lo farebbe riscaricare da OneDrive.
    if crate::cloud::path_is_cloud_only(src) {
        return Err("È solo su OneDrive: non occupa spazio su questo disco".into());
    }
    if src.is_dir() {
        let n = crate::cloud::count_cloud_files(src);
        if n > 0 {
            return Err(format!(
                "Contiene {n} file che sono solo su OneDrive: spostandola verrebbero riscaricati. Sposta i singoli file che occupano spazio."
            ));
        }
    }
    if !dest_dir.is_dir() {
        return Err("La cartella di destinazione non esiste".into());
    }
    if is_under(dest_dir, src) {
        return Err("Non si può spostare una cartella dentro se stessa".into());
    }
    if src.parent().map(|p| crate::safety::norm(p) == crate::safety::norm(dest_dir)).unwrap_or(false) {
        return Err("È già in questa cartella".into());
    }
    if let Some(w) = &env.windir {
        if is_under(dest_dir, w) {
            return Err("Non si può spostare dentro la cartella di Windows".into());
        }
    }
    Ok(())
}

/// Sposta `src` dentro `dest_dir`. `on_bytes` riceve i byte copiati man mano.
pub fn move_one(src: &Path, dest_dir: &Path, env: &Env, on_bytes: &mut dyn FnMut(u64)) -> MoveOutcome {
    let from = src.to_string_lossy().into_owned();
    let fail = |m: String| MoveOutcome { from: from.clone(), to: String::new(), ok: false, message: m, bytes: 0 };
    if let Err(m) = check(src, dest_dir, env) {
        return fail(m);
    }
    let name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let target = unique_target(dest_dir, &name);
    let size = total_size(src);
    let to = target.to_string_lossy().into_owned();

    // Stesso disco: basta spostare.
    if fs::rename(src, &target).is_ok() {
        on_bytes(size);
        return MoveOutcome { from, to, ok: true, message: "Spostato".into(), bytes: size };
    }

    // Spazio libero sulla destinazione (se lo sappiamo).
    if let Some(free) = crate::drives::free_space(dest_dir) {
        if free < size {
            return fail(format!(
                "Spazio insufficiente: servono {}, liberi {}",
                crate::suggest::human(size),
                crate::suggest::human(free)
            ));
        }
    }

    let mut copied = 0u64;
    let res = copy_tree(src, &target, &mut |n| {
        copied += n;
        on_bytes(n);
    });
    let copy_ok = res.is_ok() && total_size(&target) == size;
    if !copy_ok {
        let _ = if target.is_dir() { fs::remove_dir_all(&target) } else { fs::remove_file(&target) };
        let why = res.err().map(|e| e.to_string()).unwrap_or_else(|| "copia incompleta".into());
        return fail(format!("Non spostato, l'originale è intatto: {why}"));
    }
    let removed = if fs::symlink_metadata(src).map(|m| m.is_dir()).unwrap_or(false) {
        fs::remove_dir_all(src)
    } else {
        fs::remove_file(src)
    };
    match removed {
        Ok(()) => MoveOutcome { from, to, ok: true, message: "Spostato".into(), bytes: size },
        Err(e) => MoveOutcome {
            from,
            to,
            ok: true,
            message: format!("Copiato, ma l'originale non si è potuto eliminare: {e}"),
            bytes: size,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_names() {
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join("a.txt"), "x").unwrap();
        fs::write(t.path().join("a (2).txt"), "x").unwrap();
        assert_eq!(unique_target(t.path(), "a.txt"), t.path().join("a (3).txt"));
        assert_eq!(unique_target(t.path(), "b"), t.path().join("b"));
    }

    #[test]
    fn copy_then_delete_keeps_content() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("src").join("Album");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("1.jpg"), vec![1u8; 1000]).unwrap();
        fs::write(src.join("sub/2.jpg"), vec![2u8; 500]).unwrap();
        let dst = t.path().join("dst");
        fs::create_dir_all(&dst).unwrap();
        // forza il percorso "copia" usando copy_tree direttamente
        let mut n = 0;
        copy_tree(&src, &dst.join("Album"), &mut |b| n += b).unwrap();
        assert_eq!(n, 1500);
        assert_eq!(total_size(&dst.join("Album")), 1500);

        let mut seen = 0;
        let out = move_one(&src, &t.path().join("dst2_missing"), &Env::default(), &mut |b| seen += b);
        assert!(!out.ok, "destinazione inesistente");
        let d2 = t.path().join("dst2");
        fs::create_dir_all(&d2).unwrap();
        let out = move_one(&src, &d2, &Env::default(), &mut |b| seen += b);
        assert!(out.ok, "{out:?}");
        assert!(!src.exists());
        assert_eq!(fs::read(d2.join("Album/sub/2.jpg")).unwrap(), vec![2u8; 500]);
        assert_eq!(seen, 1500);
    }

    #[test]
    fn refuses_into_itself_and_protected() {
        let t = tempfile::tempdir().unwrap();
        let a = t.path().join("a");
        fs::create_dir_all(a.join("b")).unwrap();
        assert!(check(&a, &a.join("b"), &Env::default()).is_err());
        let env = Env { windir: Some(t.path().join("a")), ..Default::default() };
        assert!(check(&a.join("b"), t.path(), &env).is_err());
    }
}
