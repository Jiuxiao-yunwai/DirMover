use super::json_store::normalized_text;
use crate::models::{FolderUsagePoint, ScanSnapshot};
use chrono::{DateTime, Months, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

const RETENTION: Months = Months::new(3);
const MIN_SCANS_PER_ROOT: usize = 30;

type FolderSizes = HashMap<String, Option<u64>>;
type Locations = BTreeMap<String, Vec<UsageSample>>;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
struct UsageSample {
    // The original single-scan format didn't record a timestamp.
    created_at_utc: Option<DateTime<Utc>>,
    // Older scans omit files directly under the root. Never infer their
    // total by summing child folders, or treat an unknown total as zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    total_allocated_bytes: Option<u64>,
    // null indicates an incomplete measurement. An absent key means the
    // folder was no longer present and its comparison history ends here.
    allocated_bytes: FolderSizes,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(from = "StoredHistory")]
pub(super) struct ScanHistory(Locations);

#[derive(Deserialize)]
#[serde(untagged)]
enum StoredHistory {
    Current(Locations),
    Legacy(Vec<(String, FolderSizes)>),
}

impl From<StoredHistory> for ScanHistory {
    fn from(stored: StoredHistory) -> Self {
        match stored {
            StoredHistory::Current(locations) => Self(locations),
            StoredHistory::Legacy(entries) => {
                let mut locations = Locations::new();
                for (root, allocated_bytes) in entries {
                    locations
                        .entry(normalized_text(&root))
                        .or_default()
                        .push(UsageSample {
                            created_at_utc: None,
                            total_allocated_bytes: None,
                            allocated_bytes,
                        });
                }
                Self(locations)
            }
        }
    }
}

impl ScanHistory {
    pub(super) fn points(&self, path: &Path, capacity: u64) -> Vec<FolderUsagePoint> {
        let mut readings = BTreeMap::new();
        let mut removed_at = None;
        if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
            && let Some(scans) = self.0.get(&normalized_text(&parent.to_string_lossy()))
        {
            let name = name.to_string_lossy().to_lowercase();
            removed_at = scans
                .iter()
                .find(|scan| !scan.allocated_bytes.contains_key(&name))
                .and_then(|scan| scan.created_at_utc);
            readings.extend(
                measurements(scans, &name, capacity)
                    .filter_map(|(date, bytes)| Some((date?, bytes))),
            );
        }
        // A path can also be scanned directly, including a drive root.
        // Prefer its exact total if both sources share a timestamp.
        if let Some(scans) = self.0.get(&normalized_text(&path.to_string_lossy())) {
            for scan in scans
                .iter()
                .take_while(|scan| scan.created_at_utc > removed_at)
            {
                if let (Some(date), Some(bytes)) = (scan.created_at_utc, scan.total_allocated_bytes)
                    && bytes <= capacity
                {
                    readings.insert(date, bytes);
                }
            }
        }
        readings
            .into_iter()
            .map(|(created_at_utc, allocated_bytes)| FolderUsagePoint {
                created_at_utc,
                allocated_bytes,
            })
            .collect()
    }

    pub(super) fn record(&mut self, snapshot: &mut ScanSnapshot, capacity: u64) {
        let scans = self.0.entry(normalized_text(&snapshot.root)).or_default();
        // Keep newest first even when overlapping scans finish out of order.
        let timestamp = Some(snapshot.created_at_utc);
        let index = scans.partition_point(|scan| scan.created_at_utc > timestamp);
        let mut allocated_bytes = FolderSizes::with_capacity(snapshot.folders.len());
        let mut complete = snapshot.root_errors == 0;
        for row in &mut snapshot.folders {
            let name = row.name.to_lowercase();
            let current = (row.measured && row.error_count == 0).then_some(row.allocated_bytes);
            complete &= current.is_some();
            row.change_bytes = current.and_then(|bytes| {
                let (_, previous) = measurements(&scans[index..], &name, capacity).next()?;
                i64::try_from(i128::from(bytes) - i128::from(previous)).ok()
            });
            allocated_bytes.insert(name, current);
        }
        scans.insert(
            index,
            UsageSample {
                created_at_utc: timestamp,
                total_allocated_bytes: complete
                    .then(|| snapshot.total_allocated_bytes())
                    .filter(|&bytes| bytes <= capacity),
                allocated_bytes,
            },
        );

        // Prune inactive locations too. A sample expires only when it is
        // outside both the calendar window and that location's newest 30.
        if let Some(cutoff) = snapshot.created_at_utc.checked_sub_months(RETENTION) {
            for scans in self.0.values_mut() {
                let recent = scans.partition_point(|scan| scan.created_at_utc >= Some(cutoff));
                scans.truncate(recent.max(MIN_SCANS_PER_ROOT));
            }
        }
    }
}

// A missing key ends the series. A later folder with the same name
// starts a new one. Incomplete measurements within a series are skipped.
fn measurements<'a>(
    scans: &'a [UsageSample],
    folder: &'a str,
    capacity: u64,
) -> impl Iterator<Item = (Option<DateTime<Utc>>, u64)> + 'a {
    scans
        .iter()
        .map_while(move |scan| Some((scan.created_at_utc, *scan.allocated_bytes.get(folder)?)))
        .filter_map(move |(date, size)| Some((date, size.filter(|&bytes| bytes <= capacity)?)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeDelta, TimeZone};
    use uuid::Uuid;

    fn scan(root: &str, created_at_utc: DateTime<Utc>) -> ScanSnapshot {
        ScanSnapshot {
            id: Uuid::new_v4(),
            root: root.to_string(),
            engine: "test".into(),
            created_at_utc,
            folders: vec![],
            links: vec![],
            root_bytes: 0,
            root_allocated_bytes: 0,
            root_errors: 0,
            root_files: 0,
        }
    }

    #[test]
    fn same_path_combines_direct_and_parent_readings_without_estimating_old_totals() {
        let history: ScanHistory = serde_json::from_value(serde_json::json!({
            "c:\\appdata": [
                {"CreatedAtUtc": "2026-01-05T00:00:00Z", "AllocatedBytes": {"local": 50}},
                {"CreatedAtUtc": "2026-01-03T00:00:00Z", "AllocatedBytes": {"local": 30}},
                {"CreatedAtUtc": "2026-01-02T00:00:00Z", "AllocatedBytes": {}}
            ],
            "c:\\appdata\\local": [
                {"CreatedAtUtc": "2026-01-06T00:00:00Z", "AllocatedBytes": {}, "TotalAllocatedBytes": 9999},
                {"CreatedAtUtc": "2026-01-05T00:00:00Z", "AllocatedBytes": {}, "TotalAllocatedBytes": 55},
                {"CreatedAtUtc": "2026-01-04T00:00:00Z", "AllocatedBytes": {"cache": 35}},
                {"CreatedAtUtc": "2026-01-03T12:00:00Z", "AllocatedBytes": {}, "TotalAllocatedBytes": 32},
                {"CreatedAtUtc": "2026-01-01T00:00:00Z", "AllocatedBytes": {}, "TotalAllocatedBytes": 10}
            ]
        })).unwrap();
        let points = history.points(Path::new("C:/AppData/Local/"), 100);
        assert_eq!(
            points
                .iter()
                .map(|point| point.allocated_bytes)
                .collect::<Vec<_>>(),
            [30, 32, 55]
        );
        let cache = history.points(Path::new("C:/AppData/Local/Cache"), 100);
        assert!(cache.is_empty());
    }

    #[test]
    fn drive_root_and_files_only_directories_need_no_parent_or_child_rows() {
        let mut history = ScanHistory::default();
        let mut snapshot = scan("C:/", Utc::now());
        snapshot.root_allocated_bytes = 42;
        history.record(&mut snapshot, 100);
        let points = history.points(Path::new("C:/"), 100);
        assert_eq!(points.len(), 1);
        assert_eq!(points[0].allocated_bytes, 42);
    }

    #[test]
    fn keeps_all_scans_within_three_calendar_months_including_the_cutoff() {
        let mut history = ScanHistory::default();
        let cutoff = Utc.with_ymd_and_hms(2024, 2, 29, 12, 0, 0).unwrap();
        let now = Utc.with_ymd_and_hms(2024, 5, 31, 12, 0, 0).unwrap();
        for seconds in -1..=40 {
            history.record(&mut scan("root", cutoff + TimeDelta::seconds(seconds)), 100);
        }
        history.record(&mut scan("root", now), 100);
        let scans = &history.0["root"];
        assert_eq!(scans.len(), 42);
        assert_eq!(scans[0].created_at_utc, Some(now));
        assert_eq!(scans.last().unwrap().created_at_utc, Some(cutoff));
    }

    #[test]
    fn inactive_roots_keep_their_newest_thirty_or_all_if_fewer_exist() {
        let mut history = ScanHistory::default();
        let start = Utc.with_ymd_and_hms(2025, 1, 1, 0, 0, 0).unwrap();
        history.record(&mut scan("rare", start), 100);
        for day in 0..35 {
            history.record(&mut scan("busy", start + TimeDelta::days(day)), 100);
        }
        // A later scan of another location also expires old entries.
        history.record(&mut scan("other", start + TimeDelta::days(200)), 100);
        assert_eq!(history.0["rare"].len(), 1);
        let scans = &history.0["busy"];
        assert_eq!(scans.len(), 30);
        assert_eq!(scans[0].created_at_utc, Some(start + TimeDelta::days(34)));
        assert_eq!(scans[29].created_at_utc, Some(start + TimeDelta::days(5)));

        let saved = serde_json::to_vec(&history).unwrap();
        let mut reloaded: ScanHistory = serde_json::from_slice(&saved).unwrap();
        for day in [202, 201] {
            reloaded.record(&mut scan("busy", start + TimeDelta::days(day)), 100);
        }
        let scans = &reloaded.0["busy"];
        assert_eq!(scans.len(), 30);
        assert_eq!(scans[0].created_at_utc, Some(start + TimeDelta::days(202)));
        assert_eq!(scans[1].created_at_utc, Some(start + TimeDelta::days(201)));
        assert_eq!(scans[29].created_at_utc, Some(start + TimeDelta::days(7)));
    }

    #[test]
    fn an_unreadable_folder_keeps_its_baseline_but_a_removed_one_does_not() {
        let sample = |size| UsageSample {
            created_at_utc: None,
            total_allocated_bytes: None,
            allocated_bytes: FolderSizes::from([("child".into(), size)]),
        };
        let mut scans = [sample(None), sample(Some(500)), sample(Some(50))];
        assert_eq!(measurements(&scans, "child", 100).next(), Some((None, 50)));
        scans[1].allocated_bytes.clear();
        assert_eq!(measurements(&scans, "child", 100).next(), None);
    }
}
