//! Self-check of the benchmark's regression check (`benches/hot_paths.rs`).

#[path = "../benches/hot_paths/compare.rs"]
mod compare;

use compare::{Row, compare, parse, table};

fn row(name: &str, median: f64, p95: f64) -> Row {
    Row {
        name: name.into(),
        median,
        p95,
    }
}

#[test]
fn a_slower_or_missing_row_fails() {
    let base = parse(&format!(
        "# comment\n{}",
        table(&[row("open", 100.0, 200.0)])
    ));
    assert_eq!(base.len(), 1);
    let passes = |now: &[Row]| compare(&base, now, 15.0).1;
    assert!(passes(&[row("open", 114.0, 100.0), row("new", 1.0, 1.0)]));
    assert!(!passes(&[row("open", 116.0, 200.0)]));
    assert!(!passes(&[row("open", 100.0, 231.0)]));
    assert!(!passes(&[row("save", 1.0, 1.0)]));
    assert!(!compare(&[], &base, 15.0).1);
}
