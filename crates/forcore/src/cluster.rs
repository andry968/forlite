//! Timeline Cluster (M10): agregasi SQL per bucket waktu untuk chart Event
//! Cluster di tab Timeline. Bucket diselaraskan dari mtime pertama, hanya
//! bucket aktif (berisi file) yang dikembalikan, dan dibatasi 72 bucket.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

use crate::db::{now_secs, Db};

pub const MAX_BUCKETS: usize = 72;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClusterBucket {
    pub start: i64,
    pub end: i64,
    pub allocated: i64,
    pub deleted: i64,
    pub total: i64,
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
    pub dated_files: i64,
    pub buckets: Vec<ClusterBucket>,
    pub notes: Vec<String>,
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
    }
    Ok(ClusterReport {
        generated_at: now_secs(),
        source_id,
        from,
        to,
        min: tmin,
        max: tmax,
        bucket_secs: bucket,
        dated_files,
        buckets,
        notes,
    })
}
