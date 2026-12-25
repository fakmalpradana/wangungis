//! Building groups and the component parts in them (window frames, balconies,
//! columns and so on). A part is a Hew instance of a definition holding the one
//! solid of a [`Part`].

use inference::{ElementRef, PickRay};
use kernel::{
    AttrTarget, AttrValue, ComponentId, CompoundMeta, DefRecipe, Document, EntityRef, FaceId,
    GroupId, HistoryOrigin, ImportAttrTarget, ImportNode, ImportScene, InstanceId, MeshExtra,
    MeshRecipe, NO_MATERIAL, NodeId, ObjectId, Point3, Transform, Vec3, tol,
};
use wangungis_lod::{Leaf, Panes, Part, PartError, Section, Surface};
use wangungis_scene::NS;
use wangungis_scene::project::TileKey;

use crate::lods;
use crate::{
    EditError, FaceHit, IN_PLANE, OpeningKind, OpeningRef, Scene, check_reach_3d, face_label,
    in_scope, kernel_err,
};

/// On a group: it is one building.
const BUILDING: &str = "building";
/// On a part's instance and definition: [`Part::as_str`].
const PART: &str = "part";
/// On a definition: the variant and the sizes it was built from.
const VARIANT: &str = "variant";
const SIZES: &str = "sizes";

/// How near the middle of the back face of an opening the anchor of its frame or
/// leaf is, and how closely it looks the same way (spec 3).
const FOLLOW_M: f64 = 0.001;
const FOLLOW_DOT: f64 = 0.99;

const OUT: Vec3 = Vec3::new(0.0, 1.0, 0.0);

/// Where a part goes. `at` is its anchor, tile-local; `outward` is the level
/// unit vector its local +Y turns to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PartPlace {
    pub tile: TileKey,
    /// The solid it is on; `None` for a column on the ground.
    pub object: Option<ObjectId>,
    pub at: Point3,
    pub outward: Vec3,
}

impl PartPlace {
    /// On the ground at `p` (project-local), for a column.
    pub fn ground(p: Point3) -> Self {
        let tile = TileKey::of([p.x, p.y]);
        let c = tile.center();
        PartPlace {
            tile,
            object: None,
            at: Point3::new(p.x - c[0], p.y - c[1], p.z - c[2]),
            outward: OUT,
        }
    }

    /// Definition-local to tile-local: a turn about Z, then a translation.
    fn pose(&self) -> Result<Transform, EditError> {
        let (a, n) = (self.at, self.outward);
        let fine = [a.x, a.y, a.z].iter().all(|v| v.is_finite())
            && n.z.abs() <= tol::NORMAL_DIRECTION
            && (n.length() - 1.0).abs() <= tol::NORMAL_DIRECTION;
        if !fine {
            return Err(FACE);
        }
        let angle = (-n.x).atan2(n.y);
        let turn = Transform::rotation(Vec3::new(0.0, 0.0, 1.0), angle).map_err(|_| FACE)?;
        Ok(turn.then(&Transform::translation(a - Point3::ORIGIN)))
    }
}

const FACE: EditError = EditError::Unsupported("error.part_face");

/// What a new instance is made of.
pub(crate) enum Source {
    /// A definition already there.
    Same(ComponentId),
    New(Part),
}

/// What an edit of an opening does to what is in it, in the same undo step.
pub(crate) enum PartOp {
    Shift(InstanceId, Vec3),
    Delete(InstanceId),
    Put(Source, Transform, Vec<Vec<String>>),
}

pub(crate) fn attr<'a>(doc: &'a Document, on: EntityRef, key: &str) -> Option<&'a AttrValue> {
    doc.attr_get(&AttrTarget::Entity(on))
        .ok()??
        .get(NS)?
        .get(key)
}

pub(crate) fn part_name(doc: &Document, on: EntityRef) -> Option<&str> {
    match attr(doc, on, PART)? {
        AttrValue::Text(name) => Some(name),
        _ => None,
    }
}

pub(crate) fn is_building(doc: &Document, group: GroupId) -> bool {
    attr(doc, EntityRef::Group(group), BUILDING) == Some(&AttrValue::Int(1))
}

