//! The result table and the regression check. A `harness = false` bench has no
//! `#[test]`, so `tests/bench_compare.rs` includes this file and tests it.

pub struct Row {
    pub name: String,
    pub median: f64,
    pub p95: f64,
}

pub fn table(rows: &[Row]) -> String {
    let mut out = format!("{:<20}{:>12}{:>12}  unit\n", "name", "median", "p95");
    for r in rows {
        out += &format!("{:<20}{:>12.3}{:>12.3}  ms\n", r.name, r.median, r.p95);
    }
    out
}

/// Reads what [`table`] wrote; comment and header lines are skipped.
pub fn parse(text: &str) -> Vec<Row> {
    text.lines()
        .filter_map(|line| {
            let mut w = line.split_whitespace();
            Some(Row {
                name: w.next()?.to_string(),
                median: w.next()?.parse().ok()?,
                p95: w.next()?.parse().ok()?,
            })
        })
        .collect()
}

/// The change report and whether it passes: every baseline row is there and
/// neither its median nor its p95 grew by more than `limit` percent.
pub fn compare(base: &[Row], now: &[Row], limit: f64) -> (String, bool) {
    let mut out = format!("{:<20}{:>12}{:>12}\n", "name", "median %", "p95 %");
    let mut ok = !base.is_empty();
    for b in base {
        let Some(n) = now.iter().find(|n| n.name == b.name) else {
            out += &format!("{:<20}  missing\n", b.name);
            ok = false;
            continue;
        };
        // A zero baseline gives inf or NaN: both fail.
        let change = |new: f64, old: f64| (new / old - 1.0) * 100.0;
        let (m, p) = (change(n.median, b.median), change(n.p95, b.p95));
        let pass = m <= limit && p <= limit;
        ok &= pass;
        let flag = if pass { "" } else { "  SLOWER" };
        out += &format!("{:<20}{m:>+12.1}{p:>+12.1}{flag}\n", b.name);
    }
    (out, ok)
}
