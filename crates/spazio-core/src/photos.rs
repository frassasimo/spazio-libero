//! Foto e video doppi: copie identiche (stesso contenuto) e foto simili
//! (stessa immagine salvata più volte, ridimensionata o ricompressa).
//! Solo lettura: propone, l'utente sceglie, e si sposta nel Cestino.

use base64::Engine;
use image::{DynamicImage, GenericImageView, imageops::FilterType};
use rayon::prelude::*;
use serde::Serialize;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use crate::category::{Category, category_of, extension};
use crate::safety::{Env, protection_reason};
use crate::scan::{Node, for_each_file};
use crate::suggest;

#[derive(Debug, Clone, Serialize)]
pub struct Photo {
    pub path: String,
    pub size: u64,
    pub modified: u64,
    pub width: u32,
    pub height: u32,
    /// Miniatura JPEG come data URL (vuota per i video).
    pub thumb: String,
    /// true per il file consigliato da tenere (il migliore del gruppo).
    pub keep: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Group {
    /// "identical" oppure "similar"
    pub kind: &'static str,
    pub category: Category,
    /// Spazio recuperabile tenendo solo il file consigliato.
    pub wasted: u64,
    pub items: Vec<Photo>,
}

const DECODABLE: &[&str] = &["jpg", "jpeg", "png", "webp", "bmp"];
const MAX_PHOTOS: usize = 8000;

/// Impronta "differenza" a 64 bit: due foto uguali a occhio hanno impronte vicine.
pub fn dhash(img: &DynamicImage) -> u64 {
    let small = img.resize_exact(9, 8, FilterType::Triangle).to_luma8();
    let mut h = 0u64;
    for y in 0..8 {
        for x in 0..8 {
            h <<= 1;
            if small.get_pixel(x, y)[0] > small.get_pixel(x + 1, y)[0] {
                h |= 1;
            }
        }
    }
    h
}

pub(crate) fn thumb_data_url(img: &DynamicImage) -> String {
    let t = img.thumbnail(160, 160).to_rgb8();
    let mut buf = Cursor::new(Vec::new());
    if image::DynamicImage::ImageRgb8(t)
        .write_to(&mut buf, image::ImageFormat::Jpeg)
        .is_err()
    {
        return String::new();
    }
    format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(buf.into_inner()))
}

struct Decoded {
    path: PathBuf,
    size: u64,
    modified: u64,
    w: u32,
    h: u32,
    hash: u64,
    img: DynamicImage,
}

fn to_photo(d: &Decoded, keep: bool) -> Photo {
    Photo {
        path: d.path.to_string_lossy().into_owned(),
        size: d.size,
        modified: d.modified,
        width: d.w,
        height: d.h,
        thumb: thumb_data_url(&d.img),
        keep,
    }
}