/// Whether a building group is what is open, or around it. Hew hides an open
/// group, and its attributes with it, so they are read from a closed copy.
pub(crate) fn session_in_building(doc: &Document) -> bool {
    let stack = doc.session_stack();
    if stack.is_empty() {
        return false;
    }
    let closed = doc.session_closed();
    stack
        .iter()
        .any(|n| matches!(n, NodeId::Group(g) if is_building(&closed, *g)))
}

/// With no group or component open: `node` sits in closed building groups only,
/// which the opening and part tools see through.
pub(crate) fn see_through(doc: &Document, node: NodeId) -> bool {
    if !doc.session_stack().is_empty() {
        return false;
    }
    let mut top = node;
    while let Some(group) = doc.node_parent(top) {
        if !is_building(doc, group) {
            return false;
        }
        top = NodeId::Group(group);
    }
    // Not one inside a definition, whose groups may be buildings too.
    top != node && doc.top_level_nodes().contains(&top)
}

/// Puts the parts `new`, just made at the top level, with the solid `solid`:
/// into the building it is in, or into a new one that takes its place.
pub(crate) fn join_building(
    doc: &mut Document,
    solid: ObjectId,
    new: &[NodeId],
) -> Result<(), EditError> {
    let node = NodeId::Object(solid);
    if let Some(group) = doc.node_parent(node) {
        doc.reparent_nodes(new, Some(group)).map_err(kernel_err)?;
    } else if !session_in_building(doc) {
        let members: Vec<NodeId> = std::iter::once(node).chain(new.iter().copied()).collect();
        let (group, _) = doc.group_nodes(&members).map_err(kernel_err)?;
        doc.attr_set(
            AttrTarget::Entity(EntityRef::Group(group)),
            NS,
            BUILDING,
            AttrValue::Int(1),
        )
        .map_err(kernel_err)?;
    }
    Ok(())
}

/// What is in the same building as `node`, `node` among it.
pub(crate) fn building_members(doc: &Document, node: NodeId) -> Vec<NodeId> {
    match doc.node_parent(node) {
        Some(group) => doc.group_members(group).unwrap_or_default(),
        None if session_in_building(doc) => doc.session_direct_members().unwrap_or_default(),
        None => Vec::new(),
    }
}

/// The name of the part that fills an opening of `kind`.
fn filling(kind: OpeningKind) -> &'static str {
    match kind {
        OpeningKind::Window => "window_frame",
        OpeningKind::Door => "door_leaf",
    }
}

/// The middle of the back face of `o`, tile-local; `inward` is its wall's.
fn back_of(o: &OpeningRef, inward: Vec3) -> Point3 {
    o.at + inward * o.spec.depth
}

/// Whether the instance `i` is the frame or leaf in the opening of `kind`
/// whose back face has its middle at `back`, in a wall looking `outward`.
fn fills(doc: &Document, i: InstanceId, kind: OpeningKind, back: Point3, outward: Vec3) -> bool {
    part_name(doc, EntityRef::Instance(i)) == Some(filling(kind))
        && doc.instance_pose(i).is_some_and(|pose| {
            (pose.apply_point(Point3::ORIGIN) - back).length() <= FOLLOW_M
                && pose
                    .apply_vector(OUT)
                    .normalized()
                    .is_ok_and(|n| n.dot(outward) > FOLLOW_DOT)
        })
}

/// The frames or leaves in `o`, whose wall has the inward normal `inward`.
pub(crate) fn parts_in(doc: &Document, o: &OpeningRef, inward: Vec3) -> Vec<InstanceId> {
    let (back, outward) = (back_of(o, inward), inward * -1.0);
    building_members(doc, NodeId::Object(o.object))
        .into_iter()
        .filter_map(|n| match n {
            NodeId::Instance(i) => Some(i),
            _ => None,
        })
        .filter(|&i| fills(doc, i, o.spec.kind, back, outward))
        .collect()
}

