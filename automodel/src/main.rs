//! Command line of `wangungis-automodel`. Output is short and plain: it is read
//! by a language model that reviews the buildings.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use wangungis_automodel::assemble::{assemble, report};
use wangungis_automodel::footprints::segment_footprints;
use wangungis_automodel::model::{Options, Style, level};
use wangungis_automodel::segment::segment;
use wangungis_automodel::shape::{Raster, reshape};
use wangungis_automodel::{
    Building, LevelReport, ProjectInfo, Result, Shape, building_dir, check_editable, read_json,
    read_points, write_json,
};
use wangungis_lod::RoofKind;

const HELP: &str = "wangungis-automodel: buildings in LOD 1, 2 and 3 from a classified point cloud
  segment <las> <work>                 find the buildings
      --footprints FILE    outlines from GeoJSON or Shapefile: a footprint with
                           building points is always modelled, others are skipped
  lod <1|2|3> <work> <ids> [options]   model them; ids: 12,15-40 or all
      --jobs N             threads (default 4)
      --roof flat|shed|gable|hip|mansard
      --parts one          one roof over the whole outline, not several parts
      --floor-height M     LOD 3
      --style house|shophouse|office|hall
      --door-side I        outline side that gets the door
  show <work> <ids>                    reports so far, flagged first
  reshape <work> <id> <rect|ortho|free>
  drop <work> <id> <reason...>         leave a building out (not a footprint one)
  keep <work> <id>                     take it back
  assemble <work> <out without extension>
  --help, --version
Official builds need a signed-in WangunGIS on this computer (not for --help and --version).";

const JOBS: usize = 4;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run(args: &[String]) -> Result<()> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if !matches!(
        args.first(),
        None | Some(&("help" | "-h" | "--help" | "--version" | "-V"))
    ) {
        wangungis_automodel::licence::require()?;
    }
    match args.as_slice() {
        [] | ["help" | "-h" | "--help", ..] => println!("{HELP}"),
        ["--version" | "-V", ..] => println!("wangungis-automodel {}", env!("CARGO_PKG_VERSION")),
        ["segment", las, work, rest @ ..] => {
            let work = Path::new(work);
            let info = match rest {
                [] => segment(Path::new(las), work)?,
                ["--footprints", file] => {
                    segment_footprints(Path::new(las), work, Path::new(file))?
                }
                _ => return Err(format!("unknown option\n{HELP}").into()),
            };
            // Levels made for an earlier segmentation belong to other outlines.
            for &id in &info.buildings {
                remove_levels(work, id)?;
            }
            println!(
                "{} buildings, {}/{} points covered, {:.1} s",
                info.buildings.len(),
                info.covered,
                info.points,
                info.seconds
            );
        }
        ["lod", lod, work, ids, rest @ ..] => {
            let lod: u8 = lod.parse().map_err(|_| "lod must be 1, 2 or 3")?;
            if !(1..=3).contains(&lod) {
                return Err("lod must be 1, 2 or 3".into());
            }
            let (options, jobs) = options(rest)?;
            let work = Path::new(work);
            let ids = ids_of(work, ids, true)?;
            lods(work, lod, &ids, &options, jobs)?;
        }
        ["show", work, ids] => show(Path::new(work), ids)?,
        ["reshape", work, id, shape] => {
            let shape = match *shape {
                "rect" => Shape::Rect,
                "ortho" => Shape::Ortho,
                "free" => Shape::Free,
                other => return Err(format!("unknown shape {other}: rect, ortho or free").into()),
            };
            let work = Path::new(work);
            let id = one(id)?;
            let old = building(work, id)?;
            let raster = Raster::open(work)?;
            let new = reshape(&raster, &old, &read_points(work, id)?, shape)?;
            write_json(&building_dir(work, id).join("building.json"), &new)?;
            remove_levels(work, id)?;
            println!(
                "{id} {shape:?} sides {} area {:.1} iou {:.2}; levels deleted, run lod again",
                new.sides.len(),
                new.area,
                new.iou
            );
        }
        ["drop", work, id, reason @ ..] if !reason.is_empty() => {
            mark(Path::new(work), one(id)?, Some(reason.join(" ")))?;
        }
        ["keep", work, id] => mark(Path::new(work), one(id)?, None)?,
        ["assemble", work, out] => {
            let s = assemble(Path::new(work), Path::new(out))?;
            println!(
                "{} buildings ({} dropped, {} unmodelled), {:.0} m2, {} windows, {} doors, roofs {:?}, parts {:?}, roof median p50 {} p90 {}, roof p90 over 1 m {}, flags {:?}, problems {:?}, cityjson skipped {}",
                s.count,
                s.dropped,
                s.unmodelled.len(),
                s.footprint_area,
                s.windows,
                s.doors,
                s.roofs,
                s.roof_parts,
                meters(s.roof_median_p50),
                meters(s.roof_median_p90),
                s.roof_p90_over_1m,
                s.flags,
                s.problems,
                s.cityjson_skipped
            );
            for (name, bytes) in &s.files {
                println!("  {name} {:.1} MB", *bytes as f64 / 1e6);
            }
        }
        _ => return Err(format!("unknown command or missing argument\n{HELP}").into()),
    }
    Ok(())
}

