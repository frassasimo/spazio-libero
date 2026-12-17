//! Storico: spazio libero giorno per giorno e un riassunto leggero di ogni analisi.
//! Serve a dire cosa è cresciuto ("+6 GB in Download da lunedì") e a stimare
//! quando un disco sarà pieno. È una stima: va sempre presentata come tale.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::scan::Node;

const DAY: f64 = 86_400.0;
/// Campioni dello stesso disco più vicini di così si sostituiscono.
const SAMPLE_GAP: u64 = 6 * 3600;
const MAX_SAMPLES: usize = 3000;
const KEEP_SECS: u64 = 400 * 86_400;
const SNAPSHOTS_PER_ROOT: usize = 5;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Sample {
    pub t: u64,
    pub drive: String,
    pub free: u64,
    pub total: u64,
}

/// Riassunto di un'analisi: cartella (percorso relativo, "" = radice) -> spazio sul disco.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Snapshot {
    pub t: u64,
    pub sizes: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct History {
    pub samples: Vec<Sample>,
    /// Per radice analizzata (es. "C:\\"), le ultime analisi.
    pub snapshots: BTreeMap<String, Vec<Snapshot>>,
    /// Ultima notifica "disco pieno tra..." per disco.
    pub forecast_notice: BTreeMap<String, u64>,
}

fn key(drive: &str) -> String {
    drive.trim_end_matches(['\\', '/']).to_lowercase()
}

impl History {
    pub fn add_sample(&mut self, s: Sample) {
        let k = key(&s.drive);
        if let Some(last) = self.samples.iter_mut().rev().find(|x| key(&x.drive) == k) {
            if s.t >= last.t && s.t - last.t < SAMPLE_GAP {
                *last = s;
                return;
            }
        }
        let cutoff = s.t.saturating_sub(KEEP_SECS);
        self.samples.retain(|x| x.t >= cutoff);
        self.samples.push(s);
        if self.samples.len() > MAX_SAMPLES {
            let extra = self.samples.len() - MAX_SAMPLES;
            self.samples.drain(..extra);
        }
    }

    /// L'analisi con cui confrontare: la più recente di almeno 20 ore prima,
    /// altrimenti la più vecchia che c'è.
    pub fn baseline(&self, root: &str, now: u64) -> Option<&Snapshot> {
        let list = self.snapshots.get(&key(root))?;
        list.iter()
            .filter(|s| s.t + 20 * 3600 <= now)
            .max_by_key(|s| s.t)
            .or_else(|| list.iter().filter(|s| s.t < now).min_by_key(|s| s.t))
    }

    pub fn add_snapshot(&mut self, root: &str, snap: Snapshot) {
        let list = self.snapshots.entry(key(root)).or_default();
        list.push(snap);
        list.sort_by_key(|s| s.t);
        // tiene la più vecchia (per i confronti lunghi) e le più recenti
        while list.len() > SNAPSHOTS_PER_ROOT {
            list.remove(1);
        }
    }
}

/// Riassunto dell'albero: cartelle da `min` byte in su, fino a `max_depth` livelli.
pub fn snapshot_of(tree: &Node, t: u64, min: u64, max_depth: usize) -> Snapshot {
    fn walk(n: &Node, path: &str, depth: usize, min: u64, max: usize, out: &mut BTreeMap<String, u64>) {
        out.insert(path.to_string(), n.on_disk);
        if depth >= max {
            return;
        }
        for c in n.children.iter().filter(|c| c.is_dir && c.on_disk >= min) {
            let p = if path.is_empty() { c.name.to_string() } else { format!("{path}\\{}", c.name) };
            walk(c, &p, depth + 1, min, max, out);
        }
    }
    let mut sizes = BTreeMap::new();
    walk(tree, "", 0, min, max_depth, &mut sizes);
    Snapshot { t, sizes }
}

/// Le cartelle cresciute (o calate) di almeno `min_delta`, le più precise:
/// una cartella non compare se una sua sottocartella spiega quasi tutta la crescita.
pub fn grown(base: &Snapshot, now: &Snapshot, min_delta: u64) -> Vec<(String, i64)> {
    let delta = |p: &str| -> Option<i64> {
        let new = *now.sizes.get(p)? as i64;
        let old = base.sizes.get(p).copied().map(|x| x as i64).unwrap_or(0);
        Some(new - old)
    };
    let mut out: Vec<(String, i64)> = Vec::new();
    for p in now.sizes.keys() {
        let Some(d) = delta(p) else { continue };
        if d.unsigned_abs() < min_delta || p.is_empty() {
            continue;
        }
        let prefix = format!("{p}\\");
        let explained = now
            .sizes
            .keys()
            .filter(|c| c.starts_with(&prefix))
            .filter_map(|c| delta(c))
            .any(|cd| cd.signum() == d.signum() && cd.abs() * 10 >= d.abs() * 7);
        if !explained {
            out.push((p.clone(), d));
        }
    }
    out.sort_by_key(|(_, d)| std::cmp::Reverse(d.abs()));
    out.truncate(10);
    out
}