/// The variant and sizes a definition is stored with.
fn encode(part: &Part) -> (i64, Vec<f64>) {
    let panes = |p| match p {
        Panes::One => 0,
        Panes::Two => 1,
        Panes::Four => 2,
    };
    match *part {
        Part::WindowFrame {
            width,
            height,
            bar,
            depth,
            panes: p,
        } => (panes(p), vec![width, height, bar, depth]),
        Part::DoorLeaf {
            width,
            height,
            bar,
            thickness,
            leaf,
        } => (
            match leaf {
                Leaf::Solid => 0,
                Leaf::Glazed => 1,
                Leaf::Double => 2,
            },
            vec![width, height, bar, thickness],
        ),
        Part::Balcony {
            width,
            depth,
            slab,
            parapet_height,
            parapet_thickness,
        } => (
            0,
            vec![width, depth, slab, parapet_height, parapet_thickness],
        ),
        Part::Canopy {
            width,
            depth,
            thickness,
        } => (0, vec![width, depth, thickness]),
        Part::Sill {
            width,
            depth,
            height,
        }
        | Part::Cornice {
            width,
            depth,
            height,
        } => (0, vec![width, depth, height]),
        Part::Column {
            section,
            diameter,
            height,
        } => (
            match section {
                Section::Round => 0,
                Section::Square => 1,
            },
            vec![diameter, height],
        ),
    }
}

/// The frame or leaf the definition `def` was built from.
fn decode_filling(doc: &Document, def: ComponentId) -> Option<Part> {
    let on = EntityRef::Component(def);
    let AttrValue::Int(variant) = *attr(doc, on.clone(), VARIANT)? else {
        return None;
    };
    let AttrValue::List(list) = attr(doc, on.clone(), SIZES)? else {
        return None;
    };
    let sizes: Vec<f64> = list
        .iter()
        .filter_map(|v| match v {
            AttrValue::Float(x) => Some(*x),
            _ => None,
        })
        .collect();
    let [width, height, bar, deep] = sizes[..] else {
        return None;
    };
    match part_name(doc, on)? {
        "window_frame" => Some(Part::WindowFrame {
            width,
            height,
            bar,
            depth: deep,
            panes: match variant {
                0 => Panes::One,
                1 => Panes::Two,
                _ => Panes::Four,
            },
        }),
        "door_leaf" => Some(Part::DoorLeaf {
            width,
            height,
            bar,
            thickness: deep,
            leaf: match variant {
                0 => Leaf::Solid,
                1 => Leaf::Glazed,
                _ => Leaf::Double,
            },
        }),
        _ => None,
    }
}

/// The frame or leaf `part` made to fit `o`: its width and height, and no
/// deeper than it.
fn sized(part: Part, o: &OpeningRef) -> Result<Part, EditError> {
    let spec = o.spec;
    // `min` below would drop a NaN or infinity unseen.
    if let Part::WindowFrame { depth: deep, .. }
    | Part::DoorLeaf {
        thickness: deep, ..
    } = part
        && !deep.is_finite()
    {
        return Err(EditError::Unsupported("error.part_small"));
    }
    match (part, spec.kind) {
        (
            Part::WindowFrame {
                bar, depth, panes, ..
            },
            OpeningKind::Window,
        ) => Ok(Part::WindowFrame {
            width: spec.width,
            height: spec.height,
            bar,
            depth: depth.min(spec.depth),
            panes,
        }),
        (
            Part::DoorLeaf {
                bar,
                thickness,
                leaf,
                ..
            },
            OpeningKind::Door,
        ) => Ok(Part::DoorLeaf {
            width: spec.width,
            height: spec.height,
            bar,
            thickness: thickness.min(spec.depth),
            leaf,
        }),
        _ => Err(EditError::Unsupported("error.part_kind")),
    }
}

/// The back face of a window or door.
fn is_opening_back(doc: &Document, object: ObjectId, face: FaceId) -> bool {
    matches!(
        face_label(doc, object, face),
        Some(Surface::Window | Surface::Door)
    )
}

fn part_solid(part: &Part) -> Result<wangungis_lod::Polyhedron, EditError> {
    part.solid().map_err(|e| match e {
        PartError::TooSmall | PartError::Invalid => EditError::Unsupported("error.part_small"),
    })
}

