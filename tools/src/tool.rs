//! Drawing tools as plain state machines: inputs in, edits on a [`Scene`] and a
//! preview out. No GPU, no UI; the UI turns pixels into rays and draws the
//! preview.

use inference::{
    ApertureMode, Axis, ElementRef, PickRay, SOFT_AXIS_APERTURE, Snap, SnapKind, SnapLock,
    SnapQuery, SnapSource, SnapWeights,
};
use kernel::{
    FaceId, NodeId, ObjectId, Plane, Point3, SketchCurveKind, SketchId, SketchRegionId, Transform,
    Vec3,
};
use std::num::NonZeroU32;
use wangungis_i18n::{t, tf};
use wangungis_lod::MIN_SIDE_M;
use wangungis_pointcloud::Slice;
use wangungis_scene::project::TileKey;

use crate::vcb::{self, Unit, Vcb};
use crate::{
    Aperture, BooleanOp, EditError, FacadeSpec, GUIDE_REACH_M, HalfSpace, Hit, Leaf, Movable,
    OpeningKind, OpeningRef, OpeningSpec, Paint, Panes, Part, PartKind, PartPlace, PartRef, Pull,
    RoofKind, Scene, Section, SectionPlane, Selection, mirroring_about,
};

/// Smallest length (m) a gesture counts as: below it a click means nothing.
pub(crate) const MIN_LEN: f64 = 1e-4;
/// A point this close to a plane (m) lies on it.
const ON_PLANE: f64 = 1e-6;
/// Pick cone (rad) when choosing what to push: narrow, so a corner does not
/// take the click away from the region or face under it.
const NARROW: f64 = 1e-6;

/// [`NARROW`] in the tools' mode: meters in a cylinder.
fn narrow(mode: ApertureMode) -> Aperture {
    Aperture { size: NARROW, mode }
}
/// The smallest scale factor: smaller collapses geometry below kernel tolerance.
const MIN_SCALE: f64 = 1e-3;
/// Facets of an arc per full turn, and at least this many on any arc.
const ARC_SIDES_PER_TURN: f64 = 48.0;
const MIN_ARC_SIDES: usize = 4;
/// Thinnest the slice box gets (m), so that its sides never pass each other.
const MIN_SLICE: f64 = 0.05;
/// Cosine under which a direction counts as lying in a plane.
const IN_PLANE: f64 = 1e-6;

#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    Hover(PickRay),
    Click(PickRay),
    /// Shift + click: Select and Push/Pull add to or take from what is picked. Any
    /// other tool takes it as a plain click.
    ClickAdd(PickRay),
    /// Text from the value box, on Enter.
    Typed(String),
    /// Toggles a lock to this axis.
    LockAxis(Axis),
    /// Line: toggles a lock square to the drawing's plane.
    LockNormal,
    /// Esc.
    Cancel,
    /// Move: copy instead of moving, or back.
    ToggleCopy,
}

/// What the UI should draw over the model, project-local.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Preview {
    pub lines: Vec<(Point3, Point3)>,
    pub snap: Option<Hit>,
}

/// What Select or Push/Pull has picked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    Solid {
        tile: TileKey,
        source: SnapSource,
    },
    Region {
        tile: TileKey,
        sketch: SketchId,
        region: SketchRegionId,
    },
}

impl Target {
    pub fn tile(&self) -> TileKey {
        match *self {
            Target::Solid { tile, .. } | Target::Region { tile, .. } => tile,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Armed {
    target: Target,
    anchor: Point3,
    normal: Vec3,
    outline: Vec<Point3>,
    distance: f64,
    /// Where the free pull counts from: a face added later starts at zero under
    /// the pointer instead of jumping there.
    base: f64,
}

/// One side of the slice box.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Grip {
    axis: usize,
    high: bool,
}

const GRIPS: [Grip; 6] = [
    Grip {
        axis: 0,
        high: false,
    },
    Grip {
        axis: 0,
        high: true,
    },
    Grip {
        axis: 1,
        high: false,
    },
    Grip {
        axis: 1,
        high: true,
    },
    Grip {
        axis: 2,
        high: false,
    },
    Grip {
        axis: 2,
        high: true,
    },
];

/// Middle of a side of the box.
fn grip_at(slice: &Slice, grip: Grip) -> Point3 {
    let mut c: [f64; 3] = std::array::from_fn(|k| (slice.min[k] + slice.max[k]) / 2.0);
    c[grip.axis] = if grip.high {
        slice.max[grip.axis]
    } else {
        slice.min[grip.axis]
    };
    Point3::new(c[0], c[1], c[2])
}

/// The grip a ray points at, within `aperture`, nearest the ray; of two in line, as
/// in a parallel view along an axis, the one in front.
fn grip_under(slice: &Slice, ray: &PickRay, aperture: Aperture) -> Option<Grip> {
    let dir = ray.direction.normalized().ok()?;
    let under = GRIPS.into_iter().filter_map(|g| {
        let at = grip_at(slice, g);
        let off = aperture.off(ray.origin, dir, at)?;
        // In thousandths of the reach: rounding must not choose.
        let off = (off / aperture.size * 1e3).round();
        Some((off, (at - ray.origin).dot(dir), g))
    });
    under
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)))
        .map(|(_, _, g)| g)
}

/// Moves one side to `value`, stopping short of the side across from it.
fn set_grip(slice: &mut Slice, grip: Grip, value: f64) {
    let k = grip.axis;
    if grip.high {
        slice.max[k] = value.max(slice.min[k] + MIN_SLICE);
    } else {
        slice.min[k] = value.min(slice.max[k] - MIN_SLICE);
    }
}

/// A point cloud on its way somewhere.
#[derive(Debug, Clone, PartialEq)]
struct MovingCloud {
    id: u32,
    base: Point3,
    /// Its offset before the gesture, to go back to.
    from: [f64; 3],
    cursor: Option<Point3>,
    lock: Option<Axis>,
}

#[derive(Debug, Clone, PartialEq)]
enum State {
    /// Moves a whole point cloud, by a point of it to a point of anything.
    CloudMove {
        /// Chosen in the panel: any point will do as the base.
        target: Option<u32>,
        moving: Option<MovingCloud>,
    },
    /// Draws and adjusts the box that hides the points outside it.
    CloudSlice {
        first: Option<Point3>,
        cursor: Option<Point3>,
        /// The side being moved, and the box to go back to on Esc.
        holding: Option<(Grip, Slice)>,
        hover: Option<Grip>,
        /// As the scene has it, for the preview.
        shown: Option<Slice>,
        /// The last eye, to size the grips the same on screen.
        eye: Option<Point3>,
    },
    /// Places the section plane, and slides it by the handle on its point.
    Section {
        /// The side being slid: the plane to go back to on Esc.
        holding: Option<SectionPlane>,
        /// Esc let go of the placed plane: the next click places another.
        again: bool,
        /// The placed plane, as the scene had it last.
        shown: Option<SectionPlane>,
        lines: Vec<(Point3, Point3)>,
        /// The last eye, to size the handle the same on screen.
        eye: Option<Point3>,
    },
    Select {
        selected: Option<Target>,
        outline: Vec<(Point3, Point3)>,
        /// Whole things picked, for grouping and deleting.
        nodes: Vec<(TileKey, NodeId)>,
        /// A window or door picked instead of them.
        opening: Option<OpeningRef>,
    },
    Line {
        chain: Option<Chain>,
    },
    Rectangle {
        first: Option<(Point3, Plane, TileKey)>,
        cursor: Option<Point3>,
    },
    Paint {
        /// Outline of the face under the pointer.
        hover: Vec<(Point3, Point3)>,
    },
    PushPull {
        armed: Option<Armed>,
        /// What moves with `armed`, by the same distance.
        also: Vec<Armed>,
        /// Whole solids carried over from Select: a click on a face of one takes
        /// the matching face of the others along.
        picked: Vec<(TileKey, NodeId)>,
        /// Their outline.
        picked_lines: Vec<(Point3, Point3)>,
        /// Outline of what a click would pick.
        hover: Vec<(Point3, Point3)>,
        /// The face goes out as a new solid, and the old one stays.
        keep: bool,
    },
    Move {
        moving: Option<Box<Moving>>,
        /// Edges of what a click would pick up.
        hover: Vec<(Point3, Point3)>,
        /// The part a click would pick up, for the hint.
        hover_part: Option<PartKind>,
        /// Whole things carried over from Select: they move instead of what is
        /// clicked, and stay picked.
        picked: Option<(TileKey, Vec<NodeId>)>,
        /// Their outline.
        picked_lines: Vec<(Point3, Point3)>,
        /// A window or door carried over from Select, likewise.
        opening: Option<OpeningRef>,
        copy: bool,
        /// The copy just made, which a typed count turns into an array, and
        /// the undo steps there were once it was.
        last: Option<(Grab, Vec3, usize)>,
    },
    Rotate {
        turning: Option<Turning>,
        hover: Vec<(Point3, Point3)>,
        copy: bool,
        /// The copy just made and its angle (rad), for a typed count.
        last: Option<(Movable, Point3, Vec3, f64)>,
    },
    Scale {
        scaling: Option<Scaling>,
        hover: Vec<(Point3, Point3)>,
    },
    Mirror {
        held: Option<Mirroring>,
        /// `held` is what Select had picked: it stays after a click.
        keep: bool,
        hover: Vec<(Point3, Point3)>,
        /// Where the plane passes, under the cursor.
        at: Option<Point3>,
        /// The plane is square to it.
        axis: Axis,
        copy: bool,
    },
    Erase {
        /// What a click would remove.
        hover: Vec<(Point3, Point3)>,
    },
    Round {
        kind: SketchCurveKind,
        sides: u32,
        center: Option<(Point3, Plane, TileKey)>,
        cursor: Option<Point3>,
    },
    Arc {
        start: Option<(Point3, Plane, TileKey)>,
        end: Option<Point3>,
        cursor: Option<Point3>,
    },
    Offset {
        armed: Option<Armed>,
        cursor: Option<Point3>,
        hover: Vec<(Point3, Point3)>,
    },
    Tape {
        /// The start, and the edge direction when it lies on an edge.
        from: Option<(Point3, Option<Vec3>)>,
        cursor: Option<Point3>,
    },
    Protractor {
        /// The center, plane and start direction, as far as clicked.
        from: Option<Measuring>,
        /// The cursor on the measuring plane.
        cursor: Option<Point3>,
        /// Whether the cursor itself, before it sticks to a step, is on the
        /// clockwise side of the start: a typed angle goes there.
        clockwise: bool,
    },
    Follow {
        profile: Option<Target>,
        outline: Vec<(Point3, Point3)>,
    },
    Roof {
        kind: RoofKind,
        /// The top face clicked, whose object gets the roof.
        armed: Option<Armed>,
        /// Outline of the top face a click would pick.
        hover: Vec<(Point3, Point3)>,
        /// What Select had picked, for a roof fitted to points.
        picked: Option<(TileKey, NodeId)>,
    },
    /// The Window and Door tools.
    Opening {
        spec: OpeningSpec,
        /// Outline of what a click would cut.
        hover: Vec<(Point3, Point3)>,
        /// Why a click there would be refused.
        reason: Option<EditError>,
        /// The opening just made, which a typed size replaces.
        last: Option<Made>,
    },
    /// The Facade tool.
    Facade {
        spec: FacadeSpec,
        all_walls: bool,
        /// Outlines of what a click would cut.
        hover: Vec<(Point3, Point3)>,
        /// The plan for the wall under the pointer: floors, openings made and
        /// skipped, or why none.
        found: Option<Result<(usize, usize, usize), EditError>>,
    },
    /// The component library tool.
    Component {
        part: Part,
        /// A frame or leaf goes into every opening of its kind in the solid.
        all: bool,
        hover: Vec<(Point3, Point3)>,
        /// Why a click there would be refused.
        reason: Option<EditError>,
    },
    Boolean {
        op: BooleanOp,
        /// The first solid clicked: the target, and the one a subtract cuts from.
        first: Option<(TileKey, ObjectId)>,
        /// Its outline.
        first_lines: Vec<(Point3, Point3)>,
        /// Outline of what a click would pick.
        hover: Vec<(Point3, Point3)>,
    },
}

/// A face of a solid an opening can be cut into.
type WallId = (TileKey, ObjectId, FaceId);

/// An opening as a click made it: enough to take it back and make it again.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Made {
    /// The wall as it was before the cut.
    wall: WallId,
    /// Where it was aimed, tile-local.
    at: Point3,
    made: OpeningRef,
    /// The undo steps there were once it was made.
    depth: usize,
}

/// Where a click with the Window or Door tool would cut.
struct Aim {
    wall: WallId,
    /// On the wall, tile-local.
    at: Point3,
    /// The snap that drew it there.
    hit: Option<Hit>,
    /// Its corners on the wall, or why it would be refused.
    outline: Result<[Point3; 4], EditError>,
}

/// The wall under the ray and where on it an opening would go. A snap to where
/// `spec` cannot be cut is not taken.
fn aim_opening(
    scene: &mut Scene,
    ray: PickRay,
    aperture: Aperture,
    spec: OpeningSpec,
) -> Option<Aim> {
    let face = scene.openable_face(&ray)?;
    let ElementRef::Face(id) = face.source.element else {
        return None;
    };
    let wall = (face.tile, face.source.object, id);
    let c = face.tile.center();
    let local = |p: Point3| Point3::new(p.x - c[0], p.y - c[1], p.z - c[2]);
    let aimed = PickRay {
        origin: local(ray.origin),
        direction: ray.direction.normalized().ok()?,
    };
    let at = aimed.origin + aimed.direction * face.depth;
    let hit = scene.snap(&query(ray, aperture)).filter(point_snap);
    let point = hit.as_ref().map(|h| local(h.snap.position));
    let [by_point, by_wall] = scene.opening_snaps(wall, at, point, spec.width, &aimed, aperture);
    for (snapped, hit) in [(by_point, hit), (by_wall, None)] {
        if let Some(at) = snapped {
            let outline = scene.opening_outline(wall.0, wall.1, wall.2, at, spec);
            if outline.is_ok() {
                return Some(Aim {
                    wall,
                    at,
                    hit,
                    outline,
                });
            }
        }
    }
    Some(Aim {
        wall,
        at,
        hit: None,
        outline: scene.opening_outline(wall.0, wall.1, wall.2, at, spec),
    })
}

/// The component library with its default sizes (spec v0.4 LOD3, section 3).
/// The width and height of a frame or leaf are those of its opening, and the
/// width of a cornice that of its wall.
pub fn default_parts() -> [Part; 7] {
    [
        Part::WindowFrame {
            width: 1.2,
            height: 1.2,
            bar: 0.06,
            depth: 0.06,
            panes: Panes::Two,
        },
        Part::DoorLeaf {
            width: 0.9,
            height: 2.1,
            bar: 0.10,
            thickness: 0.05,
            leaf: Leaf::Solid,
        },
        Part::Balcony {
            width: 2.4,
            depth: 1.2,
            slab: 0.15,
            parapet_height: 1.0,
            parapet_thickness: 0.10,
        },
        Part::Canopy {
            width: 1.6,
            depth: 0.8,
            thickness: 0.10,
        },
        Part::Sill {
            width: 1.3,
            depth: 0.08,
            height: 0.05,
        },
        Part::Cornice {
            width: 1.0,
            depth: 0.20,
            height: 0.30,
        },
        Part::Column {
            section: Section::Round,
            diameter: 0.30,
            height: 3.0,
        },
    ]
}

/// The wall under the ray as the Facade tool takes it.
fn facade_wall(scene: &mut Scene, ray: PickRay) -> Option<WallId> {
    let face = scene.openable_face(&ray)?;
    match face.source.element {
        ElementRef::Face(id) => Some((face.tile, face.source.object, id)),
        _ => None,
    }
}

/// Where the Component tool would put a part.
enum Fitting {
    /// A frame or leaf, into this opening.
    Opening(OpeningRef, PartPlace, Part),
    At(PartPlace, Part),
}

impl Fitting {
    fn placed(&self) -> (&PartPlace, &Part) {
        match self {
            Fitting::Opening(_, place, part) | Fitting::At(place, part) => (place, part),
        }
    }
}

/// What a click would do with `part`, and the snap that drew it there; `None`
/// over nothing.
fn aim_part(
    scene: &mut Scene,
    ray: PickRay,
    aperture: Aperture,
    part: Part,
) -> Option<(Result<Fitting, EditError>, Option<Hit>)> {
    let face = scene.openable_face(&ray);
    let wanted = match part {
        Part::WindowFrame { .. } => Some((OpeningKind::Window, "error.part_needs_window")),
        Part::DoorLeaf { .. } => Some((OpeningKind::Door, "error.part_needs_door")),
        _ => None,
    };
    if let Some((kind, why)) = wanted {
        let face = face.or_else(|| scene.pick_face(&ray))?;
        let fitting = scene
            .opening_at(&face)
            .filter(|o| o.spec.kind == kind)
            .ok_or(needs(why))
            .and_then(|o| {
                let (place, sized) = scene.opening_part(&o, &part)?;
                Ok(Fitting::Opening(o, place, sized))
            });
        return Some((fitting, None));
    }
    let column = matches!(part, Part::Column { .. });
    let Some(face) = face else {
        // Something else in the way, or the ground.
        if scene.pick_face(&ray).is_some() {
            return Some((Err(needs("error.part_face")), None));
        }
        if !column {
            return None;
        }
        let p = ray_on_plane(&ray, &ground())?;
        // A point on the ground only, not the corner of a roof over it.
        let hit = scene
            .snap(&query(ray, aperture))
            .filter(|h| point_snap(h) && h.snap.position.z.abs() <= IN_PLANE);
        let p = hit.as_ref().map_or(p, |h| h.snap.position);
        return Some((Ok(Fitting::At(PartPlace::ground(p), part)), hit));
    };
    let ElementRef::Face(id) = face.source.element else {
        return None;
    };
    let c = face.tile.center();
    let local = |p: Point3| Point3::new(p.x - c[0], p.y - c[1], p.z - c[2]);
    let aimed = PickRay {
        origin: local(ray.origin),
        direction: ray.direction.normalized().ok()?,
    };
    let mut at = aimed.origin + aimed.direction * face.depth;
    let mut hit = scene.snap(&query(ray, aperture)).filter(point_snap);
    let part = match part {
        Part::Cornice { depth, height, .. } => Part::Cornice {
            // Refused below, where there is no wall.
            width: scene.wall_width(&face).unwrap_or(1.0),
            depth,
            height,
        },
        other => other,
    };
    if column {
        // On this level only, as on the ground.
        hit = hit.filter(|h| (local(h.snap.position).z - at.z).abs() <= IN_PLANE);
        if let Some(h) = &hit {
            at = local(h.snap.position);
        }
    } else {
        // Sideways only, as the Window tool draws: the height is as aimed.
        let width = match part {
            Part::Balcony { width, .. } | Part::Canopy { width, .. } | Part::Sill { width, .. } => {
                width
            }
            _ => 0.0,
        };
        let point = hit.as_ref().map(|h| local(h.snap.position));
        let wall = (face.tile, face.source.object, id);
        let [by_point, by_wall] = scene.opening_snaps(wall, at, point, width, &aimed, aperture);
        if by_point.is_none() {
            hit = None;
        }
        at = by_point.or(by_wall).unwrap_or(at);
    }
    let at = Point3::new(at.x + c[0], at.y + c[1], at.z + c[2]);
    let fitting = scene
        .part_place(&face, at, &part)
        .map(|place| Fitting::At(place, part));
    Some((fitting, hit))
}

fn point_snap(h: &Hit) -> bool {
    matches!(
        h.snap.kind,
        SnapKind::Endpoint
            | SnapKind::Midpoint
            | SnapKind::Center
            | SnapKind::Quadrant
            | SnapKind::Intersection
    )
}

/// `spec` with the typed width, height, and maybe sill and depth.
fn typed_opening(text: &str, unit: Unit, spec: OpeningSpec) -> Result<OpeningSpec, EditError> {
    let v = vcb::parse_opening(text, unit).ok_or(needs("error.opening_size"))?;
    let new = OpeningSpec {
        width: v[0],
        height: v[1],
        sill: v.get(2).copied().unwrap_or(spec.sill),
        depth: v.get(3).copied().unwrap_or(spec.depth),
        ..spec
    };
    // Refused now, not at every place the next click could go.
    if new.width.min(new.height).min(new.depth) < MIN_SIDE_M {
        return Err(needs("error.opening_small"));
    }
    if new.sill < 0.0 {
        return Err(needs("error.opening_outside"));
    }
    Ok(new)
}

#[derive(Debug, Clone, PartialEq)]
struct Turning {
    what: Movable,
    center: Point3,
    axis: Vec3,
    /// Direction from the center that means angle zero, once clicked.
    reference: Option<Vec3>,
    angle: f64,
    lines: Vec<(Point3, Point3)>,
}

/// What the Protractor has been told so far.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Measuring {
    center: Point3,
    /// Of the measuring plane, unit; angles turn counterclockwise around it.
    normal: Vec3,
    /// Unit direction that means angle zero, once clicked.
    start: Option<Vec3>,
}

impl Measuring {
    /// The signed angle (rad) from `start` to `p`, within half a turn.
    fn angle_to(&self, start: Vec3, p: Point3) -> f64 {
        let v = p - self.center;
        self.normal.dot(start.cross(v)).atan2(start.dot(v))
    }