fn one(id: &str) -> Result<u32> {
    Ok(id.parse().map_err(|_| format!("not a building id: {id}"))?)
}

fn options(args: &[&str]) -> Result<(Options, usize)> {
    let mut options = Options::default();
    let mut jobs = JOBS;
    let mut it = args.iter();
    while let Some(&flag) = it.next() {
        let value = *it.next().ok_or_else(|| format!("{flag} needs a value"))?;
        let bad = || format!("bad value for {flag}: {value}");
        match flag {
            "--jobs" => jobs = value.parse().ok().filter(|&j| j > 0).ok_or_else(bad)?,
            "--roof" => options.roof = Some(RoofKind::parse(value).ok_or_else(bad)?),
            "--parts" if value == "one" => options.one_part = true,
            "--parts" => return Err(bad().into()),
            "--floor-height" => options.floor_height = Some(value.parse().map_err(|_| bad())?),
            "--style" => options.style = Some(Style::parse(value).ok_or_else(bad)?),
            "--door-side" => options.door_side = Some(value.parse().map_err(|_| bad())?),
            _ => return Err(format!("unknown option {flag}").into()),
        }
    }
    Ok((options, jobs))
}

fn building(work: &Path, id: u32) -> Result<Building> {
    read_json(&building_dir(work, id).join("building.json"))
}