/// The live definition built from `part`: equal sizes within [`IN_PLANE`], and
/// still that shape.
fn find_def(doc: &Document, part: &Part, solid: &wangungis_lod::Polyhedron) -> Option<ComponentId> {
    let (variant, sizes) = encode(part);
    let same = |def: &ComponentId| {
        let on = EntityRef::Component(*def);
        let stored = matches!(attr(doc, on.clone(), SIZES), Some(AttrValue::List(l))
            if l.len() == sizes.len() && l.iter().zip(&sizes).all(|(a, b)|
                matches!(a, AttrValue::Float(x) if (x - b).abs() <= IN_PLANE)));
        stored
            && part_name(doc, on.clone()) == Some(part.as_str())
            && attr(doc, on, VARIANT) == Some(&AttrValue::Int(variant))
            // Not one the user has since reshaped.
            && doc.def_members(*def).is_some_and(|members| {
                let [only] = members[..] else { return false };
                doc.object(only).is_some_and(|o| {
                    o.faces().len() == solid.faces.len()
                        && o.vertices().len() == solid.positions.len()
                        && o.vertices().values().all(|v| {
                            solid.positions.iter().any(|p| {
                                // A corner is the sum of a few sizes, each off by
                                // up to `IN_PLANE`; at most 2.7 of it for a balcony.
                                (v.position - Point3::new(p[0], p[1], p[2])).length()
                                    <= 3.0 * IN_PLANE
                            })
                        })
                })
            })
    };
    doc.component_ids().into_iter().find(same)
}

fn namespace(entries: Vec<(&str, AttrValue)>) -> kernel::AttrDict {
    let mut attrs = kernel::AttrDict::default();
    let ns = attrs.entry(NS.to_string()).or_default();
    for (key, value) in entries {
        ns.insert(key.into(), value);
    }
    attrs
}

/// A new instance of `source` at `pose`, at the top level.
fn put(doc: &mut Document, source: Source, pose: Transform) -> Result<InstanceId, EditError> {
    let (part, solid, def) = match source {
        Source::Same(def) => (None, None, Some(def)),
        Source::New(part) => {
            let solid = part_solid(&part)?;
            let def = find_def(doc, &part, &solid);
            (Some(part), Some(solid), def)
        }
    };
    let name = match (&part, def) {
        (Some(part), _) => part.as_str().to_owned(),
        (None, Some(def)) => part_name(doc, EntityRef::Component(def))
            .ok_or(EditError::OutOfScope)?
            .to_owned(),
        (None, None) => return Err(EditError::OutOfScope),
    };
    let mark = AttrValue::Text(name);
    if let Some(def) = def {
        let (i, _) = doc.place_instance(def, pose).map_err(kernel_err)?;
        doc.attr_set(AttrTarget::Entity(EntityRef::Instance(i)), NS, PART, mark)
            .map_err(kernel_err)?;
        return Ok(i);
    }
    let (Some(part), Some(solid)) = (part, solid) else {
        return Err(EditError::OutOfScope);
    };
    let n = solid.faces.len();
    let recipe = MeshRecipe {
        name: String::new(),
        positions: solid
            .positions
            .iter()
            .map(|p| Point3::new(p[0], p[1], p[2]))
            .collect(),
        faces: solid.faces,
        face_materials: vec![NO_MATERIAL; n],
        face_uv_frames: vec![None; n],
        face_holes: solid.face_holes,
        base_material: NO_MATERIAL,
        tags: Vec::new(),
        extra: MeshExtra::default(),
    };
    let (variant, sizes) = encode(&part);
    let sizes = sizes.into_iter().map(AttrValue::Float).collect();
    let mut scene = ImportScene {
        geo: None,
        materials: Vec::new(),
        defs: vec![DefRecipe {
            locked: false,
            name: None,
            children: vec![ImportNode::Mesh(recipe)],
        }],
        roots: vec![ImportNode::Instance {
            def: 0,
            pose,
            name: None,
            tags: Vec::new(),
            hidden: false,
            key: Some(0),
        }],
        guides: Vec::new(),
        tags: Vec::new(),
        camera: None,
        scenes: Vec::new(),
        section: None,
        view_style: None,
        extra: Default::default(),
    };
    scene.extra.attrs = vec![
        (
            ImportAttrTarget::Def(0),
            namespace(vec![
                (PART, mark.clone()),
                (VARIANT, AttrValue::Int(variant)),
                (SIZES, AttrValue::List(sizes)),
            ]),
        ),
        (ImportAttrTarget::Node(0), namespace(vec![(PART, mark)])),
    ];
    let (report, _) = doc.ingest(scene, Vec::new()).map_err(kernel_err)?;
    match report.keys.get(&0).map(Vec::as_slice) {
        Some([NodeId::Instance(i)]) if report.watertight == 1 && report.skipped.is_empty() => {
            Ok(*i)
        }
        _ => Err(EditError::Unsupported("error.part_small")),
    }
}