/// Raggruppa le impronte entro `max_dist` bit di differenza (union-find).
pub fn cluster(hashes: &[u64], max_dist: u32) -> Vec<Vec<usize>> {
    let n = hashes.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn root(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    for i in 0..n {
        for j in i + 1..n {
            if (hashes[i] ^ hashes[j]).count_ones() <= max_dist {
                let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                if a != b {
                    parent[a] = b;
                }
            }
        }
    }
    let mut groups: std::collections::HashMap<usize, Vec<usize>> = Default::default();
    for i in 0..n {
        let r = root(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    groups.into_values().filter(|g| g.len() > 1).collect()
}

/// Cerca foto e video doppi nell'albero già scansionato.
pub fn find(tree: &Node, root: &Path, env: &Env) -> Vec<Group> {
    let mut groups = Vec::new();

    // 1) Copie identiche di foto e video (stesso contenuto, controllato byte per byte con BLAKE3).
    let o = suggest::Options { duplicate_min: 50 * 1024, limit: 500, ..Default::default() };
    let dups = suggest::duplicates(tree, root, env, &o);
    let mut by_group: std::collections::BTreeMap<u32, Vec<suggest::Suggestion>> = Default::default();
    for d in dups.into_iter().filter(|d| matches!(d.category, Category::Image | Category::Video)) {
        by_group.entry(d.group.unwrap_or(0)).or_default().push(d);
    }
    let mut identical_paths = std::collections::HashSet::new();
    for (_, list) in by_group {
        let keep_path = list[0].reason.trim_start_matches("Copia identica di ").to_string();
        let category = list[0].category;
        let size = list[0].size;
        let mut paths: Vec<(String, u64, bool)> = vec![(keep_path, 0, true)];
        paths.extend(list.iter().map(|s| (s.path.clone(), s.modified, false)));
        let items: Vec<Photo> = paths
            .into_par_iter()
            .map(|(p, m, keep)| {
                let (thumb, w, h) = if category == Category::Image {
                    image::open(&p).map(|img| (thumb_data_url(&img), img.width(), img.height())).unwrap_or_default()
                } else {
                    (String::new(), 0, 0)
                };
                Photo { path: p, size, modified: m, width: w, height: h, thumb, keep }
            })
            .collect();
        for it in &items {
            identical_paths.insert(it.path.clone());
        }
        groups.push(Group { kind: "identical", category, wasted: size * (items.len() as u64 - 1), items });
    }

    // 2) Foto simili (non identiche): stessa immagine in versioni diverse.
    let mut candidates: Vec<(PathBuf, u64, u64)> = Vec::new();
    for_each_file(tree, root, &mut |p, n| {
        let ext = extension(&n.name).unwrap_or_default();
        if n.cloud_bytes == 0
            && n.size >= 30 * 1024
            && DECODABLE.contains(&ext.as_str())
            && category_of(&n.name, false) == Category::Image
            && protection_reason(p, env).is_none()
            && !identical_paths.contains(&*p.to_string_lossy())
        {
            candidates.push((p.to_path_buf(), n.size, n.modified));
        }
    });
    candidates.sort_by(|a, b| b.1.cmp(&a.1));
    candidates.truncate(MAX_PHOTOS);

    let decoded: Vec<Decoded> = candidates
        .into_par_iter()
        .filter_map(|(path, size, modified)| {
            let img = image::open(&path).ok()?;
            let (w, h) = img.dimensions();
            let hash = dhash(&img);
            // tiene in memoria solo una versione piccola, per le miniature
            let img = img.thumbnail(320, 320);
            Some(Decoded { path, size, modified, w, h, hash, img })
        })
        .collect();
    let hashes: Vec<u64> = decoded.iter().map(|d| d.hash).collect();
    for mut g in cluster(&hashes, 4) {
        // da tenere: la risoluzione più alta, poi il file più grande
        g.sort_by_key(|&i| std::cmp::Reverse((decoded[i].w as u64 * decoded[i].h as u64, decoded[i].size)));
        let items: Vec<Photo> = g.iter().enumerate().map(|(k, &i)| to_photo(&decoded[i], k == 0)).collect();
        let wasted = items.iter().filter(|p| !p.keep).map(|p| p.size).sum();
        groups.push(Group { kind: "similar", category: Category::Image, wasted, items });
    }

    groups.sort_by(|a, b| b.wasted.cmp(&a.wasted));
    groups.truncate(300);
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{Progress, scan};
    use image::{Rgb, RgbImage};

    fn picture(w: u32, h: u32, seed: u32) -> RgbImage {
        RgbImage::from_fn(w, h, |x, y| {
            let v = ((x * 255 / w) ^ (y * 255 / h).wrapping_mul(seed)) as u8;
            Rgb([v, v.wrapping_add(40), 255 - v])
        })
    }

    #[test]
    fn never_opens_cloud_only_photos() {
        let t = tempfile::tempdir().unwrap();
        let big = picture(800, 600, 3);
        big.save(t.path().join("originale.png")).unwrap();
        image::imageops::resize(&big, 400, 300, FilterType::Triangle).save(t.path().join("piccola.jpg")).unwrap();
        let mut tree = scan(t.path(), &Progress::default());
        crate::scan::mark_cloud(&mut tree, t.path(), &t.path().join("piccola.jpg"));
        assert!(find(&tree, t.path(), &Env::default()).is_empty());
    }

    #[test]
    fn cluster_groups_close_hashes() {
        let g = cluster(&[0b0000, 0b0001, 0xFFFF_FFFF_0000_0000, 0b0011], 2);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].len(), 3);
    }

    #[test]
    fn finds_resized_copy_and_keeps_biggest() {
        let t = tempfile::tempdir().unwrap();
        let big = picture(800, 600, 3);
        big.save(t.path().join("originale.png")).unwrap();
        image::imageops::resize(&big, 400, 300, FilterType::Triangle).save(t.path().join("piccola.jpg")).unwrap();
        picture(800, 600, 7).save(t.path().join("diversa.png")).unwrap();

        let tree = scan(t.path(), &Progress::default());
        let groups = find(&tree, t.path(), &Env::default());
        let similar: Vec<_> = groups.iter().filter(|g| g.kind == "similar").collect();
        assert_eq!(similar.len(), 1, "{groups:?}");
        let names: Vec<_> = similar[0].items.iter().map(|p| (p.path.rsplit(['/', '\\']).next().unwrap().to_string(), p.keep)).collect();
        assert!(names.contains(&("originale.png".into(), true)));
        assert!(names.contains(&("piccola.jpg".into(), false)));
        assert!(similar[0].items[0].thumb.starts_with("data:image/jpeg;base64,"));
    }
}
