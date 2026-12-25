//! The clouds of one project: what is in memory, what each view needs, and which
//! point lies under a ray. A thread reads the cache, so a view never waits for disk.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};

use crate::{ChunkInfo, CloudFile, CloudInfo, CloudPoint, ImportError};

/// Points on screen per square of the point's size. Above 1, as points overlap.
const DENSITY: f64 = 4.0;
/// Points of a chunk kept in memory at most, whatever the budget. Well under
/// wgpu's default buffer limit of 256 MB.
pub const MAX_CHUNK_POINTS: u64 = 1_000_000;
pub const MIN_POINT_SIZE: f32 = 1.0;
pub const MAX_POINT_SIZE: f32 = 8.0;
pub const MIN_DRAW_BUDGET: u64 = 200_000;
pub const MAX_DRAW_BUDGET: u64 = 5_000_000;
/// Fewest points worth asking the disk for.
const MIN_READ: u64 = 8_192;
const MAX_IN_FLIGHT: usize = 16;
/// Points per read of [`Area::read`].
const AREA_BATCH: u64 = 65_536;
/// Points taken in per frame, so that uploading never stalls one.
const POINTS_PER_POLL: usize = 1_000_000;
/// Among points in the cone, those this far behind the nearest count as the same
/// surface, as a share of the distance. The one closest to the ray wins among them.
const SAME_SURFACE: f64 = 0.01;

/// What a cloud's points are coloured by.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ColorMode {
    /// The colour in the cache: the LAS's RGB, or its height ramp without RGB.
    #[default]
    File,
    /// Blue, green, red over the cloud's own Z range.
    Height,
    /// [`class_color`] of the LAS class.
    Class,
}

/// Colours of the ASPRS classes 0..=18, then grey for any other. Our own values.
pub const CLASS_COLORS: [[u8; 3]; 20] = [
    [190, 130, 220], // never classified
    [195, 170, 135], // unclassified
    [150, 95, 40],   // ground
    [150, 200, 60],  // low vegetation
    [60, 160, 60],   // medium vegetation
    [20, 90, 45],    // high vegetation
    [215, 60, 45],   // building
    [240, 70, 190],  // low noise
    [240, 190, 20],  // reserved
    [30, 110, 220],  // water
    [100, 45, 30],   // rail
    [40, 40, 45],    // road surface
    [0, 175, 175],   // reserved
    [245, 130, 30],  // wire guard
    [120, 180, 245], // wire conductor
    [90, 60, 200],   // tower
    [140, 20, 90],   // insulator
    [110, 130, 30],  // bridge deck
    [250, 140, 150], // high noise
    [150, 150, 150], // any other
];

/// The colour of a LAS class, as the shader picks it from [`CLASS_COLORS`].
pub fn class_color(class: u8) -> [u8; 3] {
    CLASS_COLORS[usize::from(class).min(CLASS_COLORS.len() - 1)]
}

/// A mode a later version may add reads as the file colours.
fn saved_color_mode<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ColorMode, D::Error> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Known(ColorMode),
        Other(serde::de::IgnoredAny),
    }
    Ok(match serde::Deserialize::deserialize(d)? {
        Raw::Known(mode) => mode,
        Raw::Other(_) => ColorMode::File,
    })
}

/// Project-local box. Points outside it are hidden.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Slice {
    pub min: [f64; 3],
    pub max: [f64; 3],
}

impl Slice {
    pub fn contains(&self, p: [f64; 3]) -> bool {
        (0..3).all(|k| p[k] >= self.min[k] && p[k] <= self.max[k])
    }

    fn overlaps(&self, min: [f64; 3], size: [f64; 3]) -> bool {
        (0..3).all(|k| min[k] <= self.max[k] && min[k] + size[k] >= self.min[k])
    }
}

/// What a frame looks through.
#[derive(Debug, Clone, Copy)]
pub struct View {
    pub eye: [f64; 3],
    /// With the eye at the origin, column-major.
    pub view_proj: [[f32; 4]; 4],
    /// Pixels per unit of size: at distance 1, or at any distance when
    /// `parallel`.
    pub focal_px: f64,
    /// A parallel projection: distance does not shrink what is shown.
    pub parallel: bool,
    /// Pixels per screen point. A point's edge is its cloud's size times this.
    pub scale: f64,
}

#[derive(Debug)]
struct Chunk {
    info: ChunkInfo,
    points: Vec<CloudPoint>,
    /// How many this view draws.
    draw: u64,
    /// How many to hold: at least what is drawn, and never less than the floor.
    wanted: u64,
    /// The renderer's copy is out of date.
    dirty: bool,
    pending: bool,
    failed: bool,
}