/// Carries out `ops` on the parts of the solid `solid`.
pub(crate) fn apply(
    doc: &mut Document,
    solid: ObjectId,
    ops: Vec<PartOp>,
) -> Result<Vec<InstanceId>, EditError> {
    let mut new = Vec::new();
    for op in ops {
        match op {
            PartOp::Shift(i, by) => {
                doc.transform_instance(i, &Transform::translation(by))
                    .map_err(kernel_err)?;
            }
            PartOp::Delete(i) => {
                doc.delete_node(NodeId::Instance(i)).map_err(kernel_err)?;
            }
            PartOp::Put(source, pose, tags) => {
                let i = put(doc, source, pose)?;
                for tag in tags {
                    doc.add_node_tag(NodeId::Instance(i), tag)
                        .map_err(kernel_err)?;
                }
                new.push(i);
            }
        }
    }
    if !new.is_empty() {
        let nodes: Vec<NodeId> = new.iter().copied().map(NodeId::Instance).collect();
        join_building(doc, solid, &nodes)?;
        lods::raise_to_lod3(doc, solid)?;
    }
    Ok(new)
}

/// The op that puts the definition `def` in `o` as it sits at `pose` in another
/// opening of the same wall: moved over, so that a scaled frame stays scaled.
pub(crate) fn move_in(
    def: ComponentId,
    pose: Transform,
    o: &OpeningRef,
    inward: Vec3,
    tags: Vec<Vec<String>>,
) -> PartOp {
    let by = back_of(o, inward) - pose.apply_point(Point3::ORIGIN);
    let pose = pose.then(&Transform::translation(by));
    PartOp::Put(Source::Same(def), pose, tags)
}

/// The op that puts `source` in `o`, whose wall has the inward normal `inward`.
pub(crate) fn put_in(
    source: Source,
    o: &OpeningRef,
    inward: Vec3,
    tags: Vec<Vec<String>>,
) -> Result<PartOp, EditError> {
    let place = PartPlace {
        tile: o.tile,
        object: Some(o.object),
        at: back_of(o, inward),
        outward: inward * -1.0,
    };
    Ok(PartOp::Put(source, place.pose()?, tags))
}

/// What the parts in `o` are, to put their like in another opening: the same
/// definition, pose (with its scale) and tags.
pub(crate) fn copies_of(
    doc: &Document,
    o: &OpeningRef,
    inward: Vec3,
) -> Vec<(ComponentId, Transform, Vec<Vec<String>>)> {
    parts_in(doc, o, inward)
        .into_iter()
        .filter_map(|i| {
            Some((
                doc.instance_def(i)?,
                doc.instance_pose(i)?,
                doc.node_tags(NodeId::Instance(i)).to_vec(),
            ))
        })
        .collect()
}

/// The parts the frames or leaves in `o` are built from, and their tags.
pub(crate) fn builds_in(
    doc: &Document,
    o: &OpeningRef,
    inward: Vec3,
) -> Vec<(Part, Vec<Vec<String>>)> {
    copies_of(doc, o, inward)
        .into_iter()
        .filter_map(|(def, _, tags)| Some((decode_filling(doc, def)?, tags)))
        .collect()
}