/// `12,15-40` or `all`, in ascending order. With `kept_only`, `all` and ranges leave
/// dropped ones out.
fn ids_of(work: &Path, text: &str, kept_only: bool) -> Result<Vec<u32>> {
    let info: ProjectInfo = read_json(&work.join("project.json"))?;
    let mut ids = Vec::new();
    let span = |ids: &mut Vec<u32>, a: u32, b: u32| -> Result<()> {
        for &id in info.buildings.iter().filter(|&&id| a <= id && id <= b) {
            if !kept_only || a == b || building(work, id)?.dropped.is_none() {
                ids.push(id);
            }
        }
        Ok(())
    };
    if text == "all" {
        span(&mut ids, 0, u32::MAX)?;
    } else {
        for part in text.split(',') {
            let (a, b) = part.split_once('-').unwrap_or((part, part));
            let (a, b) = (one(a)?, one(b)?);
            span(&mut ids, a, b)?;
            // A range may span ids that were never given.
            if !info.buildings.iter().any(|&id| a <= id && id <= b) {
                return Err(format!("no building {part}").into());
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

fn remove_levels(work: &Path, id: u32) -> Result<()> {
    for lod in 1..=3 {
        for ext in ["hew", "json"] {
            let path: PathBuf = building_dir(work, id).join(format!("lod{lod}.{ext}"));
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
    }
    Ok(())
}

fn mark(work: &Path, id: u32, reason: Option<String>) -> Result<()> {
    let mut b = building(work, id)?;
    if reason.is_some() {
        check_editable(&b)?;
    }
    println!("{id} {}", if reason.is_some() { "dropped" } else { "kept" });
    b.dropped = reason;
    write_json(&building_dir(work, id).join("building.json"), &b)
}

fn meters(v: Option<f64>) -> String {
    v.map_or_else(|| "-".into(), |v| format!("{v:.2}"))
}

fn line(r: &LevelReport) -> String {
    let mut s = format!("{} lod{} {:.0}m2 h{:.1}", r.id, r.lod, r.area, r.height);
    if let Some(roof) = &r.roof {
        s += &format!(" {roof} med {}", meters(r.median));
    }
    if r.roof_parts > 1 {
        s += &format!(" parts {}", r.roof_parts);
    }
    if r.p90.is_some() {
        s += &format!(" p90 {}", meters(r.p90));
    }
    if r.windows + r.doors > 0 {
        s += &format!(" win {} door {}", r.windows, r.doors);
    }
    if !r.problems.is_empty() {
        s += &format!(" problems {:?}", r.problems);
    }
    if !r.flags.is_empty() {
        s += &format!(" [{}]", r.flags.join(","));
    }
    s + &format!(" {:.2}s", r.seconds)
}

fn lods(work: &Path, lod: u8, ids: &[u32], options: &Options, jobs: usize) -> Result<()> {
    let start = std::time::Instant::now();
    // A panic in the kernel is one building's failure, listed below.
    std::panic::set_hook(Box::new(|_| {}));
    let next = AtomicUsize::new(0);
    let mut done: Vec<(u32, std::result::Result<LevelReport, String>)> =
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..jobs.min(ids.len()))
                .map(|_| {
                    scope.spawn(|| {
                        let mut mine = Vec::new();
                        while let Some(&id) = ids.get(next.fetch_add(1, Ordering::Relaxed)) {
                            let r =
                                catch_unwind(AssertUnwindSafe(|| level(work, id, lod, options)))
                                    .map_or_else(
                                        |_| Err("panic while modelling".to_string()),
                                        |r| r.map_err(|e| e.to_string()),
                                    );
                            mine.push((id, r));
                        }
                        mine
                    })
                })
                .collect();
            workers
                .into_iter()
                .flat_map(|w| w.join().unwrap_or_default())
                .collect()
        });
    drop(std::panic::take_hook());
    done.sort_by_key(|d| d.0);
    let (mut ok, mut flagged, mut failed) = (0, 0, Vec::new());
    for (id, r) in &done {
        match r {
            Ok(r) => {
                ok += 1;
                flagged += usize::from(!r.flags.is_empty() || !r.problems.is_empty());
                println!("{}", line(r));
            }
            Err(e) => {
                println!("{id} FAILED: {e}");
                failed.push(id.to_string());
            }
        }
    }
    println!(
        "total {ok} made, {flagged} flagged, {} failed {}, {:.1} s",
        failed.len(),
        failed.join(","),
        start.elapsed().as_secs_f64()
    );
    if ok == 0 && !done.is_empty() {
        return Err("no building was made".into());
    }
    Ok(())
}

fn show(work: &Path, ids: &str) -> Result<()> {
    let mut rows = Vec::new();
    for id in ids_of(work, ids, false)? {
        let b = building(work, id)?;
        let mut highest = None;
        for lod in 1..=3 {
            highest = report(work, id, lod)?.or(highest);
        }
        let (flagged, mut text) = match &highest {
            Some(r) => (!r.flags.is_empty() || !r.problems.is_empty(), line(r)),
            None => (false, format!("{id} {:.0}m2 not modelled", b.area)),
        };
        if let Some(why) = &b.dropped {
            text += &format!(" DROPPED: {why}");
        }
        rows.push((!flagged, id, text));
    }
    rows.sort();
    for (_, _, text) in rows {
        println!("{text}");
    }
    Ok(())
}