#[derive(Debug)]
pub struct Cloud {
    pub id: u32,
    pub source: PathBuf,
    pub info: CloudInfo,
    pub visible: bool,
    /// Edge of a drawn point, in screen points.
    pub point_size: f32,
    /// Where it was moved to from its place in the LAS, in meters. The LAS and the
    /// cache stay as they are.
    pub offset: [f64; 3],
    /// Bit `c % 32` of word `c / 32` set: LAS class `c` is hidden.
    pub hidden_classes: [u32; 8],
    pub color_mode: ColorMode,
    cache: PathBuf,
    chunks: Vec<Chunk>,
}

impl Cloud {
    /// Points of this cloud in memory now.
    pub fn held_points(&self) -> u64 {
        self.chunks.iter().map(|c| c.points.len() as u64).sum()
    }

    pub fn name(&self) -> String {
        self.source
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    }
}

/// A project's clouds as its companion file keeps them (`<project>.pointcloud.json`).
/// Apart from the project file, whose format stays as it is.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SavedClouds {
    pub frame: [f64; 3],
    pub clouds: Vec<SavedCloud>,
    pub point_size: f32,
    pub draw_budget: u64,
    pub snap: bool,
    pub slice: Option<Slice>,
    pub slice_on: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SavedCloud {
    /// Relative to the project's folder when it lies inside it.
    pub path: PathBuf,
    pub visible: bool,
    /// `None` in files from before each cloud had its own: the file's `point_size`.
    #[serde(default)]
    pub point_size: Option<f32>,
    #[serde(default)]
    pub offset: [f64; 3],
    /// Hidden LAS classes, sorted. Empty in files from before classes.
    #[serde(default)]
    pub hidden_classes: Vec<u8>,
    /// The file's colours in files from before the modes.
    #[serde(default, deserialize_with = "saved_color_mode")]
    pub color_mode: ColorMode,
}

/// Whether `class` is hidden in `mask`. Values past 255 (a damaged cache) wrap.
fn class_hidden(mask: &[u32; 8], class: u16) -> bool {
    mask[usize::from(class / 32) & 7] >> (class % 32) & 1 == 1
}

/// The companion file of a project at `project`.
pub fn saved_clouds_path(project: &std::path::Path) -> PathBuf {
    let mut name = project.as_os_str().to_owned();
    name.push(".pointcloud.json");
    PathBuf::from(name)
}

enum Job {
    Add(u32, Box<CloudFile>),
    Read {
        id: u32,
        chunk: usize,
        start: u64,
        count: u64,
    },
    Remove(u32),
}

struct Answer {
    id: u32,
    chunk: usize,
    start: u64,
    asked: u64,
    points: Result<Vec<CloudPoint>, String>,
}

/// One chunk's turn in a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DrawChunk {
    pub id: u32,
    pub chunk: usize,
    pub count: u32,
    /// The cloud's, in screen points.
    pub point_size: f32,
    /// The cloud's.
    pub offset: [f64; 3],
    /// The cloud's hidden classes, as in `Cloud::hidden_classes`. The shader drops
    /// them; their points still count toward the draw budget.
    pub hidden_classes: [u32; 8],
    /// The cloud's.
    pub color_mode: ColorMode,
    /// The cloud's lowest and highest Z, project-local and before its offset, like
    /// [`ChangedChunk::min`].
    pub height: [f64; 2],
}

/// A chunk whose points changed, to be uploaded again.
#[derive(Debug)]
pub struct ChangedChunk<'a> {
    pub id: u32,
    pub chunk: usize,
    /// Project-local, before the cloud's offset: moving needs no upload.
    pub min: [f64; 3],
    pub size: [f64; 3],
    pub points: &'a [CloudPoint],
}

pub struct CloudSet {
    clouds: Vec<Cloud>,
    /// World position of the project's zero. Set by the first cloud of a project
    /// without an origin.
    pub frame: [f64; 3],
    /// Most points drawn in a frame.
    pub draw_budget: u64,
    /// Most points in memory.
    pub load_budget: u64,
    /// Edge of a drawn point for a cloud that has not been given its own.
    pub point_size: f32,
    /// Points can be snapped to.
    pub snap: bool,
    /// The box last drawn, kept while it is off.
    pub slice: Option<Slice>,
    pub slice_on: bool,
    /// The cloud being moved, which nothing should snap to: it travels with the pointer.
    pub moving: Option<u32>,
    jobs: Option<Sender<Job>>,
    answers: Option<Receiver<Answer>>,
    in_flight: usize,
    /// Points those reads will bring, already counted against the budget.
    in_flight_points: u64,
    next_id: u32,
    /// Ids the renderer should drop.
    removed: Vec<u32>,
    /// What went wrong reading, for the status bar.
    pub error: Option<String>,
    draws: Vec<DrawChunk>,
}