/// [`sized`] for a part kept through a resize.
pub(crate) fn refit(part: Part, o: &OpeningRef) -> Result<Source, EditError> {
    sized(part, o).map(Source::New)
}

impl Scene {
    /// Whether `object` is in a building group, closed or open: Roof and Solid
    /// Tools take a solid on its own only.
    pub fn in_building(&self, tile: TileKey, object: ObjectId) -> bool {
        self.project.tiles.get(&tile).is_some_and(|doc| {
            let node = NodeId::Object(object);
            (session_in_building(doc) && in_scope(doc, node))
                || doc.node_parent(node).is_some_and(|g| is_building(doc, g))
        })
    }

    /// Whether `node` is a building group, or one is open.
    pub(crate) fn is_building_node(&self, tile: TileKey, node: NodeId) -> bool {
        matches!(node, NodeId::Group(g)
            if self.project.tiles.get(&tile).is_some_and(|doc| is_building(doc, g)))
    }

    /// The face under `ray` for the Window, Door and Component tools and for
    /// selecting openings: [`Scene::editable_face`], and also the faces of
    /// solids in closed building groups. A frame or leaf counts as the back of
    /// the opening it is in.
    pub fn openable_face(&mut self, ray: &PickRay) -> Option<FaceHit> {
        let hit = self.pick_face(ray)?;
        let hit = match hit.source.instance {
            Some(i) => self.behind(hit, i)?,
            None => hit,
        };
        self.openable(hit.tile, hit.source.object).ok()?;
        Some(hit)
    }

    /// The hit on the back face of the opening the part `i` fills.
    fn behind(&self, hit: FaceHit, i: InstanceId) -> Option<FaceHit> {
        let doc = self.project.tiles.get(&hit.tile)?;
        let kind = match part_name(doc, EntityRef::Instance(i))? {
            "window_frame" => OpeningKind::Window,
            "door_leaf" => OpeningKind::Door,
            _ => return None,
        };
        let solids = building_members(doc, NodeId::Instance(i))
            .into_iter()
            .filter_map(|n| match n {
                NodeId::Object(o) => Some(o),
                _ => None,
            });
        for object in solids {
            for o in self.openings_of(hit.tile, object, kind) {
                // `None` for a hidden solid, such as another LOD in the same place.
                let Some(inward) = self.wall_inward(&o) else {
                    continue;
                };
                if fills(doc, i, kind, back_of(&o, inward), inward * -1.0) {
                    let mut at = hit;
                    at.source.object = object;
                    at.source.instance = None;
                    at.source.element = ElementRef::Face(o.back);
                    return Some(at);
                }
            }
        }
        None
    }

    /// Every opening of `kind` in a solid.
    fn openings_of(&self, tile: TileKey, object: ObjectId, kind: OpeningKind) -> Vec<OpeningRef> {
        let doc = self.project.tiles.get(&tile);
        let Some(solid) = doc.and_then(|d| d.object(object)) else {
            return Vec::new();
        };
        let faces: Vec<FaceId> = solid.faces().keys().collect();
        faces
            .into_iter()
            .filter_map(|f| {
                let hit = FaceHit {
                    tile,
                    source: inference::SnapSource {
                        object,
                        element: ElementRef::Face(f),
                        instance: None,
                    },
                    depth: 0.0,
                };
                self.opening_at(&hit)
            })
            .filter(|o| o.spec.kind == kind)
            .collect()
    }

    /// The solid a part may go on now.
    fn part_solid_at(&self, tile: TileKey, id: ObjectId) -> Result<&kernel::Object, EditError> {
        self.openable(tile, id).map_err(|e| match e {
            EditError::Unsupported("error.opening_in_component") => {
                EditError::Unsupported("error.part_in_component")
            }
            EditError::Unsupported("error.opening_wall") => FACE,
            other => other,
        })
    }