    /// `start` turned by `angle` (rad) in the plane: an exact turn, so that the
    /// guide keeps its sense past a right angle.
    fn turned(&self, start: Vec3, angle: f64) -> Vec3 {
        start * angle.cos() + self.normal.cross(start) * angle.sin()
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Scaling {
    what: Movable,
    center: Point3,
    /// Where the cursor is read, fixed for the gesture so factors do not jump.
    plane: Plane,
    /// Distance from the center of the grabbed point.
    grip: f64,
    factor: f64,
    lines: Vec<(Point3, Point3)>,
}

#[derive(Debug, Clone, PartialEq)]
struct Mirroring {
    what: Selection,
    bounds: (Point3, Point3),
    lines: Vec<(Point3, Point3)>,
}

impl Mirroring {
    fn of(scene: &Scene, what: Selection) -> Option<Self> {
        let lines = match &what {
            Selection::One(m) => scene.movable_lines(m),
            Selection::Nodes(tile, nodes) => picked_outline(scene, *tile, nodes),
        };
        Some(Self {
            bounds: scene.selection_bounds(&what)?,
            what,
            lines,
        })
    }

    fn center(&self) -> Point3 {
        let (lo, hi) = self.bounds;
        lo + (hi - lo) * 0.5
    }

    /// The rim of the mirror plane through `at`, a little past what is mirrored.
    fn rim(&self, at: Point3, axis: Axis) -> Vec<(Point3, Point3)> {
        let (lo, hi) = self.bounds;
        let (lo, hi) = ([lo.x, lo.y, lo.z], [hi.x, hi.y, hi.z]);
        let at = [at.x, at.y, at.z];
        let k = match axis {
            Axis::X => 0,
            Axis::Y => 1,
            Axis::Z => 2,
        };
        let (u, v) = ((k + 1) % 3, (k + 2) % 3);
        let spare = 0.1 * (hi[u] - lo[u]).max(hi[v] - lo[v]) + MIN_SLICE;
        let corner = |a: f64, b: f64| {
            let mut p = at;
            (p[u], p[v]) = (a, b);
            Point3::new(p[0], p[1], p[2])
        };
        ring(&[
            corner(lo[u] - spare, lo[v] - spare),
            corner(hi[u] + spare, lo[v] - spare),
            corner(hi[u] + spare, hi[v] + spare),
            corner(lo[u] - spare, hi[v] + spare),
        ])
    }
}

/// What Move has hold of.
#[derive(Debug, Clone, PartialEq)]
enum Grab {
    Whole(Movable),
    Nodes(TileKey, Vec<NodeId>),
    Part(PartRef),
    Opening(OpeningRef),
}

impl Grab {
    /// What a click on `hit` takes: what Select had picked, else the part of a
    /// drawing there, else (and always when copying) the whole thing.
    fn at(
        scene: &Scene,
        hit: Option<&Hit>,
        copy: bool,
        picked: Option<&(TileKey, Vec<NodeId>)>,
        opening: Option<OpeningRef>,
    ) -> Option<Grab> {
        if let Some(o) = opening {
            return Some(Grab::Opening(o));
        }
        if let Some((tile, nodes)) = picked {
            return Some(Grab::Nodes(*tile, nodes.clone()));
        }
        let hit = hit?;
        if !copy && let Some(part) = scene.part_at(hit) {
            return Some(Grab::Part(part));
        }
        scene.movable_at(hit).map(Grab::Whole)
    }

    /// Its edges, project-local. A part's are those once moved by `d`; a whole
    /// thing's are where it stands, for the preview to shift.
    fn lines(&self, scene: &Scene, d: Vec3) -> Vec<(Point3, Point3)> {
        match self {
            Grab::Whole(m) => scene.movable_lines(m),
            Grab::Nodes(tile, nodes) => picked_outline(scene, *tile, nodes),
            // Only its own points move: the attached lines stretch.
            Grab::Part(p) => scene.part_lines(p, d),
            Grab::Opening(o) => scene.opening_lines(o),
        }
    }

    /// Whether `hit` is on what moves, which it must not snap to.
    fn holds(&self, scene: &Scene, hit: &Hit) -> bool {
        match self {
            Grab::Whole(m) => scene.movable_at(hit).as_ref() == Some(m),
            Grab::Nodes(tile, nodes) => matches!(
                scene.movable_at(hit),
                Some(Movable::Node { tile: t, node }) if t == *tile && nodes.contains(&node)
            ),
            Grab::Part(p) => scene.on_part(p, hit),
            Grab::Opening(o) => scene.on_opening(o, hit.snap.position),
        }
    }
}

fn picked_outline(scene: &Scene, tile: TileKey, nodes: &[NodeId]) -> Vec<(Point3, Point3)> {
    nodes
        .iter()
        .flat_map(|&node| scene.movable_lines(&Movable::Node { tile, node }))
        .collect()
}

/// The outline of what stays picked, once a move has put it elsewhere: their
/// ids last through a move, their places do not.
fn refresh_picked(
    scene: &Scene,
    picked: Option<&(TileKey, Vec<NodeId>)>,
    lines: &mut Vec<(Point3, Point3)>,
) {
    if let Some((tile, nodes)) = picked {
        *lines = picked_outline(scene, *tile, nodes);
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Moving {
    what: Grab,
    /// The sill a dragged opening is snapped to.
    sill: Option<f64>,
    /// The snap it was taken at, so that the copy toggle can take it again.
    hit: Option<Box<Hit>>,
    base: Point3,
    cursor: Option<Point3>,
    lock: Option<Axis>,
    lines: Vec<(Point3, Point3)>,
}

/// What the next segment of a Line is held to.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Lock {
    Axis(Axis),
    /// Square to the drawing's plane.
    Normal(Vec3),
    /// `degrees` away from `from`, which `name` describes, on `plane`. One way
    /// only: the angle chose the side.
    Angle {
        from: Vec3,
        name: &'static str,
        degrees: f64,
        dir: Vec3,
        plane: Plane,
    },
}

impl Lock {
    fn dir(self) -> Vec3 {
        match self {
            Lock::Axis(a) => a.unit(),
            Lock::Normal(n) => n,
            Lock::Angle { dir, .. } => dir,
        }
    }

    fn snap(self) -> SnapLock {
        match self {
            Lock::Axis(a) => SnapLock::Axis(a),
            _ => SnapLock::Direction(self.dir()),
        }
    }

    fn describe(self) -> String {
        match self {
            Lock::Axis(a) => tf("tool.lock.axis", &[&axis_name(a)]),
            Lock::Normal(_) => t("tool.lock.normal").into(),
            Lock::Angle { name, degrees, .. } => tf("tool.lock.angle", &[&degrees, &name]),
        }
    }
}

fn part_hint(kind: &PartKind) -> &'static str {
    match kind {
        PartKind::Point => t("tool.hint.move_point"),
        PartKind::Edge => t("tool.hint.move_edge"),
        PartKind::Face => t("tool.hint.move_face"),
    }
}

fn axis_name(axis: Axis) -> &'static str {
    match axis {
        Axis::X => "X",
        Axis::Y => "Y",
        Axis::Z => "Z",
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Chain {
    anchor: Point3,
    plane: Plane,
    tile: TileKey,
    cursor: Option<Point3>,
    /// Where the pointer was last, for the side of a typed angle.
    ray: Option<PickRay>,
    /// Holds the next segment only.
    lock: Option<Lock>,
    /// Nothing drawn yet, so the plane may still follow the cursor.
    open: bool,
    /// The edge last passed over, or else the segment just drawn: what the
    /// next segment may run parallel or square to. Unit length.
    reference: Option<Vec3>,
}

impl Chain {
    /// Where the pointer puts the end of the next segment, for hover and click alike.
    fn target(
        &mut self,
        scene: &mut Scene,
        ray: PickRay,
        aperture: Aperture,
    ) -> Option<(Point3, Option<Hit>)> {
        let plane = self.next_plane();
        let (point, hit) = next_point(scene, ray, Some(self.anchor), &plane, self.lock, aperture)?;
        if let Some(dir) = hit.as_ref().and_then(|h| scene.edge_direction(h)) {
            self.reference = Some(dir);
        }
        Some(self.infer(point, hit, &plane))
    }

    /// Pulls a free point onto the line through the anchor parallel or square
    /// to the reference, within Hew's own angle for inferring an axis. Hew
    /// declares these two snap kinds and never produces them. Anything the
    /// pointer really is on wins, as does a lock.
    fn infer(&self, point: Point3, hit: Option<Hit>, plane: &Plane) -> (Point3, Option<Hit>) {
        let free = hit.as_ref().is_none_or(|h| h.snap.kind == SnapKind::OnFace);
        let n = plane.normal();
        let Some(parallel) = self
            .reference
            .filter(|r| free && self.lock.is_none() && r.dot(n).abs() <= IN_PLANE)
        else {
            return (point, hit);
        };
        let span = point - self.anchor;
        let Ok(seen) = span.normalized() else {
            return (point, hit);
        };
        for (dir, kind) in [
            (parallel, SnapKind::Parallel),
            (parallel.cross(n), SnapKind::Perpendicular),
        ] {
            if seen.dot(dir).abs() >= SOFT_AXIS_APERTURE.cos() {
                let position = self.anchor + dir * span.dot(dir);
                let snap = Snap {
                    position,
                    kind,
                    source: None,
                    sketch_source: None,
                    sketch_region_source: None,
                    sketch_curve_source: None,
                    direction: Some(dir),
                    projected_from: None,
                    crossed_edge: None,
                    pierced_face: None,
                    meeting_line: None,
                };
                let tile = self.tile;
                let cloud = None;
                return (position, Some(Hit { tile, snap, cloud }));
            }
        }
        (point, hit)
    }

    /// The plane the next segment lies on.
    fn next_plane(&self) -> Plane {
        match self.lock {
            Some(Lock::Angle { plane, .. }) => plane,
            Some(lock) => plane_along(self.anchor, lock.dir(), &self.plane, self.ray.as_ref()),
            None => self.plane,
        }
    }

    /// `p`, held to the side an angle chose: behind the anchor it means no length.
    fn ahead(&self, p: Point3) -> Point3 {
        match self.lock {
            Some(Lock::Angle { dir, .. }) if (p - self.anchor).dot(dir) < 0.0 => self.anchor,
            _ => p,
        }
    }

    /// Locks the next segment `degrees` away from the locked direction, or from
    /// the plane's first axis, on the side of it where the pointer is. A negative
    /// angle takes the other side. Typing again starts from the same direction.
    /// Needs the pointer to have moved since the last segment, to tell the side.
    fn aim(&mut self, degrees: f64) -> Result<(), EditError> {
        let ray = self.ray.ok_or(needs("error.aim_first"))?;
        let (from, name) = match self.lock {
            Some(Lock::Axis(a)) => (a.unit(), axis_name(a)),
            Some(Lock::Normal(n)) => (n, t("tool.lock.normal")),
            Some(Lock::Angle { from, name, .. }) => (from, name),
            None => {
                let name = if self.plane.normal().z.abs() > 0.999 {
                    "X"
                } else {
                    t("tool.lock.horizontal")
                };
                (plane_axes(&self.plane).0, name)
            }
        };
        let plane = plane_along(self.anchor, from, &self.plane, Some(&ray));
        let side = plane.normal().cross(from);
        let seen = ray_on_plane(&ray, &plane).map(|p| p - self.anchor);
        let sign = |v: Vec3| {
            if seen.is_some_and(|d| d.dot(v) < 0.0) {
                -1.0
            } else {
                1.0
            }
        };
        let angle = degrees.to_radians();
        self.lock = Some(Lock::Angle {
            from,
            name,
            degrees,
            dir: from * (sign(from) * angle.cos()) + side * (sign(side) * angle.sin()),
            plane,
        });
        self.cursor = None;
        Ok(())
    }
}

/// The active tool. Errors leave the tool where it was, so the user can retry.
#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    state: State,
    aperture: Aperture,
    /// Bare typed lengths are in this.
    unit: Unit,
    /// What the Paint Bucket puts on; `None` takes paint off.
    paint: Option<Paint>,
    /// What the last click did, until [`Tool::take_notice`].
    notice: Option<String>,
    preview: Preview,
}

fn query(ray: PickRay, aperture: Aperture) -> SnapQuery {
    SnapQuery {
        ray,
        anchor: None,
        lock: None,
        aperture: aperture.size,
        aperture_mode: aperture.mode,
        constraint_plane: None,
        weights: SnapWeights::default(),
        soft_axis_aperture_scale: None,
        off_plane_points: false,
        see_through_points: false,
    }
}

/// "What is under the cursor", for a click that picks rather than draws: a corner
/// does not reach past the aperture, so edges stay reachable next to it.
fn pick_query(ray: PickRay, aperture: Aperture) -> SnapQuery {
    SnapQuery {
        weights: SnapWeights::standard().for_picking(),
        ..query(ray, aperture)
    }
}

fn ground() -> Plane {
    Plane::from_point_normal(Point3::ORIGIN, Vec3::new(0.0, 0.0, 1.0)).expect("unit normal")
}

fn ray_on_plane(ray: &PickRay, plane: &Plane) -> Option<Point3> {
    let dir = ray.direction.normalized().ok()?;
    let denom = plane.normal().dot(dir);
    if denom.abs() < 1e-9 {
        return None;
    }
    let t = -plane.signed_distance(ray.origin) / denom;
    (t > 0.0).then(|| ray.origin + dir * t)
}

/// The point on the line (`at`, unit `along`) nearest the ray, as its parameter.
fn along_line(ray: &PickRay, at: Point3, along: Vec3) -> Option<f64> {
    let v = ray.direction.normalized().ok()?;
    let w = at - ray.origin;
    let uv = along.dot(v);
    let denom = 1.0 - uv * uv;
    if denom <= 1e-9 {
        return None;
    }
    let t = (uv * v.dot(w) - along.dot(w)) / denom;
    // The nearest point must be in front of the eye.
    let s = v.dot(w) + uv * t;
    (s >= 0.0).then_some(t)
}

/// Sets how far a picked face is pulled for this ray, and returns what it
/// snapped to. A snap only gives a height, as the face moves along its normal.
/// Nothing that gives one, and the nearest point on the normal decides.
fn pull_to(scene: &mut Scene, ray: PickRay, aperture: Aperture, armed: &mut Armed) -> Option<Hit> {
    let snapped = scene.snap(&query(ray, aperture)).and_then(|hit| {
        let gives_height = match hit.snap.kind {
            SnapKind::Endpoint
            | SnapKind::Center
            | SnapKind::Quadrant
            | SnapKind::Intersection
            | SnapKind::Midpoint
            | SnapKind::OnEdge
            | SnapKind::OnIntersectionLine => true,
            // Only a face square to the pull has one height wherever the ray lands.
            SnapKind::OnFace => surface_under(scene, &hit).is_some_and(|plane| {
                plane.normal().cross(armed.normal).length() < kernel::tol::NORMAL_DIRECTION
            }),
            _ => false,
        };
        let d = (hit.snap.position - armed.anchor).dot(armed.normal);
        // The picked face's own plane would hold it at zero while the ray is
        // still over the face.
        (gives_height && d.abs() >= MIN_LEN).then_some((d, hit))
    });
    match snapped {
        Some((d, hit)) => {
            armed.distance = d;
            Some(hit)
        }
        None => {
            if let Some(d) = along_line(&ray, armed.anchor, armed.normal) {
                armed.distance = d - armed.base;
            }
            None
        }
    }
}

/// Moves a side of the slice box to what the ray says: a point snapped to, or the
/// nearest place on the line out of that side.
fn pull_side(scene: &mut Scene, ray: PickRay, aperture: Aperture, grip: Grip) -> Option<Hit> {
    let slice = scene.clouds.slice?;
    let hit = scene.snap(&query(ray, aperture)).filter(|h| {
        matches!(
            h.snap.kind,
            SnapKind::Endpoint
                | SnapKind::Center
                | SnapKind::Quadrant
                | SnapKind::Intersection
                | SnapKind::Midpoint
                | SnapKind::OnEdge
                | SnapKind::OnIntersectionLine
        )
    });
    let at = grip_at(&slice, grip);
    let unit: [f64; 3] = std::array::from_fn(|k| f64::from(u8::from(k == grip.axis)));
    let along = Vec3::new(unit[0], unit[1], unit[2]);
    let value = match &hit {
        Some(h) => {
            let p = h.snap.position;
            [p.x, p.y, p.z][grip.axis]
        }
        None => {
            let d = along_line(&ray, at, along)?;
            [at.x, at.y, at.z][grip.axis] + d
        }
    };
    if let Some(slice) = &mut scene.clouds.slice {
        set_grip(slice, grip, value);
    }
    hit
}

/// `from` slid `d` meters along its normal.
fn moved(from: SectionPlane, d: f64) -> SectionPlane {
    SectionPlane {
        point: std::array::from_fn(|k| from.point[k] + from.normal[k] * d),
        ..from
    }
}

/// Slides the held plane to the cursor: to the distance of a point it snaps to,
/// else to where the ray passes the normal through the handle.
fn slide(
    scene: &mut Scene,
    ray: PickRay,
    aperture: Aperture,
    before: SectionPlane,
) -> Result<Option<Hit>, EditError> {
    let [x, y, z] = before.point;
    let [i, j, k] = before.normal;
    let (at, along) = (Point3::new(x, y, z), Vec3::new(i, j, k));
    let hit = scene.snap_whole(&query(ray, aperture)).filter(point_snap);
    let d = match &hit {
        Some(h) => Some((h.snap.position - at).dot(along)),
        None => along_line(&ray, at, along),
    };
    if let Some(d) = d {
        scene.set_section(Some(moved(before, d)))?;
    }
    Ok(hit)
}

/// The plane a click would place: parallel to the face under the cursor, through
/// the point there, else level through what is on the ground. It removes the
/// side that faces the user.
fn plane_at(
    scene: &mut Scene,
    ray: PickRay,
    aperture: Aperture,
) -> (Option<SectionPlane>, Option<Hit>) {
    let Ok(dir) = ray.direction.normalized() else {
        return (None, None);
    };
    let hit = scene.snap(&query(ray, aperture));
    let face = scene.pick_face(&ray);
    let on_face = face.and_then(|f| {
        let p = ray.origin + dir * f.depth;
        Some((p, scene.face_normal(&f, p)?))
    });
    // Only a point the plane goes through: the marker shows what a click takes.
    let hit = hit.filter(|h| {
        point_snap(h) && on_face.is_none_or(|(p, n)| (h.snap.position - p).dot(n).abs() <= 1e-6)
    });
    let corner = hit.as_ref().map(|h| h.snap.position);
    let found = match on_face {
        Some((p, n)) => Some((corner.unwrap_or(p), n)),
        None => corner
            .or_else(|| ray_on_plane(&ray, &ground()))
            .map(|p| (p, Vec3::new(0.0, 0.0, 1.0))),
    };
    let plane = found.map(|(p, n)| {
        let n = if n.dot(dir) > 0.0 { -n } else { n };
        SectionPlane {
            point: [p.x, p.y, p.z],
            normal: [n.x, n.y, n.z],
            active: true,
        }
    });
    (plane, hit)
}

/// How far around the handle a click takes it, in apertures. It is drawn as large.
const GRIP: f64 = 2.0;

/// The plane as drawn: a square as wide as the model, and the handle, a diamond
/// with its diagonals and the normal.
/// `eye` is where it is seen from, to draw the handle as large as its reach.
fn plane_lines(
    scene: &mut Scene,
    s: SectionPlane,
    aperture: Aperture,
    eye: Option<Point3>,
) -> Vec<(Point3, Point3)> {
    let [x, y, z] = s.point;
    let [i, j, k] = s.normal;
    let (at, n) = (Point3::new(x, y, z), Vec3::new(i, j, k));
    let (lo, hi) = scene
        .model_bounds()
        .unwrap_or(([x - 5.0, y - 5.0, z - 5.0], [x + 5.0, y + 5.0, z + 5.0]));
    let mid = Point3::new(
        (lo[0] + hi[0]) / 2.0,
        (lo[1] + hi[1]) / 2.0,
        (lo[2] + hi[2]) / 2.0,
    );
    let mid = mid - n * (mid - at).dot(n);
    let diag = (hi[0] - lo[0]).hypot(hi[1] - lo[1]).hypot(hi[2] - lo[2]);
    let half = (diag / 2.0).max(1.0);
    let aux = if n.z.abs() < 0.9 {
        Vec3::new(0.0, 0.0, 1.0)
    } else {
        Vec3::new(1.0, 0.0, 0.0)
    };
    let u = aux
        .cross(n)
        .normalized()
        .unwrap_or(Vec3::new(1.0, 0.0, 0.0));
    let v = n.cross(u);
    let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .map(|(a, b)| mid + u * (a * half) + v * (b * half));
    let mut lines: Vec<_> = (0..4).map(|c| (corners[c], corners[(c + 1) % 4])).collect();
    let far = eye.map_or(diag.max(1.0), |e| (at - e).length());
    let r = aperture.at(far) * GRIP;
    lines.extend([u, v, n].map(|a| (at - a * r, at + a * r)));
    let tips = [u, v, -u, -v].map(|a| at + a * r);
    lines.extend((0..4).map(|c| (tips[c], tips[(c + 1) % 4])));
    lines
}

/// A corner of the box in plan: where a snap landed, or where the ray meets the
/// level `z`.
fn corner_at(ray: &PickRay, hit: Option<&Hit>, z: f64) -> Option<Point3> {
    if let Some(h) = hit {
        return Some(h.snap.position);
    }
    let level =
        Plane::from_point_normal(Point3::new(0.0, 0.0, z), Vec3::new(0.0, 0.0, 1.0)).ok()?;
    ray_on_plane(ray, &level)
}

/// The twelve edges of a box.
fn box_lines(min: [f64; 3], max: [f64; 3]) -> Vec<(Point3, Point3)> {
    let at = |i: usize| {
        let pick = |k: usize| if i >> k & 1 == 1 { max[k] } else { min[k] };
        Point3::new(pick(0), pick(1), pick(2))
    };
    let mut lines = Vec::with_capacity(12);
    for i in 0..8usize {
        for k in 0..3 {
            if i >> k & 1 == 0 {
                lines.push((at(i), at(i | 1 << k)));
            }
        }
    }
    lines
}

/// The plane of the solid face or sketch region an `OnFace` snap landed on.
fn surface_under(scene: &Scene, hit: &Hit) -> Option<Plane> {
    let shape = match (hit.snap.source, hit.snap.sketch_region_source) {
        (Some(source), _) => scene.face_shape(hit.tile, source),
        (None, Some((sketch, region))) => scene.region_shape(hit.tile, sketch, region),
        (None, None) => None,
    };
    shape.map(|(plane, _)| plane)
}

/// In-plane directions: world X projected onto a near-horizontal plane,
/// otherwise horizontal and upward along the plane.
fn plane_axes(plane: &Plane) -> (Vec3, Vec3) {
    let n = plane.normal();
    let u = if n.z.abs() > 0.999 {
        let x = Vec3::new(1.0, 0.0, 0.0);
        (x - n * n.dot(x)).normalized()
    } else {
        Vec3::new(0.0, 0.0, 1.0).cross(n).normalized()
    }
    .expect("n is unit and not parallel to the reference");
    (u, n.cross(u))
}

/// A plane through `anchor` holding `along`: `plane` itself when it can, otherwise
/// the axis plane that faces the eye most. Axis planes, so that lines locked one
/// after another can still close into a region.
fn plane_along(anchor: Point3, along: Vec3, plane: &Plane, ray: Option<&PickRay>) -> Plane {
    if plane.normal().dot(along).abs() <= IN_PLANE {
        return *plane;
    }
    let view = ray
        .and_then(|r| r.direction.normalized().ok())
        .unwrap_or(Vec3::new(0.0, 0.0, 1.0));
    let (u, v) = plane_axes(plane);
    [
        Vec3::new(1.0, 0.0, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(0.0, 0.0, 1.0),
        u,
        v,
    ]
    .into_iter()
    .filter(|n| n.dot(along).abs() <= IN_PLANE)
    .max_by(|a, b| a.dot(view).abs().total_cmp(&b.dot(view).abs()))
    .and_then(|n| Plane::from_point_normal(anchor, n).ok())
    .unwrap_or(*plane)
}

/// `p` moved onto `plane`: snaps land within rounding of it, and the kernel
/// takes only exact sketch points.
fn on_plane(p: Point3, plane: &Plane) -> Point3 {
    p - plane.normal() * plane.signed_distance(p)
}

/// What the Tape spans from its start `a` to the cursor. From an edge it measures
/// square to the edge, as that is the distance of the guide it leaves; along the
/// edge itself it is the plain distance.
fn tape_span(a: Point3, along: Option<Vec3>, cursor: Point3) -> Vec3 {
    let d = cursor - a;
    match along {
        Some(u) if (d - u * d.dot(u)).length() >= MIN_LEN => d - u * d.dot(u),
        _ => d,
    }
}

/// The snap for where a drawing starts. The Z axis does not count: a click on the
/// ground that happens to be in line with it would start the drawing in mid-air.
fn start_snap(scene: &mut Scene, ray: PickRay, aperture: Aperture) -> Option<Hit> {
    scene
        .snap(&query(ray, aperture))
        .filter(|h| h.snap.kind != SnapKind::OnAxis || h.snap.position.z.abs() <= ON_PLANE)
}

/// A first click: the point, the plane the drawing will lie on, and the tile
/// holding what it joins. The face under the cursor gives the plane; any other
/// snap a horizontal plane through it; nothing at all the ground.
fn first_point(
    scene: &mut Scene,
    ray: PickRay,
    aperture: Aperture,
) -> Option<(Point3, Plane, TileKey)> {
    let own_tile = |p: Point3| TileKey::of([p.x, p.y]);
    let Some(hit) = start_snap(scene, ray, aperture) else {
        return ray_on_plane(&ray, &ground()).map(|p| (p, ground(), own_tile(p)));
    };
    let p = hit.snap.position;
    // A pure direction snap carries no geometry, so no tile of its own.
    let tile = match hit.snap.kind {
        SnapKind::Endpoint
        | SnapKind::Midpoint
        | SnapKind::Center
        | SnapKind::OnEdge
        | SnapKind::OnIntersectionLine
        | SnapKind::OnFace => hit.tile,
        _ => own_tile(p),
    };
    let on_face = hit.snap.source.and_then(|s| match s.element {
        ElementRef::Face(_) if s.instance.is_none() => scene.face_shape(hit.tile, s),
        _ => None,
    });
    let on_region = hit
        .snap
        .sketch_region_source
        .and_then(|(sk, r)| scene.region_shape(hit.tile, sk, r));
    // A corner or edge outranks the face it bounds: the face under the ray
    // still gives the plane when the snap lies on it.
    let plane = match on_face.or(on_region) {
        Some((plane, _)) => plane,
        None => {
            let beneath = scene
                .pick_face(&ray)
                .and_then(|f| scene.face_shape(f.tile, f.source))
                .map(|shape| shape.0)
                .filter(|plane| plane.signed_distance(p).abs() <= ON_PLANE);
            match beneath {
                Some(plane) => plane,
                None => Plane::from_point_normal(p, Vec3::new(0.0, 0.0, 1.0)).ok()?,
            }
        }
    };
    Some((on_plane(p, &plane), plane, tile))
}

/// The face under the cursor that holds `anchor`. A first click on an edge or
/// corner cannot tell which of its faces is meant; where the cursor goes next can.
fn plane_under(scene: &mut Scene, ray: &PickRay, anchor: Point3) -> Option<Plane> {
    let face = scene.pick_face(ray)?;
    let (plane, _) = scene.face_shape(face.tile, face.source)?;
    (plane.signed_distance(anchor).abs() <= ON_PLANE).then_some(plane)
}

/// A later point of a gesture, kept on `plane`. `anchor` turns on axis inference
/// from that point; a rectangle passes none, as a corner pulled onto an axis
/// through the first corner would leave it no area.
fn next_point(
    scene: &mut Scene,
    ray: PickRay,
    anchor: Option<Point3>,
    plane: &Plane,
    lock: Option<Lock>,
    aperture: Aperture,
) -> Option<(Point3, Option<Hit>)> {
    let q = SnapQuery {
        anchor,
        lock: lock.map(Lock::snap),
        constraint_plane: Some(*plane),
        ..query(ray, aperture)
    };
    let hit = scene.snap(&q);
    if let Some(h) = hit
        && plane.signed_distance(h.snap.position).abs() <= ON_PLANE
    {
        return Some((on_plane(h.snap.position, plane), hit));
    }
    let point = match (lock, anchor) {
        (Some(lock), Some(a)) => {
            let u = lock.dir();
            on_plane(a + u * along_line(&ray, a, u)?, plane)
        }
        _ => ray_on_plane(&ray, plane)?,
    };
    Some((point, None))
}

/// Where a moved thing's base point lands: a snap, the locked axis, or the
/// horizontal plane through the base; a part of a drawing stays on the drawing's
/// plane. It never snaps to itself: its faces and corners travel with it, and
/// would pull it towards the eye.
// ponytail: a snap on itself hides whatever was behind it for that frame. Taking
// the object out of its cell's index (`remove_object`) would fix that.
fn move_point(
    scene: &mut Scene,
    ray: PickRay,
    m: &Moving,
    aperture: Aperture,
) -> Option<(Point3, Option<Hit>)> {
    let q = SnapQuery {
        anchor: Some(m.base),
        lock: m.lock.map(SnapLock::Axis),
        ..query(ray, aperture)
    };
    let hit = scene.snap(&q).filter(|h| !m.what.holds(scene, h));
    if let Some(h) = hit {
        return Some((h.snap.position, hit));
    }
    if let Some(axis) = m.lock {
        let u = axis.unit();
        return Some((m.base + u * along_line(&ray, m.base, u)?, None));
    }
    let normal = match &m.what {
        Grab::Part(p) => scene.part_normal(p)?,
        _ => Vec3::new(0.0, 0.0, 1.0),
    };
    let plane = Plane::from_point_normal(m.base, normal).ok()?;
    ray_on_plane(&ray, &plane).map(|p| (p, None))
}

/// Where a dragged window or door lands: a snap to a point, the locked axis or
/// the wall's plane through the base, all taken along the wall. Returns the base
/// moved by that much, the snap, and the sill snapped to.
fn drag_point(
    scene: &mut Scene,
    ray: PickRay,
    m: &Moving,
    o: &OpeningRef,
    copy: bool,
    aperture: Aperture,
) -> Option<(Point3, Option<Hit>, Option<f64>)> {
    let q = SnapQuery {
        anchor: Some(m.base),
        lock: m.lock.map(SnapLock::Axis),
        ..query(ray, aperture)
    };
    let hit = scene.snap(&q).filter(|h| {
        matches!(
            h.snap.kind,
            SnapKind::Endpoint
                | SnapKind::Midpoint
                | SnapKind::Center
                | SnapKind::Quadrant
                | SnapKind::Intersection
        ) && !m.what.holds(scene, h)
    });
    let normal = scene.wall_inward(o)?;
    let along = |v: Vec3| v - normal * v.dot(normal);
    // `None` for a lock along the wall's normal: nothing can move.
    let dir = m.lock.and_then(|axis| along(axis.unit()).normalized().ok());
    let to = match (hit, dir) {
        (Some(h), _) => h.snap.position,
        (None, Some(u)) => m.base + u * along_line(&ray, m.base, u)?,
        (None, None) => {
            let plane = Plane::from_point_normal(m.base, normal).ok()?;
            ray_on_plane(&ray, &plane)?
        }
    };
    let mut d = along(to - m.base);
    if m.lock.is_some() {
        d = dir.map_or(Vec3::new(0.0, 0.0, 0.0), |u| u * d.dot(u));
    }
    let mut sill = None;
    if hit.is_none() && d.length() >= MIN_LEN {
        let c = o.tile.center();
        let aimed = PickRay {
            origin: Point3::new(
                ray.origin.x - c[0],
                ray.origin.y - c[1],
                ray.origin.z - c[2],
            ),
            direction: ray.direction,
        };
        let free = match m.lock {
            None => (true, true),
            Some(Axis::Z) => (false, true),
            Some(_) => (true, false),
        };
        let (at, snapped) = scene.drag_snaps(o, o.at + d, !copy, free, &aimed, aperture);
        d = at - o.at;
        sill = snapped;
    }
    Some((m.base + d, hit, sill))
}

/// The offset that brings a moved cloud's base to `to`.
fn moved_offset(m: &MovingCloud, to: Point3) -> [f64; 3] {
    let d = to - m.base;
    [m.from[0] + d.x, m.from[1] + d.y, m.from[2] + d.z]
}

/// Where a moved cloud's base point lands: a snap on anything but itself, the locked
/// axis, or the horizontal plane through the base.
fn cloud_point(
    scene: &mut Scene,
    ray: PickRay,
    m: &MovingCloud,
    aperture: Aperture,
) -> Option<(Point3, Option<Hit>)> {
    let q = SnapQuery {
        anchor: Some(m.base),
        lock: m.lock.map(SnapLock::Axis),
        ..query(ray, aperture)
    };
    if let Some(h) = scene.snap(&q) {
        return Some((h.snap.position, Some(h)));
    }
    if let Some(axis) = m.lock {
        let u = axis.unit();
        return Some((m.base + u * along_line(&ray, m.base, u)?, None));
    }
    let plane = Plane::from_point_normal(m.base, Vec3::new(0.0, 0.0, 1.0)).ok()?;
    ray_on_plane(&ray, &plane).map(|p| (p, None))
}

/// The plane to read a scaling cursor on: horizontal through `center`, or the
/// vertical plane facing the eye when looking along the horizontal.
fn scale_plane(ray: &PickRay, center: Point3) -> Option<Plane> {
    let dir = ray.direction.normalized().ok()?;
    let normal = if dir.z.abs() > 0.1 {
        Vec3::new(0.0, 0.0, 1.0)
    } else {
        Vec3::new(dir.x, dir.y, 0.0).normalized().ok()?
    };
    Plane::from_point_normal(center, normal).ok()
}

/// `sides` points around `center` on `plane`, the first towards `toward`.
fn round_points(
    center: Point3,
    plane: &Plane,
    radius: f64,
    sides: u32,
    toward: Option<Point3>,
) -> Vec<Point3> {
    let (u, v) = plane_axes(plane);
    let (cx, cy) = toward.map_or((1.0, 0.0), |p| ((p - center).dot(u), (p - center).dot(v)));
    let start = if cx == 0.0 && cy == 0.0 {
        0.0
    } else {
        cy.atan2(cx)
    };
    (0..sides)
        .map(|k| {
            let a = start + std::f64::consts::TAU * f64::from(k) / f64::from(sides);
            on_plane(
                center + u * (radius * a.cos()) + v * (radius * a.sin()),
                plane,
            )
        })
        .collect()
}

/// An arc from `a` to `b` through the point `sagitta` off the chord's middle, on
/// the side of `plane.normal() x (b - a)`: its points and center.
fn arc_points(a: Point3, b: Point3, sagitta: f64, plane: &Plane) -> Option<(Vec<Point3>, Point3)> {
    let chord = b - a;
    let half = chord.length() / 2.0;
    if half < MIN_LEN || sagitta.abs() < MIN_LEN {
        return None;
    }
    let side = plane.normal().cross(chord).normalized().ok()?;
    let apex = a + chord * 0.5 + side * sagitta;
    let radius = (half * half + sagitta * sagitta) / (2.0 * sagitta.abs());
    let center = apex - side * (sagitta.signum() * radius);
    // The inscribed angle at the apex is half the central angle on each side.
    let sweep = 4.0 * sagitta.abs().atan2(half);
    // Even, so the apex is a vertex and can be snapped to.
    let half_turns = sweep / std::f64::consts::TAU * ARC_SIDES_PER_TURN / 2.0;
    let n = ((half_turns - 1e-9).ceil() as usize * 2).max(MIN_ARC_SIDES);
    let from = a - center;
    let across = plane.normal().cross(from);
    // Which way round passes the apex.
    let turn = if (apex - center).dot(across) >= 0.0 {
        1.0
    } else {
        -1.0
    };
    let mut points: Vec<Point3> = (0..=n)
        .map(|k| {
            let t = sweep * k as f64 / n as f64;
            on_plane(center + from * t.cos() + across * (turn * t.sin()), plane)
        })
        .collect();
    points[0] = a;
    *points.last_mut()? = b;
    Some((points, center))
}

/// Whether `p` lies inside the ring, in the plane's axes.
fn inside_ring(p: Point3, ring: &[Point3], plane: &Plane) -> bool {
    let (u, v) = plane_axes(plane);
    let at = |q: Point3| ((q - p).dot(u), (q - p).dot(v));
    let mut inside = false;
    for k in 0..ring.len() {
        let (x0, y0) = at(ring[k]);
        let (x1, y1) = at(ring[(k + 1) % ring.len()]);
        if (y0 > 0.0) != (y1 > 0.0) && x0 + (0.0 - y0) * (x1 - x0) / (y1 - y0) > 0.0 {
            inside = !inside;
        }
    }
    inside
}

/// How far `p` is from the ring's edges.
fn ring_distance(p: Point3, ring: &[Point3]) -> f64 {
    (0..ring.len())
        .map(|k| {
            let (a, b) = (ring[k], ring[(k + 1) % ring.len()]);
            let ab = b - a;
            let t = ((p - a).dot(ab) / ab.dot(ab).max(1e-18)).clamp(0.0, 1.0);
            (a + ab * t - p).length()
        })
        .fold(f64::INFINITY, f64::min)
}

/// A rotation of `angle` (rad) about the line through `center` along `axis`.
fn rotation_about(center: Point3, axis: Vec3, angle: f64) -> Result<Transform, EditError> {
    let to = center - Point3::ORIGIN;
    let spin = Transform::rotation(axis, angle).map_err(|_| needs("error.bad_rotation_axis"))?;
    Ok(Transform::translation(-to)
        .then(&spin)
        .then(&Transform::translation(to)))
}

fn scaling_about(center: Point3, factor: f64) -> Transform {
    let to = center - Point3::ORIGIN;
    Transform::translation(-to)
        .then(&Transform::uniform_scale(factor))
        .then(&Transform::translation(to))
}

/// The cursor's direction from `center`, in the plane normal to `axis`.
fn direction_in_plane(ray: &PickRay, center: Point3, axis: Vec3) -> Option<Vec3> {
    let plane = Plane::from_point_normal(center, axis).ok()?;
    (ray_on_plane(ray, &plane)? - center).normalized().ok()
}

/// Rounds to a multiple of 15 degrees within 1.5 degrees of one.
fn detent(angle: f64) -> f64 {
    let step = 15f64.to_radians();
    let near = (angle / step).round() * step;
    if (angle - near).abs() <= 1.5f64.to_radians() {
        near
    } else {
        angle
    }
}

/// `count` from a typed array mark: `Copies` keeps the step, `Divide` splits it.
fn typed_array(v: Vcb) -> Option<(NonZeroU32, f64)> {
    match v {
        Vcb::Copies(n) => Some((n, 1.0)),
        Vcb::Divide(n) => Some((n, 1.0 / f64::from(n.get()))),
        _ => None,
    }
}

fn ring(points: &[Point3]) -> Vec<(Point3, Point3)> {
    (0..points.len())
        .map(|k| (points[k], points[(k + 1) % points.len()]))
        .collect()
}

fn rectangle(a: Point3, plane: &Plane, w: f64, d: f64) -> Vec<Point3> {
    let (u, v) = plane_axes(plane);
    vec![a, a + u * w, a + u * w + v * d, a + v * d]
}

/// Width and depth from `a` to `b` along the plane's axes.
fn spans(a: Point3, b: Point3, plane: &Plane) -> (f64, f64) {
    let (u, v) = plane_axes(plane);
    ((b - a).dot(u), (b - a).dot(v))
}

/// `f`, `s`, `g`, `h`, `m` or the English word, any case.
fn roof_kind_named(text: &str) -> Option<RoofKind> {
    match text.trim().to_ascii_lowercase().as_str() {
        "f" | "flat" => Some(RoofKind::Flat),
        "s" | "shed" => Some(RoofKind::Shed),
        "g" | "gable" => Some(RoofKind::Gable),
        "h" | "hip" => Some(RoofKind::Hip),
        "m" | "mansard" => Some(RoofKind::Mansard),
        _ => None,
    }
}

/// `u`, `s`, `i` or the English word, any case.
fn boolean_op_named(text: &str) -> Option<BooleanOp> {
    match text.trim().to_ascii_lowercase().as_str() {
        "u" | "union" => Some(BooleanOp::Union),
        "s" | "subtract" => Some(BooleanOp::Subtract),
        "i" | "intersect" => Some(BooleanOp::Intersect),
        _ => None,
    }
}

fn boolean_name(op: BooleanOp) -> String {
    t(match op {
        BooleanOp::Union => "boolean.union",
        BooleanOp::Subtract => "boolean.subtract",
        BooleanOp::Intersect => "boolean.intersect",
    })
    .into()
}

fn roof_name(kind: RoofKind) -> String {
    t(match kind {
        RoofKind::Flat => "roof.flat",
        RoofKind::Shed => "roof.shed",
        RoofKind::Gable => "roof.gable",
        RoofKind::Hip => "roof.hip",
        RoofKind::Mansard => "roof.mansard",
    })
    .into()
}

/// The edges of every node picked, for the outline.
fn lines_of(scene: &Scene, nodes: &[(TileKey, NodeId)]) -> Vec<(Point3, Point3)> {
    nodes
        .iter()
        .flat_map(|&(tile, node)| scene.movable_lines(&Movable::Node { tile, node }))
        .collect()
}

fn needs(what: &'static str) -> EditError {
    EditError::Unsupported(what)
}

impl Tool {
    /// `aperture`: the pick reach, from the UI's pixels.
    fn with(state: State, aperture: impl Into<Aperture>) -> Self {
        let aperture = aperture.into();
        Tool {
            state,
            aperture,
            unit: Unit::default(),
            paint: None,
            notice: None,
            preview: Preview::default(),
        }
    }

    pub fn select(aperture: impl Into<Aperture>) -> Self {
        Self::with(
            State::Select {
                selected: None,
                outline: Vec::new(),
                nodes: Vec::new(),
                opening: None,
            },
            aperture,
        )
    }

    pub fn line(aperture: impl Into<Aperture>) -> Self {
        Self::with(State::Line { chain: None }, aperture)
    }

    pub fn rectangle(aperture: impl Into<Aperture>) -> Self {
        Self::with(
            State::Rectangle {
                first: None,
                cursor: None,
            },
            aperture,
        )
    }

    /// Moves a point cloud: click a point of it, then where that point should go.
    pub fn cloud_move(aperture: impl Into<Aperture>) -> Self {
        Self::with(
            State::CloudMove {
                target: None,
                moving: None,
            },
            aperture,
        )
    }

    /// Makes `id` the cloud this tool moves, so that the base can be any point.
    pub fn set_cloud_target(&mut self, id: u32) {
        if let State::CloudMove { target, .. } = &mut self.state {
            *target = Some(id);
        }
    }

    /// The box that hides the points outside it.
    pub fn cloud_slice(aperture: impl Into<Aperture>) -> Self {
        Self::with(
            State::CloudSlice {
                first: None,
                cursor: None,
                holding: None,
                hover: None,
                shown: None,
                eye: None,
            },
            aperture,
        )
    }

    pub fn section(aperture: impl Into<Aperture>) -> Self {
        Self::with(
            State::Section {
                holding: None,
                again: false,
                shown: None,
                lines: Vec::new(),
                eye: None,
            },
            aperture,
        )
    }

    pub fn push_pull(aperture: impl Into<Aperture>) -> Self {
        Self::with(
            State::PushPull {
                armed: None,
                also: Vec::new(),
                picked: Vec::new(),
                picked_lines: Vec::new(),
                hover: Vec::new(),
                keep: false,
            },
            aperture,
        )
    }

    pub fn move_tool(aperture: impl Into<Aperture>) -> Self {
        Self::with(
            State::Move {
                moving: None,
                hover: Vec::new(),
                hover_part: None,
                picked: None,
                picked_lines: Vec::new(),
                opening: None,
                copy: false,
                last: None,
            },
            aperture,
        )
    }

    pub fn rotate(aperture: impl Into<Aperture>) -> Self {
        Self::with(
            State::Rotate {
                turning: None,
                hover: Vec::new(),
                copy: false,
                last: None,
            },
            aperture,
        )
    }

    pub fn scale(aperture: impl Into<Aperture>) -> Self {
        Self::with(
            State::Scale {
                scaling: None,
                hover: Vec::new(),
            },
            aperture,
        )
    }

    pub fn mirror(aperture: impl Into<Aperture>) -> Self {
        Self::with(
            State::Mirror {
                held: None,
                keep: false,
                hover: Vec::new(),
                at: None,
                axis: Axis::X,
                copy: false,
            },
            aperture,
        )
    }

    pub fn circle(aperture: impl Into<Aperture>) -> Self {
        Self::with(
            State::Round {
                kind: SketchCurveKind::Circle,
                sides: 48,
                center: None,
                cursor: None,
            },
            aperture,
        )
    }

    pub fn polygon(aperture: impl Into<Aperture>) -> Self {
        Self::with(
            State::Round {
                kind: SketchCurveKind::Polygon,
                sides: 6,
                center: None,
                cursor: None,
            },
            aperture,
        )
    }

    pub fn arc(aperture: impl Into<Aperture>) -> Self {
        Self::with(
            State::Arc {
                start: None,
                end: None,
                cursor: None,
            },
            aperture,
        )
    }

    pub fn offset(aperture: impl Into<Aperture>) -> Self {
        Self::with(
            State::Offset {
                armed: None,
                cursor: None,
                hover: Vec::new(),
            },
            aperture,
        )
    }

    pub fn tape(aperture: impl Into<Aperture>) -> Self {
        Self::with(
            State::Tape {
                from: None,
                cursor: None,
            },
            aperture,
        )
    }

    pub fn protractor(aperture: impl Into<Aperture>) -> Self {
        Self::with(
            State::Protractor {
                from: None,
                cursor: None,
                clockwise: false,
            },
            aperture,
        )
    }

    pub fn follow_me(aperture: impl Into<Aperture>) -> Self {
        Self::with(
            State::Follow {
                profile: None,
                outline: Vec::new(),
            },
            aperture,
        )
    }

    /// The Roof tool, gable until a typed `f`, `s`, `g`, `h` or `m` says otherwise.
    pub fn roof(aperture: impl Into<Aperture>) -> Self {
        Self::roof_of(RoofKind::Gable, aperture)
    }

    fn roof_of(kind: RoofKind, aperture: impl Into<Aperture>) -> Self {
        Self::with(
            State::Roof {
                kind,
                armed: None,
                hover: Vec::new(),
                picked: None,
            },
            aperture,
        )
    }

    /// The Window tool, at [`OpeningSpec::new`] until a size is typed.
    pub fn window(aperture: impl Into<Aperture>) -> Self {
        Self::opening_of(OpeningSpec::new(OpeningKind::Window), aperture)
    }

    /// The Door tool, as [`Tool::window`].
    pub fn door(aperture: impl Into<Aperture>) -> Self {
        Self::opening_of(OpeningSpec::new(OpeningKind::Door), aperture)
    }

    fn opening_of(spec: OpeningSpec, aperture: impl Into<Aperture>) -> Self {
        Self::with(
            State::Opening {
                spec,
                hover: Vec::new(),
                reason: None,
                last: None,
            },
            aperture,
        )
    }

    /// The Facade tool with `spec`, for one wall or all.
    pub fn facade(aperture: impl Into<Aperture>, spec: FacadeSpec, all_walls: bool) -> Self {
        Self::with(
            State::Facade {
                spec,
                all_walls,
                hover: Vec::new(),
                found: None,
            },
            aperture,
        )
    }

    /// The component library tool with `part`; `all`: a frame or leaf goes into
    /// every opening of its kind.
    pub fn component(aperture: impl Into<Aperture>, part: Part, all: bool) -> Self {
        Self::with(
            State::Component {
                part,
                all,
                hover: Vec::new(),
                reason: None,
            },
            aperture,
        )
    }

    /// What the Facade tool will cut; `None` for any other tool.
    pub fn facade_settings(&self) -> Option<(FacadeSpec, bool)> {
        match self.state {
            State::Facade {
                spec, all_walls, ..
            } => Some((spec, all_walls)),
            _ => None,
        }
    }

    /// Changes what the Facade tool will cut; the outlines wait for the next
    /// hover. Any other tool ignores it.
    pub fn set_facade(&mut self, spec: FacadeSpec, all_walls: bool) {
        if matches!(self.state, State::Facade { .. }) {
            self.state = Self::facade(self.aperture, spec, all_walls).state;
            self.preview = Preview::default();
        }
    }

    /// What the component tool will place; `None` for any other tool.
    pub fn component_settings(&self) -> Option<(Part, bool)> {
        match self.state {
            State::Component { part, all, .. } => Some((part, all)),
            _ => None,
        }
    }

    /// As [`Tool::set_facade`], for the component tool.
    pub fn set_component(&mut self, part: Part, all: bool) {
        if matches!(self.state, State::Component { .. }) {
            self.state = Self::component(self.aperture, part, all).state;
            self.preview = Preview::default();
        }
    }

    /// What the last click did, once.
    pub fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }

    /// The size the Window or Door tool will cut; `None` for any other tool.
    pub fn opening_spec(&self) -> Option<OpeningSpec> {
        match self.state {
            State::Opening { spec, .. } => Some(spec),
            _ => None,
        }
    }

    /// Gives the Window or Door tool the size of an earlier one of its kind. Any
    /// other tool, and the other kind, take no notice.
    pub fn set_opening_spec(&mut self, new: OpeningSpec) {
        if let State::Opening { spec, .. } = &mut self.state
            && spec.kind == new.kind
        {
            *spec = new;
        }
    }

    /// The Boolean tool, union until a typed `u`, `s` or `i` says otherwise.
    pub fn boolean(aperture: impl Into<Aperture>) -> Self {
        Self::boolean_of(BooleanOp::Union, aperture)
    }

    fn boolean_of(op: BooleanOp, aperture: impl Into<Aperture>) -> Self {
        Self::with(
            State::Boolean {
                op,
                first: None,
                first_lines: Vec::new(),
                hover: Vec::new(),
            },
            aperture,
        )
    }

    /// The operation the Boolean tool will do; `None` for any other tool.
    pub fn boolean_op(&self) -> Option<BooleanOp> {
        match self.state {
            State::Boolean { op, .. } => Some(op),
            _ => None,
        }
    }

    /// The roof kind the Roof tool will make; `None` for any other tool.
    pub fn roof_kind(&self) -> Option<RoofKind> {
        match self.state {
            State::Roof { kind, .. } => Some(kind),
            _ => None,
        }
    }

    /// What a roof fitted to points goes on: the clicked face's solid, or else
    /// the one node Select had picked. `None` for any other tool.
    pub fn roof_target(&self) -> Option<(TileKey, NodeId)> {
        let State::Roof { armed, picked, .. } = &self.state else {
            return None;
        };
        match armed.as_ref().map(|a| &a.target) {
            Some(&Target::Solid { tile, source }) => Some((tile, NodeId::Object(source.object))),
            _ => *picked,
        }
    }

    /// Ends the Roof tool's gesture and takes `to` as its solid.
    pub fn set_roof_target(&mut self, to: (TileKey, NodeId)) {
        if let State::Roof { armed, picked, .. } = &mut self.state {
            *armed = None;
            *picked = Some(to);
        }
        self.preview = Preview::default();
    }

    /// What the Tape reads now, in meters.
    pub fn measure(&self) -> Option<f64> {
        match &self.state {
            State::Tape {
                from: Some((a, along)),
                cursor: Some(b),
            } => Some(tape_span(*a, *along, *b).length()),
            _ => None,
        }
    }

    /// What the Protractor reads now, in degrees from 0 to 180.
    pub fn angle(&self) -> Option<f64> {
        match &self.state {
            State::Protractor {
                from: Some(m),
                cursor: Some(c),
                ..
            } => Some(m.angle_to(m.start?, *c).abs().to_degrees()),
            _ => None,
        }
    }

    /// What the tool waits for now, in words for the status bar.
    pub fn hint(&self) -> String {
        if let State::Roof { kind, armed, .. } = &self.state {
            let key = if armed.is_none() {
                "tool.hint.roof_pick"
            } else {
                "tool.hint.roof_height"
            };
            return tf(key, &[&roof_name(*kind)]);
        }
        if let State::Boolean { op, first, .. } = &self.state {
            let key = if first.is_none() {
                "tool.hint.boolean_first"
            } else {
                "tool.hint.boolean_second"
            };
            return tf(key, &[&boolean_name(*op)]);
        }
        if let State::Facade { found, .. } = &self.state {
            return match found {
                None => t("tool.hint.facade").into(),
                Some(Ok((floors, made, skipped))) => {
                    tf("tool.hint.facade_plan", &[floors, made, skipped])
                }
                Some(Err(why)) => why.to_string(),
            };
        }
        if let State::Component { part, reason, .. } = &self.state {
            if let Some(why) = reason {
                return why.to_string();
            }
            return t(match part {
                Part::WindowFrame { .. } => "tool.hint.component_window",
                Part::DoorLeaf { .. } => "tool.hint.component_door",
                Part::Column { .. } => "tool.hint.component_column",
                _ => "tool.hint.component_wall",
            })
            .into();
        }
        if let State::Opening { spec, reason, .. } = &self.state {
            if let Some(why) = reason {
                return why.to_string();
            }
            let name = t(match spec.kind {
                OpeningKind::Window => "toolbar.window",
                OpeningKind::Door => "toolbar.door",
            });
            return tf("tool.hint.opening", &[&name]);
        }
        let s = match &self.state {
            State::Select { .. } => t("tool.hint.select"),
            State::Line { chain: None } => t("tool.hint.line_start"),
            State::Line { chain: Some(c) } => {
                return match c.lock {
                    Some(l) => tf(
                        "tool.hint.line_locked",
                        &[
                            &l.describe(),
                            &t(if matches!(l, Lock::Angle { .. }) {
                                "tool.hint.lock_change"
                            } else {
                                "tool.hint.lock_release"
                            }),
                        ],
                    ),
                    None => t("tool.hint.line_next").into(),
                };
            }
            State::Rectangle { first: None, .. } => t("tool.hint.rect_first"),
            State::Rectangle { .. } => t("tool.hint.rect_second"),
            State::CloudMove {
                moving: Some(_), ..
            } => t("tool.hint.cloud_move_dest"),
            State::CloudMove {
                target: Some(_), ..
            } => t("tool.hint.cloud_move_ref"),
            State::CloudMove { .. } => t("tool.hint.cloud_move_pick"),
            State::CloudSlice { first: Some(_), .. } => t("tool.hint.cloud_slice_second"),
            State::CloudSlice {
                holding: Some(_), ..
            } => t("tool.hint.cloud_slice_hold"),
            State::CloudSlice { shown: Some(_), .. } => t("tool.hint.cloud_slice_shown"),
            State::CloudSlice { .. } => t("tool.hint.cloud_slice_first"),
            State::Section {
                holding: Some(_), ..
            } => t("tool.hint.section_hold"),
            State::Section {
                shown: Some(_),
                again: false,
                ..
            } => t("tool.hint.section_placed"),
            State::Section { .. } => t("tool.hint.section_place"),
            State::PushPull {
                armed: None,
                keep: true,
                ..
            } => t("tool.hint.pushpull_keep"),
            State::PushPull { armed: None, .. } => t("tool.hint.pushpull_pick"),
            State::PushPull { .. } => t("tool.hint.pushpull_height"),
            State::Move {
                moving: Some(m), ..
            } => match &m.what {
                Grab::Part(p) => part_hint(&p.kind),
                _ => t("tool.hint.move_dest"),
            },
            State::Move {
                picked: Some(_), ..
            } => t("tool.hint.move_picked"),
            State::Move {
                hover_part: Some(kind),
                ..
            } => part_hint(kind),
            State::Move { .. } => t("tool.hint.move_pick"),
            State::Rotate { turning: None, .. } => t("tool.hint.rotate_pick"),
            State::Rotate {
                turning: Some(turning),
                ..
            } if turning.reference.is_none() => t("tool.hint.rotate_zero"),
            State::Rotate { .. } => t("tool.hint.rotate_angle"),
            State::Scale { scaling: None, .. } => t("tool.hint.scale_pick"),
            State::Scale { .. } => t("tool.hint.scale_factor"),
            State::Mirror { held: None, .. } => t("tool.hint.mirror_pick"),
            State::Mirror { .. } => t("tool.hint.mirror_plane"),
            State::Paint { .. } => t("tool.hint.paint"),
            State::Erase { .. } => t("tool.hint.erase"),
            State::Round { center: None, .. } => t("tool.hint.round_center"),
            State::Round { .. } => t("tool.hint.round_radius"),
            State::Arc { start: None, .. } => t("tool.hint.arc_first"),
            State::Arc { end: None, .. } => t("tool.hint.arc_second"),
            State::Arc { .. } => t("tool.hint.arc_height"),
            State::Offset { armed: None, .. } => t("tool.hint.offset_pick"),
            State::Offset { .. } => t("tool.hint.offset_dist"),
            State::Tape { from: None, .. } => t("tool.hint.tape_start"),
            State::Tape { .. } => t("tool.hint.tape_move"),
            State::Protractor { from: None, .. } => t("tool.hint.protractor_center"),
            State::Protractor {
                from: Some(Measuring { start: None, .. }),
                ..
            } => t("tool.hint.protractor_start"),
            State::Protractor { .. } => t("tool.hint.protractor_end"),
            State::Follow { profile: None, .. } => t("tool.hint.follow_profile"),
            State::Follow { .. } => t("tool.hint.follow_path"),
            State::Roof { .. }
            | State::Opening { .. }
            | State::Facade { .. }
            | State::Component { .. }
            | State::Boolean { .. } => "",
        };
        s.into()
    }

    /// Whether a copying toggle means anything to this tool, so C can mean
    /// Circle everywhere else.
    pub fn can_copy(&self) -> bool {
        matches!(
            self.state,
            State::Move { .. }
                | State::Rotate { .. }
                | State::PushPull { .. }
                | State::Mirror { .. }
        )
    }

    pub fn paint(aperture: impl Into<Aperture>) -> Self {
        Self::with(State::Paint { hover: Vec::new() }, aperture)
    }

    pub fn eraser(aperture: impl Into<Aperture>) -> Self {
        Self::with(State::Erase { hover: Vec::new() }, aperture)
    }

    /// Whether the next move copies.
    pub fn copying(&self) -> bool {
        matches!(
            self.state,
            State::Move { copy: true, .. }
                | State::Rotate { copy: true, .. }
                | State::Mirror { copy: true, .. }
        )
    }

    /// Whether a copy was just made that a typed count can repeat.
    pub fn takes_array(&self) -> bool {
        matches!(
            self.state,
            State::Move { last: Some(_), .. } | State::Rotate { last: Some(_), .. }
        )
    }

    /// Whether Enter means something with nothing typed: Mirror then takes the
    /// middle of what it holds.
    pub fn takes_enter(&self) -> bool {
        matches!(self.state, State::Mirror { held: Some(_), .. })
    }

    /// Whether Push/Pull leaves the solid and makes a new one.
    pub fn keeping(&self) -> bool {
        matches!(self.state, State::PushPull { keep: true, .. })
    }

    /// What Push/Pull holds and how far it is pulled, also while that is too
    /// little for a click to apply.
    pub fn pull(&self) -> Option<Pull> {
        let State::PushPull {
            armed: Some(a),
            also,
            keep,
            ..
        } = &self.state
        else {
            return None;
        };
        Some(Pull {
            targets: std::iter::once(a).chain(also).map(|a| a.target).collect(),
            distance: a.distance,
            keep: *keep,
        })
    }

    /// Whether `other` is the same tool, whatever state each is in.
    pub fn same_kind(&self, other: &Tool) -> bool {
        match (&self.state, &other.state) {
            (State::Round { kind: a, .. }, State::Round { kind: b, .. }) => a == b,
            (State::Opening { spec: a, .. }, State::Opening { spec: b, .. }) => a.kind == b.kind,
            (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
        }
    }

    pub fn set_aperture(&mut self, aperture: impl Into<Aperture>) {
        self.aperture = aperture.into();
    }

    pub fn preview(&self) -> &Preview {
        &self.preview
    }

    /// What Select has picked.
    pub fn selected(&self) -> Option<Target> {
        match &self.state {
            State::Select { selected, .. } => *selected,
            _ => None,
        }
    }

    /// True while a gesture is under way, so Esc means "cancel it".
    pub fn busy(&self) -> bool {
        match &self.state {
            State::CloudMove { moving, .. } => moving.is_some(),
            State::CloudSlice { first, holding, .. } => first.is_some() || holding.is_some(),
            State::Section {
                holding,
                again,
                shown,
                ..
            } => holding.is_some() || (shown.is_some() && !again),
            State::Select {
                selected,
                nodes,
                opening,
                ..
            } => selected.is_some() || !nodes.is_empty() || opening.is_some(),
            State::Line { chain } => chain.is_some(),
            State::Rectangle { first, .. } => first.is_some(),
            State::PushPull { armed, .. } => armed.is_some(),
            State::Move { moving, .. } => moving.is_some(),
            State::Rotate { turning, .. } => turning.is_some(),
            State::Scale { scaling, .. } => scaling.is_some(),
            State::Mirror { held, keep, .. } => held.is_some() && !keep,
            State::Erase { .. }
            | State::Paint { .. }
            | State::Opening { .. }
            | State::Facade { .. }
            | State::Component { .. } => false,
            State::Round { center, .. } => center.is_some(),
            State::Arc { start, .. } => start.is_some(),
            State::Offset { armed, .. } => armed.is_some(),
            State::Tape { from, .. } => from.is_some(),
            State::Protractor { from, .. } => from.is_some(),
            State::Follow { profile, .. } => profile.is_some(),
            State::Roof { armed, .. } => armed.is_some(),
            State::Boolean { first, .. } => first.is_some(),
        }
    }

    pub fn set_unit(&mut self, unit: Unit) {
        self.unit = unit;
    }

    pub fn set_paint(&mut self, paint: Option<Paint>) {
        self.paint = paint;
    }

    /// Back to the start of the tool, dropping stale ids after undo or redo.
    pub fn reset(&mut self) {
        let aperture = self.aperture;
        let unit = self.unit;
        let paint = self.paint.take();
        *self = match self.state {
            State::CloudMove { .. } => Self::cloud_move(aperture),
            State::CloudSlice { .. } => Self::cloud_slice(aperture),
            State::Section { .. } => Self::section(aperture),
            State::Select { .. } => Self::select(aperture),
            State::Line { .. } => Self::line(aperture),
            State::Rectangle { .. } => Self::rectangle(aperture),
            State::PushPull { .. } => Self::push_pull(aperture),
            State::Move { .. } => Self::move_tool(aperture),
            State::Rotate { .. } => Self::rotate(aperture),
            State::Scale { .. } => Self::scale(aperture),
            State::Mirror { .. } => Self::mirror(aperture),
            State::Erase { .. } => Self::eraser(aperture),
            State::Round {
                kind: SketchCurveKind::Polygon,
                ..
            } => Self::polygon(aperture),
            State::Round { .. } => Self::circle(aperture),
            State::Arc { .. } => Self::arc(aperture),
            State::Offset { .. } => Self::offset(aperture),
            State::Tape { .. } => Self::tape(aperture),
            State::Paint { .. } => Self::paint(aperture),
            State::Protractor { .. } => Self::protractor(aperture),
            State::Follow { .. } => Self::follow_me(aperture),
            State::Roof { kind, .. } => Self::roof_of(kind, aperture),
            State::Opening { spec, .. } => Self::opening_of(spec, aperture),
            State::Facade {
                spec, all_walls, ..
            } => Self::facade(aperture, spec, all_walls),
            State::Component { part, all, .. } => Self::component(aperture, part, all),
            State::Boolean { op, .. } => Self::boolean_of(op, aperture),
        };
        self.unit = unit;
        self.paint = paint;
    }

    /// The whole things Select has picked: top-level nodes, all in one tile.
    /// Becomes Select holding just `node`, as a click on it would. Nothing happens
    /// when it is out of scope.
    pub fn pick_node(&mut self, scene: &Scene, tile: TileKey, node: NodeId) {
        if !scene.node_in_scope(tile, node) {
            return;
        }
        self.state = State::Select {
            selected: None,
            outline: scene.movable_lines(&Movable::Node { tile, node }),
            nodes: vec![(tile, node)],
            opening: None,
        };
        self.preview.snap = None;
        self.refresh_lines();
    }

    /// Box selection, for Select only: what [`Scene::nodes_in`] finds replaces the
    /// selection, or with `add` joins it. The selection stays in one tile: the one
    /// already picked when adding, else the one with the most found, a tie going
    /// to the smallest key. `true` when nodes in other tiles were left out.
    pub fn pick_box(
        &mut self,
        scene: &Scene,
        volume: &[HalfSpace],
        crossing: bool,
        add: bool,
    ) -> bool {
        let State::Select {
            selected,
            outline,
            nodes,
            opening,
        } = &mut self.state
        else {
            return false;
        };
        let mut found = scene.nodes_in(volume, crossing);
        if !add {
            nodes.clear();
        }
        let tile = nodes.first().map(|n| n.0).or_else(|| {
            // `reversed`: of equals, `max_by_key` takes the last.
            let fullest = found.iter().rev().max_by_key(|(_, n)| n.len());
            fullest.map(|(tile, _)| *tile)
        });
        let held = nodes.len();
        if let Some(tile) = tile {
            for node in found.remove(&tile).unwrap_or_default() {
                if !nodes.contains(&(tile, node)) {
                    nodes.push((tile, node));
                }
            }
        }
        // Adding nothing must not replace the face or region shown.
        if add && nodes.len() == held {
            return !found.is_empty();
        }
        *selected = None;
        *opening = None;
        *outline = lines_of(scene, nodes);
        self.preview.snap = None;
        self.refresh_lines();
        !found.is_empty()
    }

    /// Push/Pull, Move and Mirror take over what Select had picked. Any other tool
    /// ignores it.
    pub fn carry_selection(&mut self, scene: &Scene, from: Option<(TileKey, Vec<NodeId>)>) {
        let Some((tile, nodes)) = from.filter(|(_, nodes)| !nodes.is_empty()) else {
            return;
        };
        match &mut self.state {
            State::Roof { picked, .. } => {
                *picked = (nodes.len() == 1).then(|| (tile, nodes[0]));
            }
            State::PushPull {
                picked,
                picked_lines,
                ..
            } => {
                *picked_lines = picked_outline(scene, tile, &nodes);
                *picked = nodes.into_iter().map(|node| (tile, node)).collect();
            }
            State::Move {
                picked,
                picked_lines,
                ..
            } => {
                *picked_lines = picked_outline(scene, tile, &nodes);
                *picked = Some((tile, nodes));
            }
            State::Mirror { held, keep, .. } => {
                *held = Mirroring::of(scene, Selection::Nodes(tile, nodes));
                *keep = held.is_some();
            }
            _ => return,
        }
        self.refresh_lines();
    }

    /// The window or door Select has picked.
    pub fn selected_opening(&self) -> Option<OpeningRef> {
        match &self.state {
            State::Select { opening, .. } => *opening,
            _ => None,
        }
    }

    /// Shows the plane that is there already when the Section tool is picked up,
    /// seen from `eye`.
    pub fn show_section(&mut self, scene: &mut Scene, seen_from: Option<Point3>) {
        let aperture = self.aperture;
        let State::Section {
            shown, lines, eye, ..
        } = &mut self.state
        else {
            return;
        };
        *eye = seen_from;
        *shown = scene.project().section().filter(|s| s.active);
        *lines = shown.map_or_else(Vec::new, |s| plane_lines(scene, s, aperture, seen_from));
        self.refresh_lines();
    }

    /// [`Tool::carry_selection`] for a window or door: Move takes it over.
    pub fn carry_opening(&mut self, scene: &Scene, from: Option<OpeningRef>) {
        let Some(o) = from.and_then(|o| scene.opening_now(&o)) else {
            return;
        };
        if let State::Move {
            opening,
            picked_lines,
            ..
        } = &mut self.state
        {
            *opening = Some(o);
            *picked_lines = scene.opening_lines(&o);
            self.refresh_lines();
        }
    }

    /// Lets go of a window or door that an edit or an undo has made stale.
    fn drop_stale(&mut self, scene: &Scene) {
        let stale = |o: &OpeningRef| scene.opening_now(o).is_none();
        match &mut self.state {
            State::Select {
                opening, outline, ..
            } if opening.as_ref().is_some_and(stale) => {
                *opening = None;
                outline.clear();
            }
            State::Move {
                moving,
                opening,
                picked_lines,
                ..
            } => {
                if moving
                    .as_ref()
                    .is_some_and(|m| matches!(&m.what, Grab::Opening(o) if stale(o)))
                {
                    *moving = None;
                }
                if opening.as_ref().is_some_and(stale) {
                    *opening = None;
                    picked_lines.clear();
                }
            }
            _ => {}
        }
    }

    pub fn picked_nodes(&self) -> Option<(TileKey, Vec<NodeId>)> {
        let State::Select { nodes, .. } = &self.state else {
            return None;
        };
        let tile = nodes.first()?.0;
        Some((tile, nodes.iter().map(|n| n.1).collect()))
    }

    pub fn handle(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let input = match input {
            Input::ClickAdd(ray)
                if !matches!(self.state, State::Select { .. } | State::PushPull { .. }) =>
            {
                Input::Click(ray)
            }
            other => other,
        };
        if input == Input::Cancel {
            if let State::CloudSlice {
                holding: Some((_, before)),
                ..
            } = self.state
            {
                scene.clouds.slice = Some(before);
            }
            if let State::CloudMove {
                moving: Some(m), ..
            } = &self.state
            {
                scene.clouds.set_offset(m.id, m.from);
                scene.clouds.moving = None;
            }
            if let State::Section {
                holding,
                again,
                shown,
                lines,
                eye,
            } = &mut self.state
            {
                // Put a slid plane back; else let go of the placed one.
                match holding.take() {
                    Some(before) => {
                        scene.set_section(Some(before))?;
                        *shown = Some(before);
                        *lines = plane_lines(scene, before, self.aperture, *eye);
                    }
                    None => {
                        *again = true;
                        lines.clear();
                    }
                }
                self.preview.snap = None;
                self.refresh_lines();
                return Ok(());
            }
            self.reset();
            return Ok(());
        }
        self.drop_stale(scene);
        let hovering = matches!(input, Input::Hover(_));
        let done = match &self.state {
            State::CloudMove { .. } => self.handle_cloud_move(scene, input),
            State::CloudSlice { .. } => self.handle_cloud_slice(scene, input),
            State::Section { .. } => self.handle_section(scene, input),
            State::Select { .. } => self.handle_select(scene, input),
            State::Line { .. } => self.handle_line(scene, input),
            State::Rectangle { .. } => self.handle_rectangle(scene, input),
            State::PushPull { .. } => self.handle_push_pull(scene, input),
            State::Move { .. } => self.handle_move(scene, input),
            State::Rotate { .. } => self.handle_rotate(scene, input),
            State::Scale { .. } => self.handle_scale(scene, input),
            State::Mirror { .. } => self.handle_mirror(scene, input),
            State::Erase { .. } => self.handle_erase(scene, input),
            State::Paint { .. } => self.handle_paint(scene, input),
            State::Round { .. } => self.handle_round(scene, input),
            State::Arc { .. } => self.handle_arc(scene, input),
            State::Offset { .. } => self.handle_offset(scene, input),
            State::Tape { .. } => self.handle_tape(scene, input),
            State::Protractor { .. } => self.handle_protractor(scene, input),
            State::Follow { .. } => self.handle_follow(scene, input),
            State::Roof { .. } => self.handle_roof(scene, input),
            State::Opening { .. } => self.handle_opening(scene, input),
            State::Facade { .. } => self.handle_facade(scene, input),
            State::Component { .. } => self.handle_component(scene, input),
            State::Boolean { .. } => self.handle_boolean(scene, input),
        };
        if done.is_ok() && !hovering {
            // A click or typed value ends what the marker described.
            self.preview.snap = None;
        }
        // Also after a refusal: the gesture may have let go of what it held.
        self.refresh_lines();
        done
    }

    fn handle_select(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let (ray, adding) = match input {
            Input::Hover(ray) => {
                self.preview.snap = scene.snap(&pick_query(ray, aperture));
                return Ok(());
            }
            Input::Click(ray) => (ray, false),
            Input::ClickAdd(ray) => (ray, true),
            _ => return Ok(()),
        };
        let hit = scene.snap(&pick_query(ray, aperture));
        let picked = hit.and_then(|h| match (h.snap.source, h.snap.sketch_region_source) {
            (Some(source), _) => Some(Target::Solid {
                tile: h.tile,
                source,
            }),
            (None, Some((sketch, region))) => Some(Target::Region {
                tile: h.tile,
                sketch,
                region,
            }),
            _ => None,
        });
        let node = hit
            .and_then(|h| scene.movable_at(&h))
            .and_then(|m| match m {
                Movable::Node { tile, node } => Some((tile, node)),
                Movable::Island { .. } => None,
            });
        // The back face of a window or door takes it instead of the solid.
        let back = (!adding)
            .then(|| scene.openable_face(&ray))
            .flatten()
            .and_then(|f| scene.opening_at(&f))
            .and_then(|o| scene.opening_now(&o));
        let State::Select {
            selected,
            outline,
            nodes,
            opening,
        } = &mut self.state
        else {
            unreachable!("dispatched on state")
        };
        // Shift on nothing adds nothing.
        if adding && picked.is_none() && opening.is_some() {
            return Ok(());
        }
        *opening = back;
        if let Some(o) = back {
            nodes.clear();
            *selected = None;
            *outline = scene.opening_lines(&o);
            return Ok(());
        }
        // Hew groups within one document, so Shift cannot reach into another tile.
        if adding && node.is_some_and(|n| nodes.first().is_some_and(|f| f.0 != n.0)) {
            return Err(EditError::Unsupported("error.pick_one_tile"));
        }
        if !adding {
            nodes.clear();
        }
        if let Some(n) = node {
            // Shift on what is picked takes it back.
            if let Some(at) = nodes.iter().position(|x| *x == n) {
                nodes.remove(at);
            } else {
                nodes.push(n);
            }
        }
        // A plain click shows the face or edge under it. With Shift, or with several
        // picked, the outline is what is held: what Shift took back must not stay lit.
        *selected = if adding && nodes.is_empty() {
            None
        } else {
            picked
        };
        *outline = if adding || nodes.len() > 1 {
            lines_of(scene, nodes)
        } else {
            picked.map_or_else(Vec::new, |t| scene.outline(t))
        };
        Ok(())
    }

    fn handle_line(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let State::Line { chain } = &mut self.state else {
            unreachable!("dispatched on state")
        };
        match input {
            Input::Hover(ray) => match chain {
                Some(c) => {
                    Self::follow_cursor(scene, c, ray);
                    let next = c.target(scene, ray, aperture);
                    c.cursor = next.map(|n| c.ahead(n.0));
                    self.preview.snap = next.and_then(|n| n.1);
                }
                None => self.preview.snap = start_snap(scene, ray, aperture),
            },
            Input::Click(ray) => match chain {
                None => {
                    if let Some((anchor, plane, tile)) = first_point(scene, ray, aperture) {
                        *chain = Some(Chain {
                            anchor,
                            plane,
                            tile,
                            cursor: None,
                            ray: None,
                            lock: None,
                            open: true,
                            reference: None,
                        });
                    }
                }
                Some(c) => {
                    Self::follow_cursor(scene, c, ray);
                    if let Some((end, _)) = c.target(scene, ray, aperture)
                        && Self::add_segment(scene, c, c.ahead(end))?
                    {
                        *chain = None;
                    }
                }
            },
            Input::Typed(text) => {
                let Some(c) = chain else {
                    return Err(needs("error.click_start_first"));
                };
                let len = match vcb::parse_in(&text, self.unit) {
                    Some(Vcb::One(len)) => len,
                    Some(Vcb::Angle(degrees)) => return c.aim(degrees),
                    _ => return Err(needs("error.line_needs_length")),
                };
                let dir = match c.lock {
                    Some(Lock::Angle { dir, .. }) => dir,
                    _ => {
                        let cursor = c.cursor.ok_or(needs("error.aim_first"))?;
                        (cursor - c.anchor)
                            .normalized()
                            .map_err(|_| needs("error.aim_first"))?
                    }
                };
                let end = on_plane(c.anchor + dir * len, &c.next_plane());
                if Self::add_segment(scene, c, end)? {
                    *chain = None;
                }
            }
            Input::LockAxis(axis) => {
                let Some(c) = chain else { return Ok(()) };
                c.lock = if c.lock == Some(Lock::Axis(axis)) {
                    None
                } else {
                    Some(Lock::Axis(axis))
                };
                // It was computed without this lock: a typed length must not use it.
                c.cursor = None;
            }
            Input::LockNormal => {
                let Some(c) = chain else { return Ok(()) };
                c.lock = if matches!(c.lock, Some(Lock::Normal(_))) {
                    None
                } else {
                    Some(Lock::Normal(c.plane.normal()))
                };
                c.cursor = None;
            }
            Input::ClickAdd(_) | Input::Cancel | Input::ToggleCopy => {}
        }
        Ok(())
    }

    /// Notes where the pointer is. Before the first segment, and with nothing
    /// locked, the plane also follows it.
    fn follow_cursor(scene: &mut Scene, c: &mut Chain, ray: PickRay) {
        c.ray = Some(ray);
        if c.open
            && c.lock.is_none()
            && let Some(p) = plane_under(scene, &ray, c.anchor)
        {
            c.plane = p;
        }
    }

    /// Adds one segment; `true` when it closed a loop, which ends the chain.
    fn add_segment(scene: &mut Scene, c: &mut Chain, end: Point3) -> Result<bool, EditError> {
        if (end - c.anchor).length() < MIN_LEN {
            return Ok(false);
        }
        let plane = c.next_plane();
        let drawn = scene.draw(Some(c.tile), plane, &[(c.anchor, end)])?;
        c.plane = plane;
        c.open = false;
        c.reference = (end - c.anchor).normalized().ok();
        c.anchor = end;
        c.cursor = None;
        c.ray = None;
        c.lock = None;
        Ok(drawn.closed)
    }

    fn handle_rectangle(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let State::Rectangle { first, cursor } = &mut self.state else {
            unreachable!("dispatched on state")
        };
        match input {
            Input::Hover(ray) => match first {
                Some((a, plane, _)) => {
                    if let Some(p) = plane_under(scene, &ray, *a) {
                        *plane = p;
                    }
                    let next = next_point(scene, ray, None, plane, None, aperture);
                    *cursor = next.map(|n| n.0);
                    self.preview.snap = next.and_then(|n| n.1);
                }
                None => self.preview.snap = start_snap(scene, ray, aperture),
            },
            Input::Click(ray) => match first {
                None => {
                    *first = first_point(scene, ray, aperture);
                }
                Some((a, plane, tile)) => {
                    if let Some(p) = plane_under(scene, &ray, *a) {
                        *plane = p;
                    }
                    if let Some((b, _)) = next_point(scene, ray, None, plane, None, aperture) {
                        let (w, d) = spans(*a, b, plane);
                        if Self::draw_rectangle(scene, *a, plane, *tile, w, d)? {
                            *first = None;
                            *cursor = None;
                        }
                    }
                }
            },
            Input::Typed(text) => {
                let Some((a, plane, tile)) = first else {
                    return Err(needs("error.click_corner_first"));
                };
                let Some(Vcb::Two(w, d)) = vcb::parse_in(&text, self.unit) else {
                    return Err(needs("error.rect_needs_sizes"));
                };
                // Typed sizes go toward the cursor's quadrant, as in the preview.
                let (cw, cd) = cursor.map_or((1.0, 1.0), |b| spans(*a, b, plane));
                // `<` rather than signum: -0.0 has a negative sign.
                let side = |v: f64| if v < 0.0 { -1.0 } else { 1.0 };
                let (w, d) = (w * side(cw), d * side(cd));
                if Self::draw_rectangle(scene, *a, plane, *tile, w, d)? {
                    *first = None;
                    *cursor = None;
                }
            }
            Input::ClickAdd(_)
            | Input::LockAxis(_)
            | Input::LockNormal
            | Input::Cancel
            | Input::ToggleCopy => {}
        }
        Ok(())
    }

    /// `false` when the rectangle has no area, which is not an error: the
    /// gesture simply stays open.
    fn draw_rectangle(
        scene: &mut Scene,
        a: Point3,
        plane: &Plane,
        tile: TileKey,
        w: f64,
        d: f64,
    ) -> Result<bool, EditError> {
        if w.abs() < MIN_LEN || d.abs() < MIN_LEN {
            return Ok(false);
        }
        scene.draw(Some(tile), *plane, &ring(&rectangle(a, plane, w, d)))?;
        Ok(true)
    }

    fn handle_rotate(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let State::Rotate {
            turning,
            hover,
            copy,
            last,
        } = &mut self.state
        else {
            unreachable!("dispatched on state")
        };
        let mut finish = |scene: &mut Scene, t: &Turning, angle: f64, copy: bool| {
            let spin = rotation_about(t.center, t.axis, angle)?;
            if copy {
                scene.copy(&t.what, &spin, NonZeroU32::MIN)?;
                *last = Some((t.what.clone(), t.center, t.axis, angle));
            } else {
                scene.transform(&t.what, &spin)?;
            }
            Ok::<(), EditError>(())
        };
        match input {
            Input::Hover(ray) => match turning {
                Some(t) => {
                    if let Some(r) = t.reference
                        && let Some(v) = direction_in_plane(&ray, t.center, t.axis)
                    {
                        t.angle = detent(t.axis.dot(r.cross(v)).atan2(r.dot(v)));
                    }
                }
                None => {
                    let hit = scene.snap(&query(ray, aperture));
                    self.preview.snap = hit;
                    *hover = hit
                        .and_then(|h| scene.movable_at(&h))
                        .map_or_else(Vec::new, |m| scene.movable_lines(&m));
                }
            },
            Input::Click(ray) => match turning {
                None => {
                    if let Some(hit) = scene.snap(&query(ray, aperture))
                        && let Some(what) = scene.movable_at(&hit)
                    {
                        *turning = Some(Turning {
                            lines: scene.movable_lines(&what),
                            what,
                            center: hit.snap.position,
                            axis: Vec3::new(0.0, 0.0, 1.0),
                            reference: None,
                            angle: 0.0,
                        });
                        *last = None;
                        hover.clear();
                    }
                }
                Some(t) if t.reference.is_none() => {
                    t.reference = direction_in_plane(&ray, t.center, t.axis);
                }
                Some(t) => {
                    if let (Some(r), Some(v)) =
                        (t.reference, direction_in_plane(&ray, t.center, t.axis))
                    {
                        t.angle = detent(t.axis.dot(r.cross(v)).atan2(r.dot(v)));
                    }
                    if t.angle.abs() > 1e-9 {
                        let snapshot = t.clone();
                        finish(scene, &snapshot, snapshot.angle, *copy)?;
                        *turning = None;
                        *copy = false;
                    }
                }
            },
            Input::Typed(text) => match (&*turning, vcb::parse(&text)) {
                (Some(t), Some(Vcb::One(degrees) | Vcb::Angle(degrees))) => {
                    if degrees.abs() < 1e-6 {
                        return Err(needs("error.zero_angle"));
                    }
                    let snapshot = t.clone();
                    finish(scene, &snapshot, degrees.to_radians(), *copy)?;
                    *turning = None;
                    *copy = false;
                }
                (None, Some(v @ (Vcb::Copies(_) | Vcb::Divide(_)))) => {
                    let (what, center, axis, angle) =
                        last.as_ref().ok_or(needs("error.copy_first"))?;
                    let (n, part) = typed_array(v).expect("matched above");
                    let step = rotation_about(*center, *axis, angle * part)?;
                    scene.respace_copy(what, &step, n)?;
                }
                _ => {
                    return Err(needs("error.rotate_needs_angle"));
                }
            },
            Input::LockAxis(axis) => {
                if let Some(t) = turning {
                    t.axis = axis.unit();
                    t.reference = None;
                    t.angle = 0.0;
                }
            }
            Input::ToggleCopy => *copy = !*copy,
            Input::ClickAdd(_) | Input::LockNormal | Input::Cancel => {}
        }
        Ok(())
    }

    fn handle_scale(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let State::Scale { scaling, hover } = &mut self.state else {
            unreachable!("dispatched on state")
        };
        match input {
            Input::Hover(ray) => match scaling {
                Some(s) => {
                    if let Some(p) = ray_on_plane(&ray, &s.plane) {
                        s.factor = ((p - s.center).length() / s.grip).max(MIN_SCALE);
                    }
                }
                None => {
                    let hit = scene.snap(&query(ray, aperture));
                    self.preview.snap = hit;
                    *hover = hit
                        .and_then(|h| scene.movable_at(&h))
                        .map_or_else(Vec::new, |m| scene.movable_lines(&m));
                }
            },
            Input::Click(ray) => match scaling {
                None => {
                    if let Some(hit) = scene.snap(&query(ray, aperture))
                        && let Some(what) = scene.movable_at(&hit)
                        && let Some(center) = scene.movable_center(&what)
                        && let Some(plane) = scale_plane(&ray, center)
                    {
                        let p = ray_on_plane(&ray, &plane).unwrap_or(hit.snap.position);
                        let grip = (p - center).length();
                        if grip > MIN_LEN {
                            *scaling = Some(Scaling {
                                lines: scene.movable_lines(&what),
                                what,
                                center,
                                plane,
                                grip,
                                factor: 1.0,
                            });
                            hover.clear();
                        }
                    }
                }
                Some(s) => {
                    if let Some(p) = ray_on_plane(&ray, &s.plane) {
                        s.factor = ((p - s.center).length() / s.grip).max(MIN_SCALE);
                    }
                    if (s.factor - 1.0).abs() > 1e-6 {
                        scene.transform(&s.what, &scaling_about(s.center, s.factor))?;
                        *scaling = None;
                    }
                }
            },
            Input::Typed(text) => {
                let Some(s) = scaling else {
                    return Err(needs("error.click_object_first"));
                };
                let Some(Vcb::One(factor)) = vcb::parse(&text) else {
                    return Err(needs("error.scale_needs_factor"));
                };
                if factor < MIN_SCALE {
                    return Err(needs("error.scale_positive"));
                }
                if (factor - 1.0).abs() < 1e-6 {
                    return Err(needs("error.scale_one"));
                }
                scene.transform(&s.what, &scaling_about(s.center, factor))?;
                *scaling = None;
            }
            Input::ClickAdd(_)
            | Input::LockAxis(_)
            | Input::LockNormal
            | Input::ToggleCopy
            | Input::Cancel => {}
        }
        Ok(())
    }

    fn handle_mirror(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let State::Mirror {
            held,
            keep,
            hover,
            at,
            axis,
            copy,
        } = &mut self.state
        else {
            unreachable!("dispatched on state")
        };
        // The snapped point, else the ground.
        let point = |hit: Option<&Hit>, ray: &PickRay| {
            hit.map(|h| h.snap.position).or_else(|| {
                let up = Vec3::new(0.0, 0.0, 1.0);
                let ground = Plane::from_point_normal(Point3::ORIGIN, up).ok()?;
                ray_on_plane(ray, &ground)
            })
        };
        let plane_at = match input {
            Input::Hover(ray) => {
                let hit = scene.snap(&query(ray, aperture));
                self.preview.snap = hit;
                if held.is_some() {
                    *at = point(hit.as_ref(), &ray);
                } else {
                    *hover = hit
                        .and_then(|h| scene.movable_at(&h))
                        .map_or_else(Vec::new, |m| scene.movable_lines(&m));
                }
                None
            }
            Input::Click(ray) => {
                let hit = scene.snap(&query(ray, aperture));
                if held.is_some() {
                    point(hit.as_ref(), &ray)
                } else {
                    *held = hit
                        .and_then(|h| scene.movable_at(&h))
                        .and_then(|m| Mirroring::of(scene, Selection::One(m)));
                    if held.is_some() {
                        hover.clear();
                        *at = None;
                    }
                    None
                }
            }
            // Enter, with nothing typed.
            Input::Typed(text) if text.is_empty() => held.as_ref().map(Mirroring::center),
            Input::Typed(_) => {
                return Err(needs(if held.is_some() {
                    "error.mirror_no_value"
                } else {
                    "error.click_object_first"
                }));
            }
            Input::LockAxis(to) => {
                *axis = to;
                None
            }
            Input::ToggleCopy => {
                *copy = !*copy;
                None
            }
            Input::ClickAdd(_) | Input::LockNormal | Input::Cancel => None,
        };
        if let (Some(m), Some(p)) = (held.as_ref(), plane_at) {
            scene.mirror(&m.what, p, *axis, *copy)?;
            *held = if *keep {
                Mirroring::of(scene, m.what.clone())
            } else {
                None
            };
            *at = None;
            *copy = false;
        }
        Ok(())
    }

    fn handle_round(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let State::Round {
            kind,
            sides,
            center,
            cursor,
        } = &mut self.state
        else {
            unreachable!("dispatched on state")
        };
        let lowest = if *kind == SketchCurveKind::Circle {
            kernel::MIN_CIRCLE_SEGMENTS as u32
        } else {
            3
        };
        let mut radius = None;
        match input {
            Input::Hover(ray) => match center {
                Some((c, plane, _)) => {
                    let next = next_point(scene, ray, Some(*c), plane, None, aperture);
                    *cursor = next.map(|n| n.0);
                    self.preview.snap = next.and_then(|n| n.1);
                }
                None => self.preview.snap = start_snap(scene, ray, aperture),
            },
            Input::Click(ray) => match center {
                None => *center = first_point(scene, ray, aperture),
                Some((c, plane, _)) => {
                    if let Some((p, _)) = next_point(scene, ray, Some(*c), plane, None, aperture) {
                        *cursor = Some(p);
                        radius = Some((p - *c).length());
                    }
                }
            },
            Input::Typed(text) => match vcb::parse_in(&text, self.unit) {
                Some(Vcb::Sides(n)) => {
                    if !(lowest..=kernel::MAX_CIRCLE_SEGMENTS as u32).contains(&n) {
                        return Err(needs("error.sides_out_of_range"));
                    }
                    *sides = n;
                }
                Some(Vcb::One(r)) if center.is_some() && r > 0.0 => radius = Some(r),
                _ => {
                    return Err(needs("error.round_needs"));
                }
            },
            Input::ClickAdd(_)
            | Input::LockAxis(_)
            | Input::LockNormal
            | Input::Cancel
            | Input::ToggleCopy => {}
        }
        if let (Some(r), Some((c, plane, tile))) = (radius, *center)
            && r >= MIN_LEN
        {
            let points = round_points(c, &plane, r, *sides, *cursor);
            scene.draw_curve(tile, plane, &points, true, c, *kind)?;
            *center = None;
            *cursor = None;
        }
        Ok(())
    }

    fn handle_arc(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let State::Arc { start, end, cursor } = &mut self.state else {
            unreachable!("dispatched on state")
        };
        let bulge = |a: Point3, b: Point3, plane: &Plane, p: Point3| {
            let side = plane.normal().cross(b - a).normalized().ok()?;
            Some((p - (a + (b - a) * 0.5)).dot(side))
        };
        let mut sagitta = None;
        match input {
            Input::Hover(ray) => match start {
                Some((a, plane, _)) => {
                    let anchor = if end.is_some() { None } else { Some(*a) };
                    let next = next_point(scene, ray, anchor, plane, None, aperture);
                    *cursor = next.map(|n| n.0);
                    self.preview.snap = next.and_then(|n| n.1);
                }
                None => self.preview.snap = start_snap(scene, ray, aperture),
            },
            Input::Click(ray) => match (&*start, *end) {
                (None, _) => *start = first_point(scene, ray, aperture),
                (Some((a, plane, _)), None) => {
                    if let Some((p, _)) = next_point(scene, ray, Some(*a), plane, None, aperture)
                        && (p - *a).length() >= MIN_LEN
                    {
                        *end = Some(p);
                    }
                }
                (Some((a, plane, _)), Some(b)) => {
                    if let Some((p, _)) = next_point(scene, ray, None, plane, None, aperture) {
                        sagitta = bulge(*a, b, plane, p);
                    }
                }
            },
            Input::Typed(text) => {
                let (Some((a, plane, _)), Some(b)) = (&*start, *end) else {
                    return Err(needs("error.click_arc_ends"));
                };
                let Some(Vcb::One(s)) = vcb::parse_in(&text, self.unit) else {
                    return Err(needs("error.arc_needs_height"));
                };
                // Typed heights go to the cursor's side, as in the preview.
                let side = cursor
                    .and_then(|p| bulge(*a, b, plane, p))
                    .filter(|v| *v < 0.0)
                    .map_or(1.0, |_| -1.0);
                sagitta = Some(s * side);
            }
            Input::ClickAdd(_)
            | Input::LockAxis(_)
            | Input::LockNormal
            | Input::Cancel
            | Input::ToggleCopy => {}
        }
        if let (Some(s), Some((a, plane, tile)), Some(b)) = (sagitta, *start, *end)
            && let Some((points, center)) = arc_points(a, b, s, &plane)
        {
            scene.draw_curve(tile, plane, &points, false, center, SketchCurveKind::Circle)?;
            *start = None;
            *end = None;
            *cursor = None;
        }
        Ok(())
    }

    fn handle_offset(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let State::Offset {
            armed,
            cursor,
            hover,
        } = &mut self.state
        else {
            unreachable!("dispatched on state")
        };
        // Signed distance towards the cursor: outward when it is outside.
        let toward = |a: &Armed, p: Point3| {
            let plane = Plane::from_point_normal(a.anchor, a.normal).ok()?;
            let d = ring_distance(p, &a.outline);
            Some(if inside_ring(p, &a.outline, &plane) {
                -d
            } else {
                d
            })
        };
        let mut distance = None;
        match input {
            Input::Hover(ray) => match armed {
                Some(a) => {
                    let plane = Plane::from_point_normal(a.anchor, a.normal).ok();
                    *cursor = plane.and_then(|pl| ray_on_plane(&ray, &pl));
                }
                None => {
                    self.preview.snap = scene.snap(&query(ray, aperture));
                    *hover = Self::arm(scene, ray, self.aperture.mode)
                        .map_or_else(Vec::new, |a| ring(&a.outline));
                }
            },
            Input::Click(ray) => match armed {
                None => {
                    *armed = Self::arm(scene, ray, self.aperture.mode);
                    hover.clear();
                }
                Some(a) => {
                    let plane = Plane::from_point_normal(a.anchor, a.normal).ok();
                    let p = plane.and_then(|pl| ray_on_plane(&ray, &pl));
                    distance = p.and_then(|p| toward(a, p));
                }
            },
            Input::Typed(text) => {
                let Some(a) = armed else {
                    return Err(needs("error.click_region_first"));
                };
                let Some(Vcb::One(d)) = vcb::parse_in(&text, self.unit) else {
                    return Err(needs("error.offset_needs_distance"));
                };
                // A plain number goes the way the cursor is; a sign flips that.
                let side = cursor
                    .and_then(|p| toward(a, p))
                    .filter(|v| *v < 0.0)
                    .map_or(1.0, |_| -1.0);
                distance = Some(d * side);
            }
            Input::ClickAdd(_)
            | Input::LockAxis(_)
            | Input::LockNormal
            | Input::Cancel
            | Input::ToggleCopy => {}
        }
        if let (Some(d), Some(a)) = (distance, armed.as_ref())
            && d.abs() >= MIN_LEN
        {
            let tile = match a.target {
                Target::Solid { tile, .. } | Target::Region { tile, .. } => tile,
            };
            let plane = Plane::from_point_normal(a.anchor, a.normal)
                .map_err(|_| needs("error.bad_plane"))?;
            scene.offset(tile, plane, a.anchor, d)?;
            *armed = None;
            *cursor = None;
        }
        Ok(())
    }

    fn handle_protractor(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let State::Protractor {
            from,
            cursor,
            clockwise,
        } = &mut self.state
        else {
            unreachable!("dispatched on state")
        };
        // A direction point: what the cursor snaps to, or else where it meets the
        // plane, on the plane. Lying on some face is no snap here: that face need
        // not be in the plane. A free cursor also sticks to every 15 degrees; the
        // flag tells its side before that.
        let point = |scene: &mut Scene, ray: PickRay, m: &Measuring| {
            // No axis inference from the center: the axis square to the plane
            // would project onto the center itself.
            let hit = scene
                .snap(&query(ray, aperture))
                .filter(|h| h.snap.kind != SnapKind::OnFace);
            let p = Plane::from_point_normal(m.center, m.normal)
                .ok()
                .and_then(|plane| {
                    let p = hit
                        .map(|h| h.snap.position)
                        .or_else(|| ray_on_plane(&ray, &plane))?;
                    Some(on_plane(p, &plane))
                });
            let clockwise = p
                .zip(m.start)
                .is_some_and(|(p, s)| m.normal.dot(s.cross(p - m.center)) < -ON_PLANE);
            let p = p.map(|p| match m.start {
                Some(s) if hit.is_none() => {
                    let turn = m.turned(s, detent(m.angle_to(s, p)));
                    m.center + turn * (p - m.center).length()
                }
                _ => p,
            });
            (p, hit, clockwise)
        };
        let mut guide = None;
        match input {
            Input::Hover(ray) => match from {
                Some(m) => {
                    let (p, hit, side) = point(scene, ray, m);
                    *clockwise = side;
                    // At the center there is no direction to show.
                    *cursor = p.filter(|p| (*p - m.center).length() >= MIN_LEN);
                    self.preview.snap = hit;
                }
                None => self.preview.snap = scene.snap(&query(ray, aperture)),
            },
            Input::Click(ray) | Input::ClickAdd(ray) => match from {
                Some(m) => {
                    if let Some(p) = point(scene, ray, m).0 {
                        if (p - m.center).length() < MIN_LEN {
                            return Err(needs("error.protractor_at_center"));
                        }
                        match m.start {
                            None => {
                                m.start = (p - m.center).normalized().ok();
                                *cursor = None;
                                *clockwise = false;
                            }
                            Some(s) => guide = Some(m.turned(s, m.angle_to(s, p))),
                        }
                    }
                }
                None => {
                    let hit = scene.snap(&query(ray, aperture));
                    let center = hit
                        .map(|h| h.snap.position)
                        .or_else(|| ray_on_plane(&ray, &ground()));
                    *from = center.map(|center| Measuring {
                        center,
                        normal: plane_under(scene, &ray, center)
                            .map_or_else(|| Vec3::new(0.0, 0.0, 1.0), |p| p.normal()),
                        start: None,
                    });
                }
            },
            Input::Typed(text) => {
                let Some((m, s)) = from.and_then(|m| Some((m, m.start?))) else {
                    return Err(needs("error.protractor_click_start"));
                };
                let degrees = match vcb::parse(&text) {
                    Some(Vcb::Angle(d) | Vcb::Slope(d)) => d,
                    // A length is no angle, though it parses to a number.
                    Some(Vcb::One(d)) if !text.contains(char::is_alphabetic) => d,
                    _ => return Err(needs("error.protractor_needs_angle")),
                };
                // Toward the cursor's side; counterclockwise when it is in line.
                let side = if *clockwise { -1.0 } else { 1.0 };
                guide = Some(m.turned(s, side * (degrees % 360.0).to_radians()));
            }
            Input::LockAxis(axis) => {
                if let Some(m) = from {
                    m.normal = axis.unit();
                    m.start = None;
                    *cursor = None;
                    *clockwise = false;
                }
            }
            Input::LockNormal | Input::Cancel | Input::ToggleCopy => {}
        }
        if let (Some(dir), Some(m)) = (guide, *from) {
            scene.add_guide_line(m.center, dir)?;
            *from = None;
            *cursor = None;
            *clockwise = false;
        }
        Ok(())
    }

    fn handle_tape(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let State::Tape { from, cursor } = &mut self.state else {
            unreachable!("dispatched on state")
        };
        let point = |scene: &mut Scene, ray: PickRay, a: Point3| {
            let q = SnapQuery {
                anchor: Some(a),
                ..query(ray, aperture)
            };
            let hit = scene.snap(&q);
            let p = hit.map(|h| h.snap.position).or_else(|| {
                let plane = Plane::from_point_normal(a, Vec3::new(0.0, 0.0, 1.0)).ok()?;
                ray_on_plane(&ray, &plane)
            });
            (p, hit)
        };
        let mut to = None;
        match input {
            Input::Hover(ray) => match from {
                Some((a, _)) => {
                    let (p, hit) = point(scene, ray, *a);
                    *cursor = p;
                    self.preview.snap = hit;
                }
                None => self.preview.snap = scene.snap(&query(ray, aperture)),
            },
            Input::Click(ray) => match from {
                Some((a, _)) => to = point(scene, ray, *a).0,
                None => {
                    let hit = scene.snap(&query(ray, aperture));
                    let start = hit
                        .map(|h| h.snap.position)
                        .or_else(|| ray_on_plane(&ray, &ground()));
                    *from = start.map(|p| (p, hit.and_then(|h| scene.edge_direction(&h))));
                }
            },
            Input::Typed(text) => {
                let (Some((a, along)), Some(c)) = (&*from, *cursor) else {
                    return Err(needs("error.tape_click_start"));
                };
                let Some(Vcb::One(len)) = vcb::parse_in(&text, self.unit) else {
                    return Err(needs("error.tape_needs_distance"));
                };
                if len.abs() < MIN_LEN {
                    return Err(needs("error.tape_zero"));
                }
                let dir = tape_span(*a, *along, c)
                    .normalized()
                    .map_err(|_| needs("error.aim_first"))?;
                to = Some(*a + dir * len);
            }
            Input::ClickAdd(_)
            | Input::LockAxis(_)
            | Input::LockNormal
            | Input::Cancel
            | Input::ToggleCopy => {}
        }
        if let (Some(b), Some((a, along))) = (to, *from)
            && (b - a).length() >= MIN_LEN
        {
            match along {
                // From an edge: a parallel line. Measured along that edge it
                // would be the edge's own line, so a point instead.
                Some(u) if (b - a).cross(u).length() > MIN_LEN => scene.add_guide_line(b, u)?,
                _ => scene.add_guide_point(b)?,
            }
            *from = None;
            *cursor = None;
        }
        Ok(())
    }

    fn handle_follow(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let State::Follow { profile, outline } = &mut self.state else {
            unreachable!("dispatched on state")
        };
        match input {
            Input::Hover(ray) => {
                self.preview.snap = scene.snap(&pick_query(ray, aperture));
            }
            Input::Click(ray) => {
                let hit = scene.snap(&pick_query(ray, aperture));
                match *profile {
                    None => {
                        if let Some(armed) = Self::arm(scene, ray, self.aperture.mode) {
                            *profile = Some(armed.target);
                            *outline = scene.outline(armed.target);
                        } else if hit.is_some() {
                            return Err(needs("error.follow_click_profile"));
                        }
                    }
                    Some(target) => {
                        let Some(h) = hit else { return Ok(()) };
                        let Some(path) = h.snap.sketch_source else {
                            return Err(needs("error.follow_click_path"));
                        };
                        let tile = match target {
                            Target::Region { tile, .. } | Target::Solid { tile, .. } => tile,
                        };
                        if h.tile != tile {
                            return Err(needs("error.follow_same_tile"));
                        }
                        match target {
                            Target::Region { sketch, region, .. } => {
                                scene.follow_me(tile, (sketch, region), path)?
                            }
                            Target::Solid { source, .. } => {
                                scene.follow_me_face(tile, source, path)?
                            }
                        }
                        *profile = None;
                        outline.clear();
                    }
                }
            }
            Input::ClickAdd(_)
            | Input::Typed(_)
            | Input::LockAxis(_)
            | Input::LockNormal
            | Input::Cancel
            | Input::ToggleCopy => {}
        }
        Ok(())
    }

    fn handle_roof(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let unit = self.unit;
        let State::Roof {
            kind,
            armed,
            hover,
            picked,
        } = &mut self.state
        else {
            unreachable!("dispatched on state")
        };
        match input {
            Input::Hover(ray) => match armed {
                Some(a) => self.preview.snap = pull_to(scene, ray, aperture, a),
                None => {
                    self.preview.snap = scene.snap(&query(ray, aperture));
                    *hover =
                        Self::roof_pick(scene, ray).map_or_else(Vec::new, |a| ring(&a.outline));
                }
            },
            Input::Click(ray) => match armed {
                None => {
                    if scene
                        .pick_face(&ray)
                        .filter(|f| f.source.instance.is_none())
                        .is_some_and(|f| scene.in_building(f.tile, f.source.object))
                    {
                        return Err(needs("error.roof_in_building"));
                    }
                    if let Some(a) = Self::roof_pick(scene, ray) {
                        if *kind == RoofKind::Flat {
                            Self::commit_roof(scene, &a, *kind, 0.0, 0.0)?;
                            // The solid picked may be gone: pick again.
                            *picked = None;
                        } else {
                            *armed = Some(a);
                        }
                        hover.clear();
                    }
                }
                // The ridge height is how far the cursor stands over the top
                // face, as in Push/Pull's free pull.
                Some(a) => {
                    pull_to(scene, ray, aperture, a);
                    if *kind == RoofKind::Flat || a.distance >= MIN_LEN {
                        Self::commit_roof(scene, a, *kind, a.distance, 0.0)?;
                        *armed = None;
                        *picked = None;
                    }
                }
            },
            Input::Typed(text) => {
                if let Some(k) = roof_kind_named(&text) {
                    *kind = k;
                    return Ok(());
                }
                let Some(a) = armed else {
                    return Err(needs("error.click_face_first"));
                };
                // "ridge" or "ridge;overhang" (a comma is a decimal mark).
                let (h, overhang) = match vcb::parse_in(&text, unit) {
                    Some(Vcb::One(h)) => (h, 0.0),
                    Some(Vcb::Two(h, o)) => (h, o),
                    _ => return Err(needs("error.roof_needs_height")),
                };
                Self::commit_roof(scene, a, *kind, h, overhang)?;
                *armed = None;
                *picked = None;
            }
            Input::ClickAdd(_)
            | Input::LockAxis(_)
            | Input::LockNormal
            | Input::Cancel
            | Input::ToggleCopy => {}
        }
        Ok(())
    }

    /// The top face (normal +Z) of a solid under the ray, ready to be roofed.
    fn roof_pick(scene: &mut Scene, ray: PickRay) -> Option<Armed> {
        let dir = ray.direction.normalized().ok()?;
        let f = scene.editable_face(&ray)?;
        let (plane, outline) = scene.face_shape(f.tile, f.source)?;
        let n = plane.normal();
        if n.z <= 0.0 || n.cross(Vec3::new(0.0, 0.0, 1.0)).length() >= kernel::tol::NORMAL_DIRECTION
        {
            return None;
        }
        Some(Armed {
            target: Target::Solid {
                tile: f.tile,
                source: f.source,
            },
            anchor: ray.origin + dir * f.depth,
            normal: n,
            outline,
            distance: 0.0,
            base: 0.0,
        })
    }

    fn commit_roof(
        scene: &mut Scene,
        top: &Armed,
        kind: RoofKind,
        ridge_h: f64,
        overhang: f64,
    ) -> Result<(), EditError> {
        let Target::Solid { tile, source } = top.target else {
            return Err(needs("error.roof_not_box"));
        };
        // A flat roof has no ridge, whatever the cursor or the typed value says.
        let ridge_h = if kind == RoofKind::Flat { 0.0 } else { ridge_h };
        scene.apply_roof(tile, source.object, kind, ridge_h, overhang)?;
        Ok(())
    }

    fn handle_opening(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let unit = self.unit;
        let State::Opening {
            spec,
            hover,
            reason,
            last,
        } = &mut self.state
        else {
            unreachable!("dispatched on state")
        };
        match input {
            Input::Hover(ray) => {
                hover.clear();
                *reason = None;
                self.preview.snap = None;
                if let Some(aim) = aim_opening(scene, ray, aperture, *spec) {
                    match aim.outline {
                        Ok(corners) => {
                            let c = aim.wall.0.center();
                            *hover = ring(
                                &corners.map(|p| Point3::new(p.x + c[0], p.y + c[1], p.z + c[2])),
                            );
                            self.preview.snap = aim.hit;
                        }
                        Err(e) => *reason = Some(e),
                    }
                }
            }
            Input::Click(ray) => {
                *last = None;
                if let Some(Aim { wall, at, .. }) = aim_opening(scene, ray, aperture, *spec) {
                    let made = scene.add_opening(wall.0, wall.1, wall.2, at, *spec)?;
                    *last = Some(Made {
                        wall,
                        at,
                        made,
                        depth: scene.undo_depth(),
                    });
                    hover.clear();
                    *reason = None;
                }
            }
            Input::Typed(text) => {
                let new = typed_opening(&text, unit, *spec)?;
                *last = last.filter(|l| scene.just_made(&l.made, l.depth));
                if let Some(l) = last {
                    l.made = scene.resize_opening(&l.made, l.wall, l.at, new)?;
                }
                *spec = new;
                hover.clear();
                *reason = None;
            }
            Input::ClickAdd(_)
            | Input::LockAxis(_)
            | Input::LockNormal
            | Input::Cancel
            | Input::ToggleCopy => {}
        }
        Ok(())
    }

    fn handle_facade(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let State::Facade {
            spec,
            all_walls,
            hover,
            found,
        } = &mut self.state
        else {
            unreachable!("dispatched on state")
        };
        match input {
            Input::Hover(ray) => {
                hover.clear();
                *found = facade_wall(scene, ray).map(|(tile, object, wall)| {
                    let plan = scene.plan_facade(tile, object, wall, spec, *all_walls)?;
                    *hover = plan.lines;
                    Ok((plan.floors, plan.made, plan.skipped))
                });
            }
            Input::Click(ray) => {
                if let Some((tile, object, wall)) = facade_wall(scene, ray) {
                    let made = scene.add_facade(tile, object, wall, spec, *all_walls)?;
                    self.notice = Some(tf("status.facade_made", &[&made.made, &made.skipped]));
                    hover.clear();
                    *found = None;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn handle_component(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let State::Component {
            part,
            all,
            hover,
            reason,
        } = &mut self.state
        else {
            unreachable!("dispatched on state")
        };
        match input {
            Input::Hover(ray) => {
                hover.clear();
                *reason = None;
                self.preview.snap = None;
                if let Some((fitting, hit)) = aim_part(scene, ray, aperture, *part) {
                    let lines = fitting.and_then(|f| {
                        let (place, part) = f.placed();
                        scene.ghost_lines(place, part)
                    });
                    match lines {
                        Ok(lines) => {
                            *hover = lines;
                            self.preview.snap = hit;
                        }
                        Err(e) => *reason = Some(e),
                    }
                }
            }
            Input::Click(ray) => {
                if let Some((fitting, _)) = aim_part(scene, ray, aperture, *part) {
                    match fitting? {
                        Fitting::Opening(o, _, _) => {
                            let n = scene.fit_opening_parts(&o, part, *all)?;
                            self.notice = Some(tf("status.parts_fitted", &[&n]));
                        }
                        Fitting::At(place, part) => {
                            scene.add_part(&place, &part)?;
                        }
                    }
                    hover.clear();
                    *reason = None;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn handle_boolean(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let State::Boolean {
            op,
            first,
            first_lines,
            hover,
        } = &mut self.state
        else {
            unreachable!("dispatched on state")
        };
        match input {
            Input::Hover(ray) => {
                self.preview.snap = scene.snap(&query(ray, aperture));
                *hover = Self::boolean_pick(scene, ray)
                    .map_or_else(Vec::new, |p| Self::boolean_lines(scene, p));
            }
            Input::Click(ray) => {
                let Some(hit) = scene.pick_face(&ray) else {
                    return Ok(());
                };
                if hit.source.instance.is_none() && scene.in_building(hit.tile, hit.source.object) {
                    hover.clear();
                    return Err(needs("error.boolean_in_building"));
                }
                if scene.session().is_some() {
                    *first = None;
                    first_lines.clear();
                    hover.clear();
                    return Err(EditError::OutOfScope);
                }
                let picked = (hit.tile, hit.source.object);
                if hit.source.instance.is_some() || !scene.can_combine(picked.0, picked.1) {
                    hover.clear();
                    return Err(needs("error.boolean_operand"));
                }
                match *first {
                    None => {
                        *first = Some(picked);
                        *first_lines = Self::boolean_lines(scene, picked);
                    }
                    // The same solid again is no second one.
                    Some(f) if f == picked => {}
                    Some(f) => {
                        let done = scene.boolean(f, picked, *op);
                        match &done {
                            Ok(_) => {
                                *first = None;
                                first_lines.clear();
                            }
                            // The first solid is the one at fault (it stopped
                            // being a top-level solid, or never was closed):
                            // keeping it would only refuse the next click again.
                            Err(EditError::Unsupported(
                                "error.boolean_operand" | "error.boolean_not_solid_a",
                            )) => {
                                *first = None;
                                first_lines.clear();
                            }
                            Err(_) => {}
                        }
                        hover.clear();
                        done?;
                    }
                }
                hover.clear();
            }
            Input::Typed(text) => match boolean_op_named(&text) {
                Some(o) => *op = o,
                None => return Err(needs("error.boolean_needs_op")),
            },
            Input::ClickAdd(_)
            | Input::LockAxis(_)
            | Input::LockNormal
            | Input::Cancel
            | Input::ToggleCopy => {}
        }
        Ok(())
    }

    /// The solid under the ray, with its tile, when `Scene::boolean` would take
    /// it: a visible top-level one, with no group or component open.
    fn boolean_pick(scene: &mut Scene, ray: PickRay) -> Option<(TileKey, ObjectId)> {
        let f = scene.pick_face(&ray)?;
        let picked = (f.tile, f.source.object);
        (f.source.instance.is_none() && scene.can_combine(picked.0, picked.1)).then_some(picked)
    }

    /// The outline of a solid `boolean_pick` returned.
    fn boolean_lines(scene: &Scene, (tile, object): (TileKey, ObjectId)) -> Vec<(Point3, Point3)> {
        scene.movable_lines(&Movable::Node {
            tile,
            node: NodeId::Object(object),
        })
    }

    fn handle_erase(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let State::Erase { hover } = &mut self.state else {
            unreachable!("dispatched on state")
        };
        match input {
            Input::Hover(ray) => {
                let hit = scene.snap(&pick_query(ray, aperture));
                self.preview.snap = hit;
                *hover = hit
                    .and_then(|h| scene.erasable_at(&h))
                    .map_or_else(Vec::new, |e| scene.erasable_lines(&e));
            }
            Input::Click(ray) => {
                let target = scene
                    .snap(&pick_query(ray, aperture))
                    .and_then(|h| scene.erasable_at(&h));
                if let Some(e) = target {
                    scene.erase(&e)?;
                    hover.clear();
                }
            }
            Input::Typed(_)
            | Input::ClickAdd(_)
            | Input::LockAxis(_)
            | Input::LockNormal
            | Input::Cancel
            | Input::ToggleCopy => {}
        }
        Ok(())
    }

    fn handle_move(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let State::Move {
            moving,
            hover,
            hover_part,
            picked,
            picked_lines,
            opening,
            copy,
            last,
        } = &mut self.state
        else {
            unreachable!("dispatched on state")
        };
        let held = picked.is_some() || opening.is_some();
        match input {
            Input::Hover(ray) => match moving {
                Some(m) => {
                    let next = if let Grab::Opening(o) = m.what {
                        let next = drag_point(scene, ray, m, &o, *copy, aperture);
                        m.sill = next.and_then(|n| n.2);
                        next.map(|n| (n.0, n.1))
                    } else {
                        move_point(scene, ray, m, aperture)
                    };
                    m.cursor = next.map(|n| n.0);
                    self.preview.snap = next.and_then(|n| n.1);
                    // A whole thing keeps the lines it was lifted with: walking
                    // thousands of buildings on every hover is too slow.
                    if let Grab::Part(p) = &m.what {
                        let d = m.cursor.map_or(Vec3::new(0.0, 0.0, 0.0), |c| c - m.base);
                        m.lines = scene.part_lines(p, d);
                    }
                }
                None => {
                    let hit = scene.snap(&query(ray, aperture));
                    self.preview.snap = hit;
                    // What is picked is already shown.
                    let what = hit
                        .filter(|h| !held && (*copy || scene.check_part_at(h).is_ok()))
                        .and_then(|h| Grab::at(scene, Some(&h), *copy, None, None));
                    *hover_part = match &what {
                        Some(Grab::Part(p)) => Some(p.kind.clone()),
                        _ => None,
                    };
                    *hover =
                        what.map_or_else(Vec::new, |w| w.lines(scene, Vec3::new(0.0, 0.0, 0.0)));
                }
            },
            Input::Click(ray) => match moving {
                None => {
                    let hit = scene.snap(&query(ray, aperture));
                    if let Some(hit) = hit.as_ref().filter(|_| !held && !*copy) {
                        scene.check_part_at(hit)?;
                    }
                    // With things picked any point will do, the ground among them.
                    // For an opening the wall itself comes first.
                    let base = hit.map(|h| h.snap.position).or_else(|| {
                        if let Some(f) = opening.and_then(|_| scene.openable_face(&ray)) {
                            let dir = ray.direction.normalized().ok()?;
                            return Some(ray.origin + dir * f.depth);
                        }
                        held.then_some(())?;
                        let up = Vec3::new(0.0, 0.0, 1.0);
                        let ground = Plane::from_point_normal(Point3::ORIGIN, up).ok()?;
                        ray_on_plane(&ray, &ground)
                    });
                    if let Some(base) = base
                        && let Some(what) =
                            Grab::at(scene, hit.as_ref(), *copy, picked.as_ref(), *opening)
                    {
                        *moving = Some(Box::new(Moving {
                            lines: what.lines(scene, Vec3::new(0.0, 0.0, 0.0)),
                            what,
                            hit: hit.map(Box::new),
                            base,
                            cursor: None,
                            lock: None,
                            sill: None,
                        }));
                        *last = None;
                        hover.clear();
                        *hover_part = None;
                    }
                }
                Some(m) => {
                    let next = if let Grab::Opening(o) = m.what {
                        let next = drag_point(scene, ray, m, &o, *copy, aperture);
                        m.sill = next.and_then(|n| n.2);
                        next.map(|n| n.0)
                    } else {
                        move_point(scene, ray, m, aperture).map(|n| n.0)
                    };
                    if let Some(p) = next {
                        let delta = p - m.base;
                        if Self::finish_move(scene, m, delta, *copy, opening, last)? {
                            *moving = None;
                            *copy = false;
                            refresh_picked(scene, picked.as_ref(), picked_lines);
                            if let Some(o) = opening {
                                *picked_lines = scene.opening_lines(o);
                            }
                        }
                    }
                }
            },
            Input::Typed(text) => match (moving.as_mut(), vcb::parse_in(&text, self.unit)) {
                (Some(m), Some(Vcb::One(len))) => {
                    // A typed distance is not a snapped height.
                    m.sill = None;
                    let cursor = m.cursor.ok_or(needs("error.aim_first"))?;
                    let toward = match &m.what {
                        // The cursor may rest on something off the drawing.
                        Grab::Part(p) if m.lock.is_none() => scene.along_part(p, cursor - m.base),
                        Grab::Opening(o) => scene
                            .along_wall(o, cursor - m.base)
                            .ok_or(needs("error.aim_first"))?,
                        _ => cursor - m.base,
                    };
                    // Under a lock the cursor only says which way along the axis:
                    // it may predate the lock.
                    let along = m.lock.map(|axis| match &m.what {
                        Grab::Opening(o) => scene
                            .along_wall(o, axis.unit())
                            .and_then(|u| u.normalized().ok())
                            .unwrap_or(Vec3::new(0.0, 0.0, 0.0)),
                        _ => axis.unit(),
                    });
                    let dir = match along {
                        Some(u) if toward.dot(u) < 0.0 => u * -1.0,
                        Some(u) => u,
                        None => toward.normalized().map_err(|_| needs("error.aim_first"))?,
                    };
                    if Self::finish_move(scene, m, dir * len, *copy, opening, last)? {
                        *moving = None;
                        *copy = false;
                        refresh_picked(scene, picked.as_ref(), picked_lines);
                        if let Some(o) = opening {
                            *picked_lines = scene.opening_lines(o);
                        }
                    }
                }
                (None, Some(v @ (Vcb::Copies(_) | Vcb::Divide(_)))) => {
                    let (what, step, depth) = last.as_ref().ok_or(needs("error.copy_first"))?;
                    let (n, part) = typed_array(v).expect("matched above");
                    let along = *step * part;
                    let step = Transform::translation(along);
                    match what {
                        Grab::Opening(from) => {
                            opening
                                .filter(|o| scene.just_made(o, *depth))
                                .ok_or(needs("error.copy_first"))?;
                            let made = scene.respace_opening(from, along, n.get())?;
                            *opening = Some(made);
                            *picked_lines = scene.opening_lines(&made);
                        }
                        Grab::Whole(m) => scene.respace_copy(m, &step, n)?,
                        Grab::Nodes(tile, nodes) => scene.respace_nodes(*tile, nodes, &step, n)?,
                        // A copy always takes the whole thing.
                        Grab::Part(_) => return Err(needs("error.copy_first")),
                    }
                    refresh_picked(scene, picked.as_ref(), picked_lines);
                }
                _ => return Err(needs("error.move_needs_distance")),
            },
            Input::LockAxis(axis) => {
                if let Some(m) = moving {
                    m.lock = if m.lock == Some(axis) {
                        None
                    } else {
                        Some(axis)
                    };
                }
            }
            Input::ToggleCopy => {
                *copy = !*copy;
                if let Some(m) = moving
                    && let Some(what) =
                        Grab::at(scene, m.hit.as_deref(), *copy, picked.as_ref(), *opening)
                {
                    let d = m.cursor.map_or(Vec3::new(0.0, 0.0, 0.0), |c| c - m.base);
                    m.lines = what.lines(scene, d);
                    m.what = what;
                }
                // The next hover says again what a click would take.
                hover.clear();
                *hover_part = None;
            }
            Input::ClickAdd(_) | Input::LockNormal | Input::Cancel => {}
        }
        Ok(())
    }

    /// `false` for a displacement too short to mean anything: the gesture stays
    /// open.
    fn finish_move(
        scene: &mut Scene,
        m: &Moving,
        delta: Vec3,
        copy: bool,
        opening: &mut Option<OpeningRef>,
        last: &mut Option<(Grab, Vec3, usize)>,
    ) -> Result<bool, EditError> {
        if let Grab::Opening(o) = m.what {
            let delta = scene
                .along_wall(&o, delta)
                .unwrap_or(Vec3::new(0.0, 0.0, 0.0));
            if delta.length() < MIN_LEN {
                return Ok(false);
            }
            let at = o.at + delta;
            let made = match (copy, m.sill) {
                (false, sill) => scene.place_opening(&o, at, sill)?,
                (true, sill) => scene
                    .copy_openings(&o, &[at], sill)?
                    .pop()
                    .ok_or(EditError::Unsupported("error.opening_changed"))?,
            };
            *opening = Some(made);
            if copy {
                *last = Some((m.what.clone(), delta, scene.undo_depth()));
            }
            return Ok(true);
        }
        if delta.length() < MIN_LEN {
            return Ok(false);
        }
        let t = Transform::translation(delta);
        match &m.what {
            Grab::Whole(w) if copy => scene.copy(w, &t, NonZeroU32::MIN)?,
            Grab::Whole(w) => scene.transform(w, &t)?,
            Grab::Nodes(tile, nodes) if copy => {
                scene.copy_nodes(*tile, nodes, &t, NonZeroU32::MIN)?
            }
            Grab::Nodes(tile, nodes) => scene.transform_nodes(*tile, nodes, &t)?,
            Grab::Part(p) => scene.move_part(p, delta)?,
            Grab::Opening(_) => unreachable!("placed above"),
        }
        if copy {
            *last = Some((m.what.clone(), delta, scene.undo_depth()));
        }
        Ok(true)
    }

    fn handle_paint(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let State::Paint { hover } = &mut self.state else {
            unreachable!("dispatched on state")
        };
        match input {
            Input::Hover(ray) => {
                *hover = scene
                    .editable_face(&ray)
                    .and_then(|f| scene.face_shape(f.tile, f.source))
                    .map_or_else(Vec::new, |(_, outline)| ring(&outline));
            }
            Input::Click(ray) => match scene.pick_face(&ray) {
                Some(f) => scene.paint(f.tile, f.source, self.paint.as_ref())?,
                None => {
                    let on_region = scene
                        .snap(&query(ray, narrow(self.aperture.mode)))
                        .is_some_and(|h| h.snap.sketch_region_source.is_some());
                    if on_region {
                        return Err(needs("error.paint_solid_only"));
                    }
                }
            },
            Input::Typed(_) => return Err(needs("error.paint_no_numbers")),
            Input::ClickAdd(_)
            | Input::LockAxis(_)
            | Input::LockNormal
            | Input::Cancel
            | Input::ToggleCopy => {}
        }
        Ok(())
    }

    fn handle_cloud_move(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let State::CloudMove { target, moving } = &mut self.state else {
            unreachable!("dispatched on state")
        };
        match input {
            Input::Hover(ray) => match moving {
                Some(m) => {
                    let next = cloud_point(scene, ray, m, aperture);
                    if let Some((p, _)) = next {
                        scene.clouds.set_offset(m.id, moved_offset(m, p));
                        m.cursor = Some(p);
                    }
                    self.preview.snap = next.and_then(|n| n.1);
                }
                None => {
                    // Asked for a point of a cloud, an axis or a face in front of it
                    // is not the answer.
                    self.preview.snap = match target {
                        Some(_) => scene.snap(&query(ray, aperture)),
                        None => scene.cloud_under(ray, aperture),
                    };
                }
            },
            Input::Click(ray) => match moving {
                None => {
                    if scene.clouds.is_empty() {
                        return Err(needs("error.import_cloud_first"));
                    }
                    let hit = match target {
                        Some(_) => scene.snap(&query(ray, aperture)),
                        None => scene.cloud_under(ray, aperture),
                    };
                    let Some(id) = target.or(hit.and_then(|h| h.cloud)) else {
                        return Err(needs("error.click_cloud_point"));
                    };
                    let Some(from) = scene.clouds.offset_of(id) else {
                        return Err(needs("error.cloud_removed"));
                    };
                    let ground = Plane::from_point_normal(Point3::ORIGIN, Vec3::new(0.0, 0.0, 1.0))
                        .expect("a unit normal");
                    let Some(base) = hit
                        .map(|h| h.snap.position)
                        .or_else(|| ray_on_plane(&ray, &ground))
                    else {
                        return Ok(());
                    };
                    scene.clouds.moving = Some(id);
                    *moving = Some(MovingCloud {
                        id,
                        base,
                        from,
                        cursor: None,
                        lock: None,
                    });
                }
                Some(m) => {
                    if let Some((p, _)) = cloud_point(scene, ray, m, aperture)
                        && Self::finish_cloud_move(scene, m, p)?
                    {
                        *moving = None;
                    }
                }
            },
            Input::Typed(text) => {
                let Some(m) = moving else {
                    return Err(needs("error.click_cloud_point_first"));
                };
                let Some(Vcb::One(len)) = vcb::parse_in(&text, self.unit) else {
                    return Err(needs("error.cloud_move_needs_distance"));
                };
                let cursor = m.cursor.ok_or(needs("error.aim_first"))?;
                let toward = cursor - m.base;
                let dir = match m.lock {
                    Some(axis) if toward.dot(axis.unit()) < 0.0 => axis.unit() * -1.0,
                    Some(axis) => axis.unit(),
                    None => toward.normalized().map_err(|_| needs("error.aim_first"))?,
                };
                let p = m.base + dir * len;
                if Self::finish_cloud_move(scene, m, p)? {
                    *moving = None;
                }
            }
            Input::LockAxis(axis) => {
                if let Some(m) = moving {
                    m.lock = (m.lock != Some(axis)).then_some(axis);
                }
            }
            Input::ClickAdd(_) | Input::LockNormal | Input::Cancel | Input::ToggleCopy => {}
        }
        Ok(())
    }

    /// `false` for a displacement too short to mean anything: the gesture stays open.
    fn finish_cloud_move(
        scene: &mut Scene,
        m: &MovingCloud,
        to: Point3,
    ) -> Result<bool, EditError> {
        if (to - m.base).length() < MIN_LEN {
            return Ok(false);
        }
        scene.move_cloud(m.id, m.from, moved_offset(m, to))?;
        scene.clouds.moving = None;
        Ok(true)
    }

    fn handle_cloud_slice(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let State::CloudSlice {
            first,
            cursor,
            holding,
            hover,
            shown,
            eye,
        } = &mut self.state
        else {
            unreachable!("dispatched on state")
        };
        match input {
            Input::Hover(ray) => {
                *eye = Some(ray.origin);
                self.preview.snap = None;
                if let Some((grip, _)) = holding {
                    self.preview.snap = pull_side(scene, ray, aperture, *grip);
                } else if let Some(a) = first {
                    let hit = scene.snap(&query(ray, aperture));
                    *cursor = corner_at(&ray, hit.as_ref(), a.z);
                    self.preview.snap = hit;
                } else if let Some(slice) = scene.clouds.active_slice() {
                    *hover = grip_under(&slice, &ray, aperture);
                } else if !scene.clouds.is_empty() {
                    self.preview.snap = scene.snap(&query(ray, aperture));
                }
            }
            Input::Click(ray) | Input::ClickAdd(ray) => {
                *eye = Some(ray.origin);
                let Some((_, top)) = scene.clouds.bounds() else {
                    return Err(needs("error.import_cloud_first"));
                };
                let (bottom, _) = scene.clouds.bounds().unwrap_or(([0.0; 3], top));
                if let Some((grip, _)) = holding {
                    pull_side(scene, ray, aperture, *grip);
                    *holding = None;
                } else if let Some(a) = first {
                    let hit = scene.snap(&query(ray, aperture));
                    let Some(b) = corner_at(&ray, hit.as_ref(), a.z) else {
                        return Ok(());
                    };
                    let (dx, dy) = ((b.x - a.x).abs(), (b.y - a.y).abs());
                    if dx < MIN_SLICE || dy < MIN_SLICE {
                        return Ok(());
                    }
                    scene.clouds.slice = Some(Slice {
                        min: [a.x.min(b.x), a.y.min(b.y), bottom[2]],
                        max: [
                            a.x.max(b.x),
                            a.y.max(b.y),
                            top[2].max(bottom[2] + MIN_SLICE),
                        ],
                    });
                    scene.clouds.slice_on = true;
                    *first = None;
                    *cursor = None;
                } else if let Some(slice) = scene.clouds.active_slice() {
                    if let Some(grip) = grip_under(&slice, &ray, aperture) {
                        *holding = Some((grip, slice));
                        *hover = None;
                    }
                } else {
                    let hit = scene.snap(&query(ray, aperture));
                    *first = corner_at(&ray, hit.as_ref(), bottom[2]);
                }
            }
            Input::Typed(_) => {
                return Err(needs("error.slice_by_click"));
            }
            Input::LockAxis(_) | Input::LockNormal | Input::Cancel | Input::ToggleCopy => {}
        }
        *shown = scene.clouds.active_slice();
        Ok(())
    }

    fn handle_section(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let unit = self.unit;
        let State::Section {
            holding,
            again,
            shown,
            lines,
            eye,
        } = &mut self.state
        else {
            unreachable!("dispatched on state")
        };
        if let Input::Hover(ray) | Input::Click(ray) | Input::ClickAdd(ray) = &input {
            *eye = Some(ray.origin);
        }
        let placed = scene.project().section().filter(|s| s.active);
        let mut preview = None;
        match input {
            Input::Hover(ray) => {
                self.preview.snap = None;
                if let Some(before) = *holding {
                    self.preview.snap = slide(scene, ray, aperture, before)?;
                } else if placed.is_none() || *again {
                    (preview, self.preview.snap) = plane_at(scene, ray, aperture);
                }
            }
            Input::Click(ray) | Input::ClickAdd(ray) => {
                if let Some(before) = *holding {
                    // Still held when it cannot go there, so that Esc puts it back.
                    slide(scene, ray, aperture, before)?;
                    *holding = None;
                } else if placed.is_none() || *again {
                    if let Some(plane) = plane_at(scene, ray, aperture).0 {
                        scene.set_section(Some(plane))?;
                        *again = false;
                    }
                } else if let Some(s) = placed
                    && let Ok(dir) = ray.direction.normalized()
                {
                    let [x, y, z] = s.point;
                    let reach = Aperture {
                        size: aperture.size * GRIP,
                        ..aperture
                    };
                    if reach.off(ray.origin, dir, Point3::new(x, y, z)).is_some() {
                        *holding = Some(s);
                    }
                }
            }
            Input::Typed(text) => {
                let Some(from) = holding.or(placed.filter(|_| !*again)) else {
                    return Err(needs("error.section_place_first"));
                };
                let Some(Vcb::One(d)) = vcb::parse_in(&text, unit) else {
                    return Err(needs("error.section_distance"));
                };
                scene.set_section(Some(moved(from, d)))?;
                *holding = None;
            }
            Input::LockAxis(_) | Input::LockNormal | Input::Cancel | Input::ToggleCopy => {}
        }
        *shown = scene.project().section().filter(|s| s.active);
        // A candidate, else the placed plane with its handle.
        let drawn = preview.or(shown.filter(|_| !*again || holding.is_some()));
        *lines = drawn.map_or_else(Vec::new, |s| plane_lines(scene, s, aperture, *eye));
        Ok(())
    }

    fn handle_push_pull(&mut self, scene: &mut Scene, input: Input) -> Result<(), EditError> {
        let aperture = self.aperture;
        let State::PushPull {
            armed,
            also,
            picked,
            hover,
            keep,
            ..
        } = &mut self.state
        else {
            unreachable!("dispatched on state")
        };
        match input {
            Input::Hover(ray) => match armed {
                Some(a) => self.preview.snap = pull_to(scene, ray, aperture, a),
                None => {
                    self.preview.snap = scene.snap(&query(ray, aperture));
                    *hover = Self::arm(scene, ray, self.aperture.mode)
                        .map_or_else(Vec::new, |a| ring(&a.outline));
                }
            },
            Input::Click(ray) => match armed {
                None => {
                    if let Some(a) = Self::arm(scene, ray, self.aperture.mode) {
                        *also = Self::matching_faces(scene, &a, picked)?;
                        *armed = Some(a);
                    }
                    hover.clear();
                }
                Some(a) => {
                    pull_to(scene, ray, aperture, a);
                    if a.distance.abs() >= MIN_LEN {
                        Self::commit_push_pull(scene, a, also, a.distance, *keep)?;
                        *armed = None;
                        also.clear();
                    }
                }
            },
            Input::ClickAdd(ray) => {
                let Some(added) = Self::arm(scene, ray, self.aperture.mode) else {
                    return Ok(());
                };
                hover.clear();
                let Some(first) = armed else {
                    *armed = Some(added);
                    return Ok(());
                };
                if first.target == added.target {
                    *armed = (!also.is_empty()).then(|| also.remove(0));
                } else if let Some(at) = also.iter().position(|a| a.target == added.target) {
                    also.remove(at);
                } else if added.target.tile() == first.target.tile() {
                    also.push(added);
                } else {
                    return Err(needs("error.pushpull_one_tile"));
                }
                if let Some(a) = armed {
                    a.base = along_line(&ray, a.anchor, a.normal).unwrap_or(0.0);
                    a.distance = 0.0;
                }
            }
            Input::Typed(text) => {
                let Some(a) = armed else {
                    return Err(needs("error.click_face_first"));
                };
                let Some(Vcb::One(d)) = vcb::parse_in(&text, self.unit) else {
                    return Err(needs("error.pushpull_needs_distance"));
                };
                if d.abs() < MIN_LEN {
                    return Err(needs("error.distance_zero"));
                }
                Self::commit_push_pull(scene, a, also, d, *keep)?;
                *armed = None;
                also.clear();
            }
            Input::ToggleCopy => *keep = !*keep,
            Input::LockAxis(_) | Input::LockNormal | Input::Cancel => {}
        }
        Ok(())
    }

    /// When `first` lies on a solid carried over from Select: the face looking
    /// the same way on each of the others. One that has none stops the gesture
    /// with a message, so nothing is quietly left behind.
    fn matching_faces(
        scene: &Scene,
        first: &Armed,
        picked: &[(TileKey, NodeId)],
    ) -> Result<Vec<Armed>, EditError> {
        let Target::Solid { tile, source } = first.target else {
            return Ok(Vec::new());
        };
        let own = (tile, NodeId::Object(source.object));
        if !picked.contains(&own) {
            return Ok(Vec::new());
        }
        picked
            .iter()
            .filter(|p| **p != own)
            .map(|&(tile, node)| {
                let source = scene
                    .matching_face(tile, node, first.normal)
                    .ok_or(needs("error.no_matching_face"))?;
                let (plane, outline) = scene
                    .face_shape(tile, source)
                    .ok_or(needs("error.face_not_found"))?;
                Ok(Armed {
                    target: Target::Solid { tile, source },
                    anchor: outline[0],
                    normal: plane.normal(),
                    outline,
                    distance: 0.0,
                    base: 0.0,
                })
            })
            .collect()
    }

    /// Picks the region or solid face under the ray: whichever is nearer.
    /// Regions come through a narrow snap; faces through a pick, so a ray right
    /// on an edge or an axis still finds the face.
    fn arm(scene: &mut Scene, ray: PickRay, mode: ApertureMode) -> Option<Armed> {
        let dir = ray.direction.normalized().ok()?;
        let region = scene.snap(&query(ray, narrow(mode))).and_then(|h| {
            let (sketch, region) = h.snap.sketch_region_source?;
            let shape = scene
                .region_shape(h.tile, sketch, region)
                .filter(|_| scene.sketch_editable(h.tile, sketch))?;
            let target = Target::Region {
                tile: h.tile,
                sketch,
                region,
            };
            let at = h.snap.position;
            Some(((at - ray.origin).dot(dir), target, at, shape))
        });
        let face = scene.editable_face(&ray).and_then(|f| {
            let shape = scene.face_shape(f.tile, f.source)?;
            let target = Target::Solid {
                tile: f.tile,
                source: f.source,
            };
            Some((f.depth, target, ray.origin + dir * f.depth, shape))
        });
        let (_, target, anchor, (plane, outline)) = match (region, face) {
            (Some(r), Some(f)) => {
                if r.0 <= f.0 {
                    r
                } else {
                    f
                }
            }
            (r, f) => r.or(f)?,
        };
        Some(Armed {
            target,
            anchor,
            normal: plane.normal(),
            outline,
            distance: 0.0,
            base: 0.0,
        })
    }

    fn commit_push_pull(
        scene: &mut Scene,
        first: &Armed,
        also: &[Armed],
        d: f64,
        keep: bool,
    ) -> Result<(), EditError> {
        let targets: Vec<Target> = std::iter::once(first)
            .chain(also)
            .map(|a| a.target)
            .collect();
        scene.push_pull_many(&targets, d, keep)
    }

    /// Rebuilds the preview lines from the state.
    fn refresh_lines(&mut self) {
        let aperture = self.aperture;
        self.preview.lines = match &self.state {
            State::CloudMove {
                moving: Some(m), ..
            } => m.cursor.iter().map(|c| (m.base, *c)).collect(),
            State::CloudMove { .. } => Vec::new(),
            State::CloudSlice {
                first: Some(a),
                cursor,
                ..
            } => cursor.map_or_else(Vec::new, |b| {
                box_lines(
                    [a.x.min(b.x), a.y.min(b.y), a.z],
                    [a.x.max(b.x), a.y.max(b.y), a.z],
                )
            }),
            State::CloudSlice {
                shown: Some(slice),
                hover,
                holding,
                eye,
                ..
            } => {
                let mut lines = box_lines(slice.min, slice.max);
                let lit = holding.map(|h| h.0).or(*hover);
                for grip in GRIPS {
                    let c = grip_at(slice, grip);
                    let far = eye.map_or(1.0, |e| (c - e).length());
                    let r = aperture.at(far) * if lit == Some(grip) { 1.5 } else { 0.8 };
                    for (x, y, z) in [(r, 0.0, 0.0), (0.0, r, 0.0), (0.0, 0.0, r)] {
                        let v = Vec3::new(x, y, z);
                        lines.push((c - v, c + v));
                    }
                }
                lines
            }
            State::CloudSlice { .. } => Vec::new(),
            State::Section { lines, .. } => lines.clone(),
            State::Select { outline, .. } => outline.clone(),
            State::Line { chain } => chain
                .iter()
                .filter_map(|c| c.cursor.map(|p| (c.anchor, p)))
                .collect(),
            State::Rectangle { first, cursor } => match (first, cursor) {
                (Some((a, plane, _)), Some(b)) => {
                    let (w, d) = spans(*a, *b, plane);
                    ring(&rectangle(*a, plane, w, d))
                }
                _ => Vec::new(),
            },
            State::Erase { hover } | State::Paint { hover } => hover.clone(),
            State::Tape { from, cursor } => match (from, cursor) {
                (Some((a, along)), Some(b)) => {
                    let span = tape_span(*a, *along, *b);
                    let end = *a + span;
                    let mut lines = vec![(*a, end)];
                    // The guide it would leave.
                    if let Some(u) = along
                        && span.cross(*u).length() > MIN_LEN
                    {
                        lines.push((end - *u * GUIDE_REACH_M, end + *u * GUIDE_REACH_M));
                    }
                    lines
                }
                _ => Vec::new(),
            },
            State::Protractor { from, cursor, .. } => match (from, cursor) {
                (Some(m), Some(c)) => {
                    let mut lines = vec![(m.center, *c)];
                    if let Some(s) = m.start {
                        lines.push((m.center, m.center + s * (*c - m.center).length()));
                        // The guide it would leave.
                        let dir = m.turned(s, m.angle_to(s, *c)) * GUIDE_REACH_M;
                        lines.push((m.center - dir, m.center + dir));
                    }
                    lines
                }
                // The start arm, a meter long, until the cursor moves again.
                (Some(m), None) => m
                    .start
                    .map(|s| (m.center, m.center + s))
                    .into_iter()
                    .collect(),
                _ => Vec::new(),
            },
            State::Follow { outline, .. } => outline.clone(),
            State::Roof { armed: Some(a), .. } => ring(&a.outline),
            State::Roof { hover, .. } => hover.clone(),
            State::Opening { hover, .. }
            | State::Facade { hover, .. }
            | State::Component { hover, .. } => hover.clone(),
            State::Boolean {
                first_lines, hover, ..
            } => first_lines.iter().chain(hover).copied().collect(),
            State::Round {
                sides,
                center,
                cursor,
                ..
            } => match (center, cursor) {
                (Some((c, plane, _)), Some(p)) => ring(&round_points(
                    *c,
                    plane,
                    (*p - *c).length(),
                    *sides,
                    *cursor,
                )),
                _ => Vec::new(),
            },
            State::Arc { start, end, cursor } => match (start, end, cursor) {
                (Some((a, _, _)), None, Some(p)) => vec![(*a, *p)],
                (Some((a, plane, _)), Some(b), Some(p)) => plane
                    .normal()
                    .cross(*b - *a)
                    .normalized()
                    .ok()
                    .and_then(|side| {
                        arc_points(*a, *b, (*p - (*a + (*b - *a) * 0.5)).dot(side), plane)
                    })
                    .map_or_else(
                        || vec![(*a, *b)],
                        |(pts, _)| pts.windows(2).map(|w| (w[0], w[1])).collect(),
                    ),
                _ => Vec::new(),
            },
            State::Offset { armed, hover, .. } => armed
                .as_ref()
                .map_or_else(|| hover.clone(), |a| ring(&a.outline)),
            State::Rotate { turning, hover, .. } => match turning {
                None => hover.clone(),
                Some(t) => rotation_about(t.center, t.axis, t.angle).map_or_else(
                    |_| t.lines.clone(),
                    |r| {
                        t.lines
                            .iter()
                            .map(|(a, b)| (r.apply_point(*a), r.apply_point(*b)))
                            .collect()
                    },
                ),
            },
            State::Scale { scaling, hover } => match scaling {
                None => hover.clone(),
                Some(s) => {
                    let t = scaling_about(s.center, s.factor);
                    s.lines
                        .iter()
                        .map(|(a, b)| (t.apply_point(*a), t.apply_point(*b)))
                        .collect()
                }
            },
            State::Mirror {
                held,
                hover,
                at,
                axis,
                ..
            } => match held {
                None => hover.clone(),
                Some(m) => {
                    let at = at.unwrap_or_else(|| m.center());
                    let t = mirroring_about(at, *axis);
                    let mut lines = m.rim(at, *axis);
                    lines.extend(
                        m.lines
                            .iter()
                            .map(|(a, b)| (t.apply_point(*a), t.apply_point(*b))),
                    );
                    lines
                }
            },
            State::Move {
                moving,
                hover,
                picked_lines,
                ..
            } => match moving {
                None => hover.iter().chain(picked_lines).copied().collect(),
                Some(m) => {
                    // A part's lines are already where the cursor puts them.
                    let d = match m.what {
                        Grab::Part(_) => None,
                        _ => m.cursor.map(|c| c - m.base),
                    };
                    let d = d.unwrap_or(Vec3::new(0.0, 0.0, 0.0));
                    let mut lines: Vec<_> = m.lines.iter().map(|(a, b)| (*a + d, *b + d)).collect();
                    lines.extend(m.cursor.map(|c| (m.base, c)));
                    lines
                }
            },
            State::PushPull {
                armed: None,
                hover,
                picked_lines,
                ..
            } => hover.iter().chain(picked_lines).copied().collect(),
            State::PushPull {
                armed: Some(a),
                also,
                ..
            } => std::iter::once(a)
                .chain(also)
                .flat_map(|face| {
                    let moved: Vec<Point3> = face
                        .outline
                        .iter()
                        .map(|p| *p + face.normal * a.distance)
                        .collect();
                    let mut lines = ring(&moved);
                    lines.extend(face.outline.iter().copied().zip(moved.iter().copied()));
                    lines
                })
                .collect(),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plane_axes_stay_in_the_plane_when_nearly_flat() {
        for n in [
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 0.0, -1.0),
            Vec3::new(0.03, 0.02, 0.999),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.3, -0.5, 0.2),
        ] {
            let plane = Plane::from_point_normal(Point3::ORIGIN, n).unwrap();
            let (u, v) = plane_axes(&plane);
            let m = plane.normal();
            for d in [m.dot(u), m.dot(v), u.dot(v)] {
                assert!(d.abs() < 1e-12, "normal {n:?}: {d}");
            }
            assert!((u.length() - 1.0).abs() < 1e-12 && (v.length() - 1.0).abs() < 1e-12);
        }
    }

    #[test]
    fn along_line_needs_the_point_in_front_of_the_eye() {
        let at = Point3::new(0.0, 0.0, 0.0);
        let up = Vec3::new(0.0, 0.0, 1.0);
        let toward = PickRay {
            origin: Point3::new(10.0, 0.0, 5.0),
            direction: Vec3::new(-1.0, 0.0, 0.0),
        };
        let t = along_line(&toward, at, up).expect("in front");
        assert!((t - 5.0).abs() < 1e-9, "{t}");
        let away = PickRay {
            direction: Vec3::new(1.0, 0.0, 0.0),
            ..toward
        };
        assert_eq!(along_line(&away, at, up), None);
        let parallel = PickRay {
            direction: up,
            ..toward
        };
        assert_eq!(along_line(&parallel, at, up), None);
    }

    /// Along an axis in parallel, two grips are in line: the one in front is taken.
    #[test]
    fn of_two_grips_in_line_the_front_one_is_taken() {
        let slice = Slice {
            min: [0.0; 3],
            max: [4.0, 6.0, 3.0],
        };
        let reach = Aperture {
            size: 0.1,
            mode: ApertureMode::Cylinder,
        };
        for g in GRIPS {
            let mut out = [0.0; 3];
            out[g.axis] = if g.high { 1.0 } else { -1.0 };
            // Not quite along the axis, as from an angle of pi/2.
            out[(g.axis + 1) % 3] = 6e-17;
            let out = Vec3::new(out[0], out[1], out[2]);
            let ray = PickRay {
                origin: grip_at(&slice, g) + out * 1000.0,
                direction: -out,
            };
            assert!(grip_under(&slice, &ray, reach) == Some(g));
        }
    }
}