impl Default for CloudSet {
    fn default() -> Self {
        Self {
            clouds: Vec::new(),
            frame: [0.0; 3],
            draw_budget: 2_000_000,
            load_budget: 5_000_000,
            point_size: 2.0,
            snap: true,
            slice: None,
            slice_on: false,
            moving: None,
            jobs: None,
            answers: None,
            in_flight: 0,
            in_flight_points: 0,
            next_id: 0,
            removed: Vec::new(),
            error: None,
            draws: Vec::new(),
        }
    }
}

impl std::fmt::Debug for CloudSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloudSet")
            .field("clouds", &self.clouds.len())
            .finish_non_exhaustive()
    }
}

fn reader_thread(jobs: Receiver<Job>, answers: Sender<Answer>) {
    let mut files = std::collections::HashMap::new();
    for job in jobs {
        match job {
            Job::Add(id, file) => {
                files.insert(id, file);
            }
            Job::Remove(id) => {
                files.remove(&id);
            }
            Job::Read {
                id,
                chunk,
                start,
                count,
            } => {
                let points = match files.get_mut(&id) {
                    Some(file) => file.read(chunk, start, count).map_err(|e| e.to_string()),
                    None => Ok(Vec::new()),
                };
                let answer = Answer {
                    id,
                    chunk,
                    start,
                    asked: count,
                    points,
                };
                if answers.send(answer).is_err() {
                    return;
                }
            }
        }
    }
}

impl CloudSet {
    pub fn clouds(&self) -> &[Cloud] {
        &self.clouds
    }

    pub fn is_empty(&self) -> bool {
        self.clouds.is_empty()
    }

    /// Starts showing an opened cache. Its points arrive over the next frames.
    pub fn add(&mut self, file: CloudFile, source: PathBuf) -> u32 {
        if self.jobs.is_none() {
            let (jobs, job_rx) = channel();
            let (answer_tx, answers) = channel();
            std::thread::spawn(move || reader_thread(job_rx, answer_tx));
            self.jobs = Some(jobs);
            self.answers = Some(answers);
        }
        let id = self.next_id;
        self.next_id += 1;
        let info = file.info.clone();
        let chunks = info
            .chunks
            .iter()
            .map(|c| Chunk {
                info: *c,
                points: Vec::new(),
                draw: 0,
                wanted: 0,
                dirty: false,
                pending: false,
                failed: false,
            })
            .collect();
        let cache = file.path.clone();
        self.send(Job::Add(id, Box::new(file)));
        self.clouds.push(Cloud {
            id,
            source,
            info,
            visible: true,
            point_size: self.point_size,
            offset: [0.0; 3],
            hidden_classes: [0; 8],
            color_mode: ColorMode::File,
            cache,
            chunks,
        });
        id
    }

    pub fn remove(&mut self, id: u32) {
        self.clouds.retain(|c| c.id != id);
        if self.moving == Some(id) {
            self.moving = None;
        }
        self.removed.push(id);
        self.send(Job::Remove(id));
    }