    /// Where `part` goes on the face of `hit`, `at` being the point aimed at
    /// (project-local): wall parts on a flat vertical wall, at `at` pushed onto
    /// it (a cornice in the middle of the wall); a column on a level face
    /// looking up.
    pub fn part_place(
        &self,
        hit: &FaceHit,
        at: Point3,
        part: &Part,
    ) -> Result<PartPlace, EditError> {
        let ElementRef::Face(face) = hit.source.element else {
            return Err(FACE);
        };
        if hit.source.instance.is_some() {
            return Err(EditError::Unsupported("error.part_in_component"));
        }
        // Those go in an opening: `opening_part`.
        if matches!(part, Part::WindowFrame { .. } | Part::DoorLeaf { .. }) {
            return Err(EditError::Unsupported("error.part_kind"));
        }
        let (tile, id) = (hit.tile, hit.source.object);
        let object = self.part_solid_at(tile, id)?;
        let c = tile.center();
        let p = Point3::new(at.x - c[0], at.y - c[1], at.z - c[2]);
        let (at, outward) = if matches!(part, Part::Column { .. }) {
            let plane = object.faces().get(face).ok_or(FACE)?.plane;
            let n = plane.normal();
            let level =
                n.z > 0.0 && n.cross(Vec3::new(0.0, 0.0, 1.0)).length() < tol::NORMAL_DIRECTION;
            if !level {
                return Err(FACE);
            }
            (Point3::new(p.x, p.y, plane.point().z), OUT)
        } else {
            let doc = self.project.tiles.get(&tile).ok_or(FACE)?;
            // The back of a window is no wall.
            if is_opening_back(doc, id, face) {
                return Err(FACE);
            }
            let wall = self.wall_span(object, face).ok_or(FACE)?;
            let u = if matches!(part, Part::Cornice { .. }) {
                0.5 * (wall.low + wall.high)
            } else {
                (p - wall.origin).dot(wall.u)
            };
            let q = wall.origin + wall.u * u;
            (Point3::new(q.x, q.y, p.z), wall.outward)
        };
        let place = PartPlace {
            tile,
            object: Some(id),
            at,
            outward,
        };
        place.pose()?;
        Ok(place)
    }

    /// The width of the wall of `hit`, for a cornice along all of it.
    pub fn wall_width(&self, hit: &FaceHit) -> Option<f64> {
        let ElementRef::Face(face) = hit.source.element else {
            return None;
        };
        if hit.source.instance.is_some() {
            return None;
        }
        let object = self.openable(hit.tile, hit.source.object).ok()?;
        let doc = self.project.tiles.get(&hit.tile)?;
        if is_opening_back(doc, hit.source.object, face) {
            return None;
        }
        let wall = self.wall_span(object, face)?;
        Some(wall.high - wall.low)
    }

    /// The pose of `part` at `place`, and its solid, if it is within reach.
    fn planned_part(
        &self,
        place: &PartPlace,
        part: &Part,
    ) -> Result<(Transform, wangungis_lod::Polyhedron), EditError> {
        let pose = place.pose()?;
        let solid = part_solid(part)?;
        let points: Vec<Point3> = solid
            .positions
            .iter()
            .map(|p| pose.apply_point(Point3::new(p[0], p[1], p[2])))
            .collect();
        check_reach_3d(place.tile, &points)?;
        Ok((pose, solid))
    }

    /// Adds `part` at `place`, as one undo step. On a solid it joins the
    /// solid's building group, made around the solid if there is none yet.
    pub fn add_part(&mut self, place: &PartPlace, part: &Part) -> Result<NodeId, EditError> {
        match place.object {
            Some(id) => {
                self.part_solid_at(place.tile, id)?;
                self.check_highest_lod(place.tile, id)?;
            }
            None => {
                if !matches!(part, Part::Column { .. }) {
                    return Err(FACE);
                }
                self.check_tile(place.tile)?;
                // It would become part of the open definition.
                if self
                    .session()
                    .is_some_and(|(_, open)| open.iter().any(|n| matches!(n, NodeId::Instance(_))))
                {
                    return Err(EditError::Unsupported("error.part_in_component"));
                }
            }
        }
        let (pose, _) = self.planned_part(place, part)?;
        let made = self.edit_parts(place.tile, "Add part", |doc| match place.object {
            Some(solid) => apply(
                doc,
                solid,
                vec![PartOp::Put(Source::New(*part), pose, Vec::new())],
            )?
            .pop()
            .ok_or(EditError::OutOfScope),
            None => put(doc, Source::New(*part), pose),
        })?;
        Ok(NodeId::Instance(made))
    }

