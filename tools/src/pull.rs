//! The solid preview of Push/Pull: the very operation of the click, run on a
//! copy of the tile. The project is never touched.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use kernel::{Document, ObjectId, SketchId};
use wangungis_scene::KERNEL_FRAME_BOUND_M;
use wangungis_scene::project::{Project, TileKey, horizontal_reach};

use crate::Scene;
use crate::tool::{MIN_LEN, Target};

/// Over this, the rest of a drag shows lines only.
const LIMIT: Duration = Duration::from_millis(8);

/// What a Push/Pull under way would do.
#[derive(Debug, Clone, PartialEq)]
pub struct Pull {
    /// What moves, all in one tile.
    pub targets: Vec<Target>,
    pub distance: f64,
    /// Solid faces leave as new solids.
    pub keep: bool,
}

/// What a pull changes. In the tile as it is, these are not to be drawn; from
/// the changed copy, these are. An id on only one side adds nothing on the other.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Changed {
    pub objects: BTreeSet<ObjectId>,
    pub sketches: BTreeSet<SketchId>,
}

/// A copy of one tile to try pulls on, for as long as the same targets are held.
///
/// Every computation gets a fresh copy of the tile: Hew's undo does not give back
/// the very same solid, and gives the regions of a sketch new ids, so undoing on
/// one copy would not preview what the click does. A copy takes some milliseconds
/// on a big tile, so the next one is made meanwhile on a thread of its own.
pub struct PullPreview {
    /// The tile as it is.
    base: Arc<Document>,
    /// A scene of that one tile, for the same checks as the click.
    scratch: Scene,
    /// The copy for the next computation.
    next: Option<JoinHandle<Document>>,
    /// How far in plan view from the tile's center anything in it lies.
    reach: f64,
    tile: TileKey,
    /// Longest one computation may take before [`PullPreview::run`] gives up
    /// for good. Tests lift it, so that they do not depend on the machine.
    pub limit: Duration,
    spent: bool,
}

impl PullPreview {
    /// For pulls in `tile` as it is now: after an edit, make a new one.
    pub fn new(scene: &Scene, tile: TileKey) -> Option<Self> {
        let base = Arc::new(scene.project.tiles.get(&tile)?.clone());
        let mut scratch = Scene::new(Project::new(scene.project.origin).ok()?);
        scratch.trial = true;
        scratch.open_sketches = scene.open_sketches.clone();
        let drawn = base
            .visible_sketch_ids()
            .into_iter()
            .filter_map(|id| base.sketch(id))
            .flat_map(|sk| sk.vertices().values())
            .map(|v| v.position.x.hypot(v.position.y));
        Some(PullPreview {
            reach: drawn.fold(horizontal_reach(&base), f64::max),
            next: Some(copy(&base, None)),
            base,
            scratch,
            tile,
            limit: LIMIT,
            spent: false,
        })
    }

    pub fn tile(&self) -> TileKey {
        self.tile
    }

    /// Hands `show` the tile as the click would leave it and what changed, and
    /// returns its answer. `None` when the click would do nothing or be refused,
    /// or once an earlier computation, `show` included, took longer than the limit.
    pub fn run<R>(
        &mut self,
        pull: &Pull,
        show: impl FnOnce(&Document, &Changed) -> R,
    ) -> Option<R> {
        if self.spent
            || pull.distance.abs() < MIN_LEN
            || pull.targets.iter().any(|t| t.tile() != self.tile)
        {
            return None;
        }
        let started = Instant::now();
        let fresh = self.next.take().and_then(|next| next.join().ok());
        let fresh = fresh.unwrap_or_else(|| Document::clone(&self.base));
        self.scratch.project.tiles.insert(self.tile, fresh);
        self.scratch.undo.clear();
        let shown = self.try_on_copy(pull, show);
        // What was tried on is dropped there too, as that takes a while.
        let used = self.scratch.project.tiles.remove(&self.tile);
        self.spent = started.elapsed() > self.limit;
        self.next = if self.spent {
            // No copy is needed any more.
            std::thread::spawn(move || drop(used));
            None
        } else {
            Some(copy(&self.base, used))
        };
        shown
    }

    fn try_on_copy<R>(
        &mut self,
        pull: &Pull,
        show: impl FnOnce(&Document, &Changed) -> R,
    ) -> Option<R> {
        let before = &self.base;
        // A face moves no point further than the distance.
        let moved = pull.targets.len() as f64 * pull.distance.abs();
        self.scratch.within_reach = self.reach + moved <= KERNEL_FRAME_BOUND_M;
        // Extruding a region leaves the solid it is drawn on as it is, so only
        // the solids of pulled faces change, and none when they are kept.
        let mut changed = Changed::default();
        for target in &pull.targets {
            match *target {
                Target::Solid { source, .. } if !pull.keep => {
                    changed.objects.insert(source.object);
                }
                Target::Solid { .. } => {}
                Target::Region { sketch, .. } => {
                    changed.sketches.insert(sketch);
                }
            }
        }
        // A drawing on a pushed face rides with it.
        for &object in &changed.objects {
            changed
                .sketches
                .extend(before.object_owned_sketches(object));
        }
        let objects: BTreeSet<ObjectId> = before.visible_object_ids().into_iter().collect();
        let sketches: BTreeSet<SketchId> = before.visible_sketch_ids().into_iter().collect();

        let done = self
            .scratch
            .push_pull_many(&pull.targets, pull.distance, pull.keep);
        if done.is_err() {
            return None;
        }
        let doc = self.scratch.project.tiles.get(&self.tile)?;
        let now: BTreeSet<ObjectId> = doc.visible_object_ids().into_iter().collect();
        changed.objects.extend(objects.symmetric_difference(&now));
        let now: BTreeSet<SketchId> = doc.visible_sketch_ids().into_iter().collect();
        changed.sketches.extend(sketches.symmetric_difference(&now));
        for &object in &changed.objects {
            changed.sketches.extend(doc.object_owned_sketches(object));
        }
        Some(show(doc, &changed))
    }
}

/// A copy of `base`, made on a thread of its own, which first drops `used`.
fn copy(base: &Arc<Document>, used: Option<Document>) -> JoinHandle<Document> {
    let base = base.clone();
    std::thread::spawn(move || {
        drop(used);
        Document::clone(&base)
    })
}