    /// Ids dropped since the last call, for the renderer.
    pub fn take_removed(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.removed)
    }

    pub fn set_visible(&mut self, id: u32, visible: bool) {
        if let Some(c) = self.clouds.iter_mut().find(|c| c.id == id) {
            c.visible = visible;
        }
    }

    /// Shows or hides the points of a LAS class. Nothing is read or uploaded: the
    /// renderer takes the mask from `DrawChunk`.
    pub fn set_class_visible(&mut self, id: u32, class: u8, visible: bool) {
        if let Some(c) = self.clouds.iter_mut().find(|c| c.id == id) {
            let bit = 1_u32 << (class % 32);
            let word = &mut c.hidden_classes[usize::from(class / 32)];
            if visible {
                *word &= !bit;
            } else {
                *word |= bit;
            }
        }
    }

    /// Whether points of `class` show. Unknown cloud: true.
    pub fn class_visible(&self, id: u32, class: u8) -> bool {
        self.clouds
            .iter()
            .find(|c| c.id == id)
            .is_none_or(|c| !class_hidden(&c.hidden_classes, u16::from(class)))
    }

    /// Takes effect on the next plan, with nothing to read or upload.
    pub fn set_color_mode(&mut self, id: u32, mode: ColorMode) {
        if let Some(c) = self.clouds.iter_mut().find(|c| c.id == id) {
            c.color_mode = mode;
        }
    }

    pub fn set_point_size(&mut self, id: u32, size: f32) {
        if let Some(c) = self.clouds.iter_mut().find(|c| c.id == id)
            && size.is_finite()
        {
            c.point_size = size.clamp(MIN_POINT_SIZE, MAX_POINT_SIZE);
        }
    }

    /// Puts a cloud at `offset` from its place in the LAS. Takes effect on the next
    /// plan, with nothing to read or upload. Not a finite number: nothing happens.
    pub fn set_offset(&mut self, id: u32, offset: [f64; 3]) {
        if let Some(c) = self.clouds.iter_mut().find(|c| c.id == id)
            && offset.iter().all(|v| v.is_finite())
        {
            c.offset = offset;
        }
    }

    pub fn offset_of(&self, id: u32) -> Option<[f64; 3]> {
        self.clouds.iter().find(|c| c.id == id).map(|c| c.offset)
    }

    fn send(&self, job: Job) {
        if let Some(jobs) = &self.jobs {
            // A thread gone took its files with it: nothing more will arrive.
            let _ = jobs.send(job);
        }
    }

    /// This set as a companion file beside a project in `dir`.
    pub fn saved(&self, dir: &std::path::Path) -> SavedClouds {
        SavedClouds {
            frame: self.frame,
            clouds: self
                .clouds
                .iter()
                .map(|c| SavedCloud {
                    path: c
                        .source
                        .strip_prefix(dir)
                        .map_or_else(|_| c.source.clone(), std::path::Path::to_owned),
                    visible: c.visible,
                    point_size: Some(c.point_size),
                    offset: c.offset,
                    hidden_classes: (0..=255_u8)
                        .filter(|&k| class_hidden(&c.hidden_classes, u16::from(k)))
                        .collect(),
                    color_mode: c.color_mode,
                })
                .collect(),
            point_size: self.point_size,
            draw_budget: self.draw_budget,
            snap: self.snap,
            slice: self.slice,
            slice_on: self.slice_on,
        }
    }

    /// Takes the settings of a companion file. The clouds themselves load apart.
    pub fn apply_saved(&mut self, saved: &SavedClouds) {
        self.frame = saved.frame.map(|v| if v.is_finite() { v } else { 0.0 });
        self.point_size = saved.point_size.clamp(MIN_POINT_SIZE, MAX_POINT_SIZE);
        self.draw_budget = saved.draw_budget.clamp(MIN_DRAW_BUDGET, MAX_DRAW_BUDGET);
        self.snap = saved.snap;
        self.slice = saved.slice.filter(|s| {
            (0..3).all(|k| s.min[k].is_finite() && s.max[k].is_finite() && s.min[k] < s.max[k])
        });
        self.slice_on = saved.slice_on && self.slice.is_some();
    }

    /// The box in force, if any.
    pub fn active_slice(&self) -> Option<Slice> {
        self.slice.filter(|_| self.slice_on)
    }

    /// Points or reads are on the way: another frame will change the picture.
    pub fn busy(&self) -> bool {
        self.in_flight > 0
    }

    /// Project-local bounds of what the clouds hold.
    pub fn bounds(&self) -> Option<([f64; 3], [f64; 3])> {
        let mut out = None;
        for c in self.clouds.iter().filter(|c| c.visible) {
            let lo: [f64; 3] = std::array::from_fn(|k| c.info.min[k] - self.frame[k] + c.offset[k]);
            let hi: [f64; 3] = std::array::from_fn(|k| c.info.max[k] - self.frame[k] + c.offset[k]);
            out = Some(match out {
                None => (lo, hi),
                Some((a, b)) => {
                    let (a, b): ([f64; 3], [f64; 3]) = (a, b);
                    (
                        std::array::from_fn(|k| a[k].min(lo[k])),
                        std::array::from_fn(|k| b[k].max(hi[k])),
                    )
                }
            });
        }
        out
    }

    /// The visible points over a project-local rectangle, as they stand now:
    /// offsets, hidden classes and the slice box. The [`Area`] owns what it
    /// needs, so another thread can read it.
    pub fn area(&self, min: [f64; 2], max: [f64; 2]) -> Area {
        let clouds = self
            .clouds
            .iter()
            .filter(|c| c.visible)
            .map(|c| {
                let shift: [f64; 3] = std::array::from_fn(|k| c.offset[k] - self.frame[k]);
                let chunks = c
                    .chunks
                    .iter()
                    .enumerate()
                    .filter(|(_, chunk)| {
                        (0..2).all(|k| {
                            let lo = chunk.info.min[k] + shift[k];
                            lo <= max[k] && lo + chunk.info.size[k] >= min[k]
                        })
                    })
                    .map(|(j, chunk)| (j, chunk.info))
                    .collect();
                AreaCloud {
                    cache: c.cache.clone(),
                    shift,
                    hidden: c.hidden_classes,
                    chunks,
                }
            })
            .collect();
        Area {
            clouds,
            slice: self.active_slice(),
            min,
            max,
        }
    }

    /// Takes in what the reader has finished, within what one frame should do.
    pub fn poll(&mut self) {
        let Some(answers) = &self.answers else {
            return;
        };
        let mut taken = 0;
        while taken < POINTS_PER_POLL {
            let Ok(a) = answers.try_recv() else {
                break;
            };
            self.in_flight -= 1;
            self.in_flight_points -= a.asked;
            let chunk = self
                .clouds
                .iter_mut()
                .find(|c| c.id == a.id)
                .and_then(|c| c.chunks.get_mut(a.chunk));
            let Some(chunk) = chunk else {
                continue;
            };
            chunk.pending = false;
            match a.points {
                // Trimmed while the read was under way: not the next points any more.
                Ok(points) if a.start == chunk.points.len() as u64 => {
                    taken += points.len();
                    if !points.is_empty() {
                        chunk.points.extend_from_slice(&points);
                        chunk.dirty = true;
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    chunk.failed = true;
                    self.error = Some(e);
                }
            }
        }
    }

    /// Decides what this view draws and asks the disk for what it lacks.
    pub fn plan(&mut self, view: &View) {
        let slice = self.active_slice();
        let frame = self.frame;
        let total_chunks: usize = self.clouds.iter().map(|c| c.chunks.len()).sum();
        // Every chunk keeps a little, so that any view starts with something.
        let floor = (self.load_budget / 10).min(self.draw_budget / 2);
        let base = (floor / total_chunks.max(1) as u64).clamp(256, 65_536);

        let mut sum = 0u64;
        let mut seen: Vec<(f64, usize, usize)> = Vec::new();
        for (i, cloud) in self.clouds.iter_mut().enumerate() {
            let px = (f64::from(cloud.point_size) * view.scale).max(1.0);
            let offset = cloud.offset;
            for (j, chunk) in cloud.chunks.iter_mut().enumerate() {
                let most = chunk.info.count.min(MAX_CHUNK_POINTS);
                let min: [f64; 3] =
                    std::array::from_fn(|k| chunk.info.min[k] - frame[k] + offset[k]);
                let size = chunk.info.size;
                let shown = cloud.visible
                    && slice.is_none_or(|s| s.overlaps(min, size))
                    && box_in_view(&view.view_proj, view.eye, min, size);
                if !shown {
                    chunk.wanted = base.min(most);
                    chunk.draw = 0;
                    continue;
                }
                let d = distance_to_box(view.eye, min, size).max(1.0);
                let shrink = if view.parallel { 1.0 } else { d };
                let side = size[0].max(size[1]).max(0.1) / shrink * view.focal_px;
                let wanted = (side * side * DENSITY / (px * px)) as u64;
                chunk.wanted = wanted.clamp(base, u64::MAX).min(most);
                sum += chunk.wanted;
                seen.push((d, i, j));
            }
        }
        // Over budget: everyone draws the same share. Rounded down, so the sum holds.
        // What is held keeps its floor, for when the view turns.
        let share = (self.draw_budget as f64 / sum.max(1) as f64).min(1.0);
        for &(_, i, j) in &seen {
            let c = &mut self.clouds[i].chunks[j];
            let most = c.info.count.min(MAX_CHUNK_POINTS);
            let target = (c.wanted as f64 * share) as u64;
            c.wanted = target.clamp(base.min(most), most);
            c.draw = target.min(c.points.len() as u64);
        }
        // Nearest first.
        seen.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, i, j) in seen {
            self.request(i, j);
        }
        // Then the floor under everything else, so a turn of the view finds points.
        for i in 0..self.clouds.len() {
            for j in 0..self.clouds[i].chunks.len() {
                self.request(i, j);
            }
        }
        self.draws = self
            .clouds
            .iter()
            .flat_map(|c| {
                c.chunks.iter().enumerate().filter_map(|(j, chunk)| {
                    (chunk.draw > 0).then_some(DrawChunk {
                        id: c.id,
                        chunk: j,
                        count: chunk.draw as u32,
                        point_size: c.point_size,
                        offset: c.offset,
                        hidden_classes: c.hidden_classes,
                        color_mode: c.color_mode,
                        height: [c.info.min[2] - frame[2], c.info.max[2] - frame[2]],
                    })
                })
            })
            .collect();
    }

    fn request(&mut self, i: usize, j: usize) {
        if self.in_flight >= MAX_IN_FLIGHT {
            return;
        }
        let c = &self.clouds[i].chunks[j];
        let have = c.points.len() as u64;
        if c.pending || c.failed || have >= c.wanted {
            return;
        }
        let most = c.info.count.min(MAX_CHUNK_POINTS);
        // A little ahead of need: a small move of the view should not reach the disk.
        let count = (c.wanted - have)
            .saturating_mul(2)
            .max(MIN_READ)
            .min(most - have);
        if !self.make_room(count, i, j) {
            return;
        }
        let id = self.clouds[i].id;
        self.clouds[i].chunks[j].pending = true;
        self.in_flight += 1;
        self.in_flight_points += count;
        self.send(Job::Read {
            id,
            chunk: j,
            start: have,
            count,
        });
    }

    /// Frees memory for `count` more points, from chunks holding the most beyond
    /// what they want. False when the budget has nothing left to give.
    fn make_room(&mut self, count: u64, keep_cloud: usize, keep_chunk: usize) -> bool {
        let held: u64 = self
            .clouds
            .iter()
            .flat_map(|c| &c.chunks)
            .map(|c| c.points.len() as u64)
            .sum();
        let mut over = (held + self.in_flight_points + count).saturating_sub(self.load_budget);
        if over == 0 {
            return true;
        }
        let mut surplus: Vec<(u64, usize, usize)> = Vec::new();
        for (i, cloud) in self.clouds.iter().enumerate() {
            for (j, c) in cloud.chunks.iter().enumerate() {
                let extra = (c.points.len() as u64).saturating_sub(c.wanted);
                if extra > 0 && (i, j) != (keep_cloud, keep_chunk) {
                    surplus.push((extra, i, j));
                }
            }
        }
        surplus.sort_unstable_by_key(|s| std::cmp::Reverse(s.0));
        for (extra, i, j) in surplus {
            if over == 0 {
                break;
            }
            let cut = extra.min(over);
            let c = &mut self.clouds[i].chunks[j];
            c.points.truncate(c.points.len() - cut as usize);
            c.points.shrink_to_fit();
            c.dirty = true;
            over -= cut;
        }
        over == 0
    }

    /// What this view draws, as [`CloudSet::plan`] decided.
    pub fn draws(&self) -> &[DrawChunk] {
        &self.draws
    }

    /// Hands out each chunk whose points changed since the last call.
    pub fn take_changed(&mut self, mut upload: impl FnMut(ChangedChunk<'_>)) {
        let frame = self.frame;
        for cloud in &mut self.clouds {
            for (j, c) in cloud.chunks.iter_mut().enumerate() {
                if std::mem::take(&mut c.dirty) {
                    upload(ChangedChunk {
                        id: cloud.id,
                        chunk: j,
                        min: std::array::from_fn(|k| c.info.min[k] - frame[k]),
                        size: c.info.size,
                        points: &c.points,
                    });
                }
            }
        }
    }

    /// The point under a project-local ray, among what is on screen: the nearest
    /// surface inside the cone, then the point closest to the ray on it.
    pub fn pick(&self, origin: [f64; 3], dir: [f64; 3], aperture: f64) -> Option<(u32, [f64; 3])> {
        if !aperture.is_finite() || aperture <= 0.0 {
            return None;
        }
        self.pick_in(origin, dir, aperture.min(1.5).tan(), 0.0, &|_| true)
    }

    /// [`CloudSet::pick`], or with `parallel` [`CloudSet::pick_parallel`], among
    /// the points `keep` accepts (project-local): the others are not there.
    pub fn pick_where(
        &self,
        origin: [f64; 3],
        dir: [f64; 3],
        aperture: f64,
        parallel: bool,
        keep: &dyn Fn([f64; 3]) -> bool,
    ) -> Option<(u32, [f64; 3])> {
        if parallel {
            self.pick_in(origin, dir, 0.0, aperture, keep)
        } else if aperture.is_finite() && aperture > 0.0 {
            self.pick_in(origin, dir, aperture.min(1.5).tan(), 0.0, keep)
        } else {
            None
        }
    }

    /// [`CloudSet::pick`] in a parallel projection: within `radius` meters of the
    /// ray, at any depth. Points within `radius` behind the nearest count as the
    /// same surface, as `origin` is far from the model and says nothing of scale.
    pub fn pick_parallel(
        &self,
        origin: [f64; 3],
        dir: [f64; 3],
        radius: f64,
    ) -> Option<(u32, [f64; 3])> {
        self.pick_in(origin, dir, 0.0, radius, &|_| true)
    }

    /// One of `tan` (a cone) and `radius` (a cylinder) is zero.
    fn pick_in(
        &self,
        origin: [f64; 3],
        dir: [f64; 3],
        tan: f64,
        radius: f64,
        keep: &dyn Fn([f64; 3]) -> bool,
    ) -> Option<(u32, [f64; 3])> {
        if !self.snap || !(tan + radius).is_finite() || tan + radius <= 0.0 {
            return None;
        }
        let tan2 = tan * tan;
        let slice = self.active_slice();
        let mut hits: Vec<(f64, f64, [f64; 3], u32)> = Vec::new();
        let moving = self.moving;
        for cloud in self
            .clouds
            .iter()
            .filter(|c| c.visible && Some(c.id) != moving)
        {
            for c in &cloud.chunks {
                if c.draw == 0 {
                    continue;
                }
                let min: [f64; 3] =
                    std::array::from_fn(|k| c.info.min[k] - self.frame[k] + cloud.offset[k]);
                if !ray_meets_box(origin, dir, [tan, radius], min, c.info.size) {
                    continue;
                }
                // A parallel ray starts far behind the model: move along it to the
                // chunk, or f32 would lose the distance to it.
                let ahead: f64 = if radius > 0.0 {
                    (0..3).map(|k| (min[k] - origin[k]) * dir[k]).sum()
                } else {
                    0.0
                };
                // Relative to the eye in f32, as cheap as a shader and just as precise.
                let rel: [f32; 3] =
                    std::array::from_fn(|k| (min[k] - origin[k] - dir[k] * ahead) as f32);
                let scale: [f32; 3] = std::array::from_fn(|k| (c.info.size[k] / 65535.0) as f32);
                let d = dir.map(|v| v as f32);
                for p in &c.points[..c.draw as usize] {
                    let v: [f32; 3] =
                        std::array::from_fn(|k| rel[k] + f32::from(p.pos[k]) * scale[k]);
                    let along = v[0] * d[0] + v[1] * d[1] + v[2] * d[2];
                    let off2 = if radius > 0.0 {
                        // Rejection, not a difference of squares: `ahead` may be off.
                        let o: [f32; 3] = std::array::from_fn(|k| v[k] - d[k] * along);
                        o[0] * o[0] + o[1] * o[1] + o[2] * o[2]
                    } else {
                        v[0] * v[0] + v[1] * v[1] + v[2] * v[2] - along * along
                    };
                    let depth = ahead + f64::from(along);
                    if depth <= 0.0 || f64::from(off2) > (depth * depth) * tan2 + radius * radius {
                        continue;
                    }
                    let world = c.info.world(p);
                    let local: [f64; 3] =
                        std::array::from_fn(|k| world[k] - self.frame[k] + cloud.offset[k]);
                    if !class_hidden(&cloud.hidden_classes, p.pos[3])
                        && slice.is_none_or(|s| s.contains(local))
                        && keep(local)
                    {
                        hits.push((depth, f64::from(off2), local, cloud.id));
                    }
                }
            }
        }
        let nearest = hits.iter().map(|h| h.0).fold(f64::INFINITY, f64::min);
        hits.into_iter()
            .filter(|h| {
                h.0 <= nearest
                    + if radius > 0.0 {
                        radius
                    } else {
                        nearest * SAME_SURFACE
                    }
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|h| (h.3, h.2))
    }
}

#[derive(Debug)]
struct AreaCloud {
    cache: PathBuf,
    /// From stored coordinates to project-local ones.
    shift: [f64; 3],
    hidden: [u32; 8],
    chunks: Vec<(usize, ChunkInfo)>,
}

/// What [`CloudSet::area`] picked, to be read off the UI thread.
#[derive(Debug)]
pub struct Area {
    clouds: Vec<AreaCloud>,
    slice: Option<Slice>,
    min: [f64; 2],
    max: [f64; 2],
}

#[derive(Debug, Default)]
pub struct AreaPoints {
    /// Project-local position and LAS class.
    pub points: Vec<([f64; 3], u8)>,
    /// Points read from the caches, and how many the chunks over the rectangle
    /// hold. Fewer read: the sample was thinned.
    pub read: u64,
    pub total: u64,
}

impl Area {
    /// Reads at most about `cap` points: the same share of every chunk over the
    /// rectangle, as a chunk's prefix is an even sample of it. Keeps those in
    /// the rectangle that show.
    pub fn read(&self, cap: u64) -> Result<AreaPoints, ImportError> {
        let total: u64 = self
            .clouds
            .iter()
            .flat_map(|c| &c.chunks)
            .map(|(_, i)| i.count)
            .sum();
        let share = (cap as f64 / total.max(1) as f64).min(1.0);
        let mut out = AreaPoints {
            total,
            ..Default::default()
        };
        for cloud in self.clouds.iter().filter(|c| !c.chunks.is_empty()) {
            let mut file = CloudFile::open(&cloud.cache)?;
            for &(j, info) in &cloud.chunks {
                let want = ((info.count as f64 * share).ceil() as u64).min(info.count);
                let mut start = 0;
                while start < want {
                    let points = file.read(j, start, (want - start).min(AREA_BATCH))?;
                    if points.is_empty() {
                        break;
                    }
                    start += points.len() as u64;
                    for p in &points {
                        let world = info.world(p);
                        let local: [f64; 3] = std::array::from_fn(|k| world[k] + cloud.shift[k]);
                        if (0..2).all(|k| local[k] >= self.min[k] && local[k] <= self.max[k])
                            && !class_hidden(&cloud.hidden, p.pos[3])
                            && self.slice.is_none_or(|s| s.contains(local))
                        {
                            // The cache holds LAS classes, 0..=255.
                            out.points.push((local, p.pos[3] as u8));
                        }
                    }
                }
                out.read += start;
            }
        }
        Ok(out)
    }
}

/// Whether the box from `min` (`size` long) may show under `view_proj`
/// (column-major), which looks from `reference` moved to the origin. False only
/// when all eight corners lie outside the same clip plane, so a box around the
/// eye, or with corners behind it, is never lost. Also what the renderer culls
/// tiles and layers with.
pub fn box_in_view(
    view_proj: &[[f32; 4]; 4],
    reference: [f64; 3],
    min: [f64; 3],
    size: [f64; 3],
) -> bool {
    let m = view_proj;
    let corners = (0..8).map(|i: usize| -> [f64; 4] {
        let p: [f64; 3] = std::array::from_fn(|k| {
            min[k] + if i >> k & 1 == 1 { size[k] } else { 0.0 } - reference[k]
        });
        std::array::from_fn(|r| {
            (0..3).map(|c| f64::from(m[c][r]) * p[c]).sum::<f64>() + f64::from(m[3][r])
        })
    });
    let corners: Vec<[f64; 4]> = corners.collect();
    let outside = |f: fn(&[f64; 4]) -> f64| corners.iter().all(|c| f(c) < 0.0);
    !(outside(|c| c[3] + c[0])
        || outside(|c| c[3] - c[0])
        || outside(|c| c[3] + c[1])
        || outside(|c| c[3] - c[1])
        || outside(|c| c[2])
        || outside(|c| c[3] - c[2]))
}

fn distance_to_box(p: [f64; 3], min: [f64; 3], size: [f64; 3]) -> f64 {
    (0..3)
        .map(|k| {
            let d = (min[k] - p[k]).max(p[k] - min[k] - size[k]).max(0.0);
            d * d
        })
        .sum::<f64>()
        .sqrt()
}

/// Whether a cone or cylinder around a ray may reach a box: the box grows by the
/// cone's width at the box's far side, or the radius, then a slab test against the ray.
fn ray_meets_box(
    origin: [f64; 3],
    dir: [f64; 3],
    [tan, radius]: [f64; 2],
    min: [f64; 3],
    size: [f64; 3],
) -> bool {
    let far = (0..3)
        .map(|k| {
            let d = (origin[k] - min[k])
                .abs()
                .max((origin[k] - min[k] - size[k]).abs());
            d * d
        })
        .sum::<f64>()
        .sqrt();
    let grow = far * tan + radius;
    let (mut t0, mut t1) = (0.0f64, f64::INFINITY);
    for k in 0..3 {
        let (lo, hi) = (min[k] - grow, min[k] + size[k] + grow);
        if dir[k].abs() < 1e-12 {
            if origin[k] < lo || origin[k] > hi {
                return false;
            }
        } else {
            let (a, b) = ((lo - origin[k]) / dir[k], (hi - origin[k]) / dir[k]);
            t0 = t0.max(a.min(b));
            t1 = t1.min(a.max(b));
        }
    }
    t0 <= t1
}
