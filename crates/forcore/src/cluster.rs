//! Timeline Cluster (M10): agregasi SQL per bucket waktu untuk chart Event
//! Cluster di tab Timeline. Bucket diselaraskan dari mtime pertama, hanya
//! bucket aktif (berisi file) yang dikembalikan, dan dibatasi 72 bucket.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

use crate::db::{now_secs, Db};

pub const MAX_BUCKETS: usize = 72;
pub const MAX_LANES: usize = 24;
const MAX_LANE_COLUMNS: i64 = 240;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClusterBucket {
    pub start: i64,
    pub end: i64,
    pub allocated: i64,
    pub deleted: i64,
    pub total: i64,
}

/// Sel aktivitas satu lane pada satu bucket waktu (chart swimlane).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClusterCell {
    pub start: i64,
    pub end: i64,
    pub allocated: i64,
    pub deleted: i64,
    pub total: i64,
}

/// Lane Event Cluster: satu kelompok path (folder top-level) dengan
/// sel-sel waktu berisi aktivitas file, dipakai diagram timeline.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClusterLane {
    pub key: String,
    pub label: String,
    pub allocated: i64,
    pub deleted: i64,
    pub total: i64,
    pub cells: Vec<ClusterCell>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClusterReport {
    pub generated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<i64>,
    pub min: Option<i64>,
    pub max: Option<i64>,
    pub bucket_secs: i64,
    pub lane_bucket_secs: i64,
    pub dated_files: i64,
    pub buckets: Vec<ClusterBucket>,
    pub lanes: Vec<ClusterLane>,
    pub notes: Vec<String>,
}

/// Pilih ukuran bucket untuk lane timeline supaya jumlah kolom tetap wajar
/// (maksimal MAX_LANE_COLUMNS) dan grafik mudah dibaca.
fn pick_lane_bucket(span: i64) -> i64 {
    const CANDIDATES: [i64; 6] = [
        3600,
        6 * 3600,
        86400,
        7 * 86400,
        30 * 86400,
        365 * 86400,
    ];
    let span = span.max(1);
    for c in CANDIDATES {
        if (span + c - 1) / c <= MAX_LANE_COLUMNS {
            return c;
        }
    }
    *CANDIDATES.last().unwrap()
}

