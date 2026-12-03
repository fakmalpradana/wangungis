//! `prune_cache`: least recently used caches go first, until the rest fit.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use proptest::prelude::*;
use wangungis_pointcloud::prune_cache;

fn temp_dir(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "wangungis-pointcloud-prune-{name}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&path).unwrap();
    path
}

/// A file of `bytes` bytes in `dir`, last modified `age` ago.
fn file(dir: &Path, name: &str, bytes: u64, age: Duration) -> PathBuf {
    let path = dir.join(name);
    let f = File::create(&path).unwrap();
    f.set_len(bytes).unwrap();
    f.set_modified(SystemTime::now() - age).unwrap();
    path
}

fn mins(n: u64) -> Duration {
    Duration::from_secs(n * 60)
}

#[test]
fn oldest_caches_go_first_until_the_rest_fit() {
    let dir = temp_dir("lru");
    let old = file(&dir, "a-1.wpc", 300, mins(30));
    let mid = file(&dir, "b-2.wpc", 300, mins(20));
    let new = file(&dir, "c-3.wpc", 300, mins(10));

    let freed = prune_cache(&dir, 650, &[]).unwrap();

    assert_eq!(freed, 300);
    assert!(!old.exists());
    assert!(mid.exists());
    assert!(new.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nothing_goes_when_the_cache_fits() {
    let dir = temp_dir("fits");
    let a = file(&dir, "a-1.wpc", 300, mins(30));
    let b = file(&dir, "b-2.wpc", 300, mins(10));

    assert_eq!(prune_cache(&dir, 600, &[]).unwrap(), 0);
    assert!(a.exists());
    assert!(b.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn kept_caches_stay_even_over_the_limit() {
    let dir = temp_dir("keep");
    let kept = file(&dir, "a-1.wpc", 300, mins(30));
    let other = file(&dir, "b-2.wpc", 300, mins(10));

    let freed = prune_cache(&dir, 0, std::slice::from_ref(&kept)).unwrap();

    assert_eq!(freed, 300);
    assert!(kept.exists());
    assert!(!other.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn files_it_did_not_write_are_left_alone() {
    let dir = temp_dir("foreign");
    let notes = file(&dir, "notes.txt", 500, mins(60));
    let bare = file(&dir, "wpc", 500, mins(60));
    let nested = dir.join("sub");
    fs::create_dir(&nested).unwrap();
    let inside = file(&nested, "deep-1.wpc", 500, mins(60));
    let cache = file(&dir, "a-1.wpc", 300, mins(10));

    let freed = prune_cache(&dir, 0, &[]).unwrap();

    assert_eq!(freed, 300);
    assert!(!cache.exists());
    assert!(notes.exists());
    assert!(bare.exists());
    assert!(inside.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stale_temp_files_go_and_live_ones_stay() {
    let dir = temp_dir("temp");
    // Left by an import whose process was killed two days ago.
    let stale = file(
        &dir,
        "a-1.wpc.4242.tmp",
        300,
        Duration::from_secs(2 * 24 * 3600),
    );
    // An import running right now, maybe in another window.
    let live = file(&dir, "b-2.wpc.4343.tmp", 300, mins(1));
    let cache = file(&dir, "c-3.wpc", 300, mins(10));

    // The limit holds everything: only the stale temp file goes.
    let freed = prune_cache(&dir, u64::MAX, &[]).unwrap();

    assert_eq!(freed, 300);
    assert!(!stale.exists());
    assert!(live.exists());
    assert!(cache.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_missing_cache_folder_is_not_an_error() {
    let dir = temp_dir("missing").join("not-yet");
    assert_eq!(prune_cache(&dir, 0, &[]).unwrap(), 0);
    assert!(!dir.exists());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]
    /// Whatever the sizes, ages and limit: the rest fits (or is all kept), the
    /// freed count is honest, and no deleted cache was newer than a remaining
    /// one that could have gone instead.
    #[test]
    fn pruning_keeps_the_newest_that_fit(
        files in prop::collection::vec((0u64..2_000, any::<bool>()), 0..12),
        limit in 0u64..10_000,
    ) {
        let dir = temp_dir("prop");
        // Distinct ages, one minute apart: index 0 is the oldest.
        let made: Vec<(PathBuf, u64, bool, u64)> = files
            .iter()
            .enumerate()
            .map(|(i, &(bytes, keep))| {
                let age = (files.len() - i) as u64;
                let path = file(&dir, &format!("c{i}-{i:016x}.wpc"), bytes, mins(age));
                (path, bytes, keep, age)
            })
            .collect();
        let keep: Vec<PathBuf> = made.iter().filter(|m| m.2).map(|m| m.0.clone()).collect();

        let freed = prune_cache(&dir, limit, &keep).unwrap();

        let (gone, left): (Vec<_>, Vec<_>) = made.iter().partition(|m| !m.0.exists());
        prop_assert!(gone.iter().all(|m| !m.2), "a kept cache was deleted");
        prop_assert_eq!(freed, gone.iter().map(|m| m.1).sum::<u64>());
        let total: u64 = left.iter().map(|m| m.1).sum();
        prop_assert!(total <= limit || left.iter().all(|m| m.2), "over the limit with deletable caches left");
        let newest_gone = gone.iter().min_by_key(|m| m.3);
        let oldest_left = left.iter().filter(|m| !m.2).map(|m| m.3).max();
        if let (Some(g), Some(l)) = (newest_gone, oldest_left) {
            // Ages: bigger is older. Everything deleted is older than everything deletable that stayed.
            prop_assert!(g.3 > l, "deleted a newer cache before an older one");
        }
        if let Some(g) = newest_gone {
            // The last deletion was needed: without it the rest would not fit.
            prop_assert!(total + g.1 > limit, "deleted more than needed");
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