/// Riassunto della settimana per Bit (idea 19): "C: è cresciuto di 3 GB, quasi tutto in Download".
/// Una riga per disco cambiato di almeno 1 GB negli ultimi 7 giorni.
pub fn weekly_summary(h: &History, now: u64) -> Vec<String> {
    const GB: i64 = 1_000_000_000;
    let week = 7 * 86_400;
    let mut drives: Vec<String> = h.samples.iter().map(|s| key(&s.drive)).collect();
    drives.sort();
    drives.dedup();
    let mut out = Vec::new();
    for d in drives {
        let pts: Vec<&Sample> = h.samples.iter().filter(|s| key(&s.drive) == d && s.t <= now).collect();
        let Some(last) = pts.iter().max_by_key(|s| s.t) else { continue };
        // il campione più recente di almeno 6 giorni fa (entro 10)
        let Some(first) = pts.iter().filter(|s| s.t + week - 86_400 <= last.t && s.t + 10 * 86_400 >= last.t).max_by_key(|s| s.t) else { continue };
        let change = first.free as i64 - last.free as i64; // spazio occupato in più
        if change.abs() < GB {
            continue;
        }
        let name = last.drive.trim_end_matches('\\').to_string();
        let mut line = if change > 0 {
            format!("{name} è cresciuto di {}", crate::suggest::human(change as u64))
        } else {
            format!("su {name} si sono liberati {}", crate::suggest::human((-change) as u64))
        };
        // la cartella che spiega la crescita, dalle ultime due analisi della settimana
        if change > 0 {
            if let Some(list) = h.snapshots.get(&d) {
                let mut l: Vec<&Snapshot> = list.iter().filter(|s| s.t + 10 * 86_400 >= now).collect();
                l.sort_by_key(|s| s.t);
                if l.len() >= 2 {
                    if let Some((p, delta)) = grown(l[0], l[l.len() - 1], (change / 4).max(GB / 2) as u64).into_iter().find(|(_, x)| *x > 0) {
                        let folder = p.rsplit('\\').next().unwrap_or(&p).to_string();
                        line.push_str(if delta * 10 >= change * 7 { ", quasi tutto in " } else { ", soprattutto in " });
                        line.push_str(&folder);
                    }
                }
            }
        }
        out.push(line);
    }
    out
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Forecast {
    pub drive: String,
    pub free: u64,
    pub total: u64,
    /// Quanto è cresciuto lo spazio occupato nel periodo (negativo se è calato).
    pub change: i64,
    /// Giorni coperti da `change`.
    pub change_days: f64,
    /// Crescita media al giorno (byte).
    pub per_day: f64,
    /// Giorni stimati prima che il disco sia pieno (solo se si sta riempiendo).
    pub days_left: Option<f64>,
}

/// Stima su un disco, dagli ultimi 30 giorni di campioni (regressione lineare).
pub fn forecast(samples: &[Sample], drive: &str, now: u64) -> Option<Forecast> {
    let k = key(drive);
    let pts: Vec<&Sample> = samples
        .iter()
        .filter(|s| key(&s.drive) == k && s.t + 30 * 86_400 >= now && s.t <= now)
        .collect();
    if pts.len() < 3 {
        return None;
    }
    let first = pts.iter().min_by_key(|s| s.t)?;
    let last = pts.iter().max_by_key(|s| s.t)?;
    let span = (last.t - first.t) as f64 / DAY;
    if span < 2.0 {
        return None;
    }
    let used = |s: &Sample| s.total.saturating_sub(s.free) as f64;
    let n = pts.len() as f64;
    let xs: Vec<f64> = pts.iter().map(|s| (s.t - first.t) as f64 / DAY).collect();
    let ys: Vec<f64> = pts.iter().map(|s| used(s)).collect();
    let (mx, my) = (xs.iter().sum::<f64>() / n, ys.iter().sum::<f64>() / n);
    let sxx: f64 = xs.iter().map(|x| (x - mx).powi(2)).sum();
    let sxy: f64 = xs.iter().zip(&ys).map(|(x, y)| (x - mx) * (y - my)).sum();
    let per_day = if sxx > 0.0 { sxy / sxx } else { 0.0 };

    // Variazione degli ultimi 7 giorni (o di tutto il periodo, se più corto).
    let week_ago = last.t.saturating_sub(7 * 86_400);
    let from = pts.iter().filter(|s| s.t <= week_ago).max_by_key(|s| s.t).copied().unwrap_or(first);
    let change = used(last) as i64 - used(from) as i64;
    let change_days = (last.t - from.t) as f64 / DAY;

    // Sotto i 100 MB al giorno la previsione non dice niente di utile.
    let days_left = (per_day > 100e6).then(|| last.free as f64 / per_day).filter(|d| *d <= 365.0);
    Some(Forecast { drive: last.drive.clone(), free: last.free, total: last.total, change, change_days, per_day, days_left })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1_000_000_000;
    fn s(day: u64, free_gb: u64) -> Sample {
        Sample { t: 1_000_000_000 + day * 86_400, drive: "C:\\".into(), free: free_gb * GB, total: 500 * GB }
    }

    #[test]
    fn forecast_filling_disk() {
        // perde 1 GB al giorno, 40 GB liberi alla fine
        let v: Vec<Sample> = (0..=10).map(|d| s(d, 50 - d)).collect();
        let f = forecast(&v, "c:", v.last().unwrap().t).unwrap();
        assert!((f.per_day - GB as f64).abs() < 1e6, "{f:?}");
        assert!((f.days_left.unwrap() - 40.0).abs() < 0.5);
        assert_eq!(f.change, 7 * GB as i64);
        assert!((f.change_days - 7.0).abs() < 1e-9);
    }

    #[test]
    fn no_forecast_when_stable_or_few_samples() {
        let v: Vec<Sample> = (0..=10).map(|d| s(d, 50)).collect();
        assert_eq!(forecast(&v, "C:\\", v.last().unwrap().t).unwrap().days_left, None);
        assert!(forecast(&v[..2], "C:\\", v[1].t).is_none());
        assert!(forecast(&v, "D:\\", v.last().unwrap().t).is_none());
    }

    #[test]
    fn samples_close_together_are_merged() {
        let mut h = History::default();
        h.add_sample(s(0, 50));
        let mut b = s(0, 49);
        b.t += 3600;
        h.add_sample(b.clone());
        assert_eq!(h.samples, vec![b]);
        h.add_sample(s(1, 48));
        assert_eq!(h.samples.len(), 2);
    }

    fn snap(t: u64, v: &[(&str, u64)]) -> Snapshot {
        Snapshot { t, sizes: v.iter().map(|(k, x)| (k.to_string(), x * GB)).collect() }
    }

    #[test]
    fn grown_points_to_deepest_folder() {
        let old = snap(0, &[("", 100), ("Users", 60), ("Users\\s", 50), ("Users\\s\\Downloads", 10), ("Windows", 30)]);
        let new = snap(9, &[("", 107), ("Users", 67), ("Users\\s", 57), ("Users\\s\\Downloads", 16), ("Windows", 30), ("Games", 1)]);
        let g = grown(&old, &new, GB / 2);
        // Downloads spiega quasi tutto (6 di 7): Users e Users\s non compaiono
        assert_eq!(g, vec![("Users\\s\\Downloads".to_string(), 6 * GB as i64), ("Games".to_string(), GB as i64)]);
    }

    #[test]
    fn baseline_prefers_a_day_old_snapshot() {
        let mut h = History::default();
        let day = 86_400;
        h.add_snapshot("C:\\", snap(0, &[]));
        h.add_snapshot("C:\\", snap(5 * day, &[]));
        h.add_snapshot("C:\\", snap(6 * day - 3600, &[]));
        assert_eq!(h.baseline("c:", 6 * day).unwrap().t, 5 * day);
        for i in 0..10 {
            h.add_snapshot("C:\\", snap(10 * day + i, &[]));
        }
        let list = &h.snapshots["c:"];
        assert_eq!(list.len(), SNAPSHOTS_PER_ROOT);
        assert_eq!(list[0].t, 0, "tiene la più vecchia");
    }

    #[test]
    fn weekly_summary_lines() {
        let now = 1_800_000_000;
        let d = 86_400;
        let mut h = History::default();
        h.samples.push(Sample { t: now - 7 * d, drive: "C:\\".into(), free: 40_000_000_000, total: 500_000_000_000 });
        h.samples.push(Sample { t: now, drive: "C:\\".into(), free: 37_000_000_000, total: 500_000_000_000 });
        h.samples.push(Sample { t: now - 7 * d, drive: "D:\\".into(), free: 400_000_000_000, total: 1_000_000_000_000 });
        h.samples.push(Sample { t: now, drive: "D:\\".into(), free: 400_200_000_000, total: 1_000_000_000_000 });
        let mut a = BTreeMap::new();
        a.insert("".to_string(), 100_000_000_000u64);
        a.insert("Users\\S\\Downloads".to_string(), 1_000_000_000u64);
        let mut b = a.clone();
        b.insert("".to_string(), 103_000_000_000);
        b.insert("Users\\S\\Downloads".to_string(), 3_800_000_000);
        h.snapshots.insert("c:".into(), vec![Snapshot { t: now - 6 * d, sizes: a }, Snapshot { t: now - d, sizes: b }]);
        let s = weekly_summary(&h, now);
        assert_eq!(s.len(), 1, "{s:?}"); // D: cambiato meno di 1 GB
        assert!(s[0].starts_with("C: è cresciuto di 3.0 GB"), "{s:?}");
        assert!(s[0].ends_with("in Downloads"), "{s:?}");
    }
}