    /// Where the frame or leaf `part` goes in `o`, and `part` sized to it.
    pub fn opening_part(
        &self,
        o: &OpeningRef,
        part: &Part,
    ) -> Result<(PartPlace, Part), EditError> {
        let now = self
            .opening_now(o)
            .ok_or(EditError::Unsupported("error.opening_changed"))?;
        let inward = self.wall_inward(&now).ok_or(FACE)?;
        let place = PartPlace {
            tile: now.tile,
            object: Some(now.object),
            at: back_of(&now, inward),
            outward: inward * -1.0,
        };
        Ok((place, sized(*part, &now)?))
    }

    /// Fits the frame or leaf `part`, sized to each opening, into `o`, or with
    /// `all` into every opening of its kind in the solid. It replaces what is
    /// there. One undo step; one refused is all refused. Returns how many.
    pub fn fit_opening_parts(
        &mut self,
        o: &OpeningRef,
        part: &Part,
        all: bool,
    ) -> Result<usize, EditError> {
        let now = self
            .opening_now(o)
            .ok_or(EditError::Unsupported("error.opening_changed"))?;
        self.check_highest_lod(now.tile, now.object)?;
        let targets = if all {
            self.openings_of(now.tile, now.object, now.spec.kind)
        } else {
            vec![now]
        };
        let mut ops = Vec::new();
        for o in &targets {
            let (place, part) = self.opening_part(o, part)?;
            let (pose, _) = self.planned_part(&place, &part)?;
            let inward = place.outward * -1.0;
            let doc = self.project.tiles.get(&o.tile).ok_or(FACE)?;
            ops.extend(parts_in(doc, o, inward).into_iter().map(PartOp::Delete));
            ops.push(PartOp::Put(Source::New(part), pose, Vec::new()));
        }
        self.edit_parts(now.tile, "Fit parts", |doc| apply(doc, now.object, ops))?;
        Ok(targets.len())
    }

    /// The edges of `part` at `place`, project-local, for the hover ghost.
    pub fn ghost_lines(
        &self,
        place: &PartPlace,
        part: &Part,
    ) -> Result<Vec<(Point3, Point3)>, EditError> {
        let (pose, solid) = self.planned_part(place, part)?;
        let c = place.tile.center();
        let points: Vec<Point3> = solid
            .positions
            .iter()
            .map(|p| {
                let q = pose.apply_point(Point3::new(p[0], p[1], p[2]));
                Point3::new(q.x + c[0], q.y + c[1], q.z + c[2])
            })
            .collect();
        let rings = solid.faces.iter().chain(solid.face_holes.iter().flatten());
        // Each edge once: the two faces on it run it opposite ways.
        Ok(rings
            .flat_map(|r| (0..r.len()).map(move |k| (r[k], r[(k + 1) % r.len()])))
            .filter(|(a, b)| a < b)
            .map(|(a, b)| (points[a], points[b]))
            .collect())
    }

    /// Runs `edit` on the document of `key` as ONE undo step. On an error the
    /// document is as before, redo included.
    pub(crate) fn edit_parts<T>(
        &mut self,
        key: TileKey,
        label: &str,
        edit: impl FnOnce(&mut Document) -> Result<T, EditError>,
    ) -> Result<T, EditError> {
        let doc = self.project.tile_mut(key)?;
        // A snapshot, so that a failure leaves the redo stack as well.
        // ponytail: it clones the tile, as `delete_selection` does again; a
        // lighter bracket needs the kernel.
        let before = doc.begin_transaction();
        match edit(doc) {
            Ok(made) => {
                let meta = CompoundMeta {
                    coalesce: None,
                    label: label.into(),
                    origin: HistoryOrigin::User,
                };
                doc.commit_transaction(before, meta).map_err(kernel_err)?;
                self.record(key);
                Ok(made)
            }
            Err(e) => {
                doc.abort_transaction(before);
                Err(e)
            }
        }
    }
}