/// Bangun cluster event untuk seluruh case (`source_id = None`) atau satu
/// source. `from`/`to` membatasi rentang mtime (inklusif). `bucket_secs`
/// memaksa ukuran bucket; kalau None dipilih otomatis dari rentang.
pub fn build(
    db: &Db,
    source_id: Option<i64>,
    from: Option<i64>,
    to: Option<i64>,
    bucket_secs: Option<i64>,
) -> Result<ClusterReport> {
    if let Some(sid) = source_id {
        if db.source_by_id(sid)?.is_none() {
            bail!("source #{sid} not found");
        }
    }
    let lo_bound = from.filter(|v| *v > 0).unwrap_or(0);
    let hi_bound = to.filter(|v| *v > 0).unwrap_or(i64::MAX / 2);

    let (tmin, tmax, dated_files): (Option<i64>, Option<i64>, i64) = db.conn.query_row(
        "SELECT MIN(n.mtime), MAX(n.mtime), COUNT(*)
         FROM node n JOIN volume v ON v.id = n.volume_id
         WHERE n.kind=1 AND n.mtime > 0 AND n.mtime >= ?1 AND n.mtime <= ?2
           AND (?3 IS NULL OR v.source_id = ?3)",
        rusqlite::params![lo_bound, hi_bound, source_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let mut notes = Vec::new();
    let mut buckets: Vec<ClusterBucket> = Vec::new();
    let mut lane_bucket_secs = 0i64;
    let mut lanes: Vec<ClusterLane> = Vec::new();
    let mut bucket = bucket_secs.unwrap_or(0);
    if let (Some(lo), Some(hi)) = (tmin, tmax) {
        if bucket <= 0 {
            let span = (hi - lo).max(1);
            bucket = if span <= 2 * 86400 {
                3600
            } else if span <= 90 * 86400 {
                86400
            } else {
                7 * 86400
            };
        }
        // Batasi ukuran bucket supaya jumlah bucket tetap wajar.
        bucket = bucket.clamp(60, 366 * 86400);
        let mut stmt = db.conn.prepare(
            "SELECT ?2 + ((n.mtime - ?2) / ?1) * ?1 AS b,
                    SUM(CASE WHEN n.deleted=0 THEN 1 ELSE 0 END),
                    SUM(CASE WHEN n.deleted=1 THEN 1 ELSE 0 END)
             FROM node n JOIN volume v ON v.id = n.volume_id
             WHERE n.kind=1 AND n.mtime > 0 AND n.mtime >= ?3 AND n.mtime <= ?4
               AND (?5 IS NULL OR v.source_id = ?5)
             GROUP BY b ORDER BY b",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![bucket, lo, lo_bound, hi_bound, source_id],
            |r| {
                let start: i64 = r.get(0)?;
                let allocated: i64 = r.get(1)?;
                let deleted: i64 = r.get(2)?;
                Ok(ClusterBucket {
                    start,
                    end: (start + bucket).min(hi),
                    allocated,
                    deleted,
                    total: allocated + deleted,
                })
            },
        )?;
        buckets = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        if buckets.len() > MAX_BUCKETS {
            let factor = (buckets.len() + MAX_BUCKETS - 1) / MAX_BUCKETS;
            let mut merged: Vec<ClusterBucket> = Vec::new();
            for (i, b) in buckets.into_iter().enumerate() {
                let idx = i / factor;
                if merged.len() <= idx {
                    merged.push(ClusterBucket {
                        start: b.start,
                        end: b.end,
                        allocated: 0,
                        deleted: 0,
                        total: 0,
                    });
                }
                let m = &mut merged[idx];
                m.end = b.end;
                m.allocated += b.allocated;
                m.deleted += b.deleted;
                m.total += b.total;
            }
            buckets = merged;
            notes.push(format!(
                "clustered into {} groups of {} buckets",
                buckets.len(),
                factor
            ));
        }

        // Swimlane Event Cluster: satu lane per folder top-level (file di
        // root masuk lane "/(root)"), sel waktu berisi jumlah file.
        lane_bucket_secs = pick_lane_bucket(hi - lo);
        struct RawLane {
            key: String,
            allocated: i64,
            deleted: i64,
            cells: Vec<ClusterCell>,
        }
        let mut stmt = db.conn.prepare(
            "SELECT CASE WHEN instr(substr(COALESCE(n.path, ''), 2), '/') > 0
                          THEN '/' || substr(n.path, 2, instr(substr(n.path, 2), '/') - 1)
                          ELSE '/(root)' END AS lane,
                    ?2 + ((n.mtime - ?2) / ?1) * ?1 AS b,
                    SUM(CASE WHEN n.deleted=0 THEN 1 ELSE 0 END),
                    SUM(CASE WHEN n.deleted=1 THEN 1 ELSE 0 END)
             FROM node n JOIN volume v ON v.id = n.volume_id
             WHERE n.kind=1 AND n.mtime > 0 AND n.mtime >= ?3 AND n.mtime <= ?4
               AND (?5 IS NULL OR v.source_id = ?5)
             GROUP BY lane, b ORDER BY lane, b",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![lane_bucket_secs, lo, lo_bound, hi_bound, source_id],
            |r| {
                let key: String = r.get(0)?;
                let start: i64 = r.get(1)?;
                let allocated: i64 = r.get(2)?;
                let deleted: i64 = r.get(3)?;
                Ok((key, start, allocated, deleted))
            },
        )?;
        let mut map: std::collections::BTreeMap<String, RawLane> =
            std::collections::BTreeMap::new();
        for row in rows {
            let (key, start, allocated, deleted) = row?;
            let entry = map.entry(key.clone()).or_insert_with(|| RawLane {
                key,
                allocated: 0,
                deleted: 0,
                cells: Vec::new(),
            });
            entry.allocated += allocated;
            entry.deleted += deleted;
            entry.cells.push(ClusterCell {
                start,
                end: start + lane_bucket_secs,
                allocated,
                deleted,
                total: allocated + deleted,
            });
        }
        let mut all: Vec<RawLane> = map.into_values().collect();
        all.sort_by(|a, b| {
            (b.allocated + b.deleted)
                .cmp(&(a.allocated + a.deleted))
                .then(a.key.cmp(&b.key))
        });
        if all.len() > MAX_LANES {
            let tail: Vec<RawLane> = all.split_off(MAX_LANES - 1);
            let mut oa = 0i64;
            let mut od = 0i64;
            let mut merged: std::collections::BTreeMap<i64, ClusterCell> =
                std::collections::BTreeMap::new();
            for l in tail {
                oa += l.allocated;
                od += l.deleted;
                for c in l.cells {
                    let e = merged.entry(c.start).or_insert(ClusterCell {
                        start: c.start,
                        end: c.end,
                        allocated: 0,
                        deleted: 0,
                        total: 0,
                    });
                    e.allocated += c.allocated;
                    e.deleted += c.deleted;
                    e.total += c.total;
                }
            }
            all.push(RawLane {
                key: "Other".to_string(),
                allocated: oa,
                deleted: od,
                cells: merged.into_values().collect(),
            });
            notes.push(format!(
                "{} smaller path clusters merged into Other",
                MAX_LANES
            ));
        }
        lanes = all
            .into_iter()
            .map(|l| ClusterLane {
                key: l.key.clone(),
                label: l.key,
                allocated: l.allocated,
                deleted: l.deleted,
                total: l.allocated + l.deleted,
                cells: l.cells,
            })
            .collect();
    }
    Ok(ClusterReport {
        generated_at: now_secs(),
        source_id,
        from,
        to,
        min: tmin,
        max: tmax,
        bucket_secs: bucket,
        lane_bucket_secs,
        dated_files,
        buckets,
        lanes,
        notes,
    })
}
