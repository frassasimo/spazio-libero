//! Motore di SpazioLibero: scansione, pulizia cache, suggerimenti, eliminazione sicura.
//! Nessuna dipendenza dall'interfaccia, così si può testare da solo.

pub mod advisor;
pub mod archive;
pub mod apps;
pub mod category;
pub mod cleaner;
pub mod cloud;
pub mod compress;
pub mod disksize;
pub mod drives;
pub mod fastscan;
pub mod dupdirs;
pub mod history;
pub mod hogs;
pub mod knownfolders;
pub mod folders;
pub mod games;
pub mod health;
pub mod mover;
pub mod onedrive;
pub mod photos;
pub mod programs;
pub mod recycle;
pub mod safety;
pub mod scan;
pub mod search;
pub mod shellmenu;
pub mod suggest;
pub mod system;
pub mod undo;
#[cfg(windows)]
pub mod wmiq;

/// Nei test: rende assoluto un percorso stile "/a/b" anche su Windows ("C:/a/b").
#[cfg(test)]
pub(crate) fn abs(p: &str) -> std::path::PathBuf {
    if cfg!(windows) { format!("C:{p}").into() } else { p.into() }
}
