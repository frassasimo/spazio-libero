//! Categorie dei file in base all'estensione.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Folder,
    Video,
    Image,
    Audio,
    Document,
    Archive,
    App,
    Temp,
    Other,
}

pub fn extension(name: &str) -> Option<String> {
    let (stem, ext) = name.rsplit_once('.')?;
    if stem.is_empty() {
        return None; // file come ".gitignore"
    }
    Some(ext.to_ascii_lowercase())
}

pub fn category_of(name: &str, is_dir: bool) -> Category {
    if is_dir {
        return Category::Folder;
    }
    let Some(ext) = extension(name) else { return Category::Other };
    match ext.as_str() {
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "flv" | "webm" | "m4v" | "mpg" | "mpeg" | "ts" => {
            Category::Video
        }
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "tif" | "tiff" | "webp" | "heic" | "raw" | "cr2"
        | "nef" | "arw" | "dng" | "psd" | "svg" => Category::Image,
        "mp3" | "wav" | "flac" | "aac" | "ogg" | "m4a" | "wma" | "opus" => Category::Audio,
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp" | "txt"
        | "rtf" | "csv" | "md" | "epub" => Category::Document,
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "iso" | "img" | "cab" => {
            Category::Archive
        }
        "exe" | "msi" | "msix" | "appx" | "dll" | "sys" | "pak" | "vpk" | "bundle" => Category::App,
        "tmp" | "temp" | "bak" | "old" | "dmp" | "log" | "etl" | "chk" => Category::Temp,
        _ => Category::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories() {
        assert_eq!(category_of("Film.MKV", false), Category::Video);
        assert_eq!(category_of("setup.exe", false), Category::App);
        assert_eq!(category_of(".gitignore", false), Category::Other);
        assert_eq!(category_of("noext", false), Category::Other);
        assert_eq!(category_of("foto.jpg", true), Category::Folder);
    }
}
