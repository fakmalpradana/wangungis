//! Several levels of detail in one building group (spec v0.4 LOD3, section 4).
//! Each is a solid with `wangungis.lod_rep`; one is shown, the others are
//! user-hidden. The parts follow the highest (`scene::project::node_visible`).

use std::collections::BTreeSet;

use kernel::{AttrTarget, AttrValue, Document, EntityRef, GroupId, NodeId, ObjectId, Vec3};
use wangungis_lod::semantics::WALL_MAX_Z;
use wangungis_lod::{RoofKind, Surface};
use wangungis_scene::NS;
use wangungis_scene::project::{TileKey, lod_rep, node_visible};

use crate::building::{attr, building_members, is_building, join_building, part_name};
use crate::deform::mesh_from;
use crate::generalize::{to_lod1, to_lod2};
use crate::part::{move_scene, paint_like};
use crate::{
    EditError, IN_PLANE, Scene, add_solid, check_reach_3d, face_label, kernel_err, poly_scene,
    single_solid,
};

/// The levels a building has, and the one shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuildingLods {
    /// LOD 1, 2 and 3.
    pub present: [bool; 3],
    pub shown: u8,
}

const NOTHING: EditError = EditError::Unsupported("error.lod_nothing");
const MISSING: EditError = EditError::Unsupported("error.lod_missing");
const NOT_SOLID: EditError = EditError::Unsupported("error.lod_open");

pub(crate) use crate::building::session_in_building;

/// Whether anything of `node` belongs to a building: it has a level, a roof or an
/// opening, or sits in a building group, however deep in groups and components.
pub(crate) fn built(doc: &Document, node: NodeId) -> bool {
    let inside = |n: NodeId| {
        std::iter::successors(doc.node_parent(n), |&g| doc.node_parent(NodeId::Group(g)))
            .any(|g| is_building(doc, g))
    };
    let marked = |o: ObjectId| {
        let on = EntityRef::Object(o);
        ["lod", "lod_rep", "roof"]
            .iter()
            .any(|key| attr(doc, on.clone(), key).is_some())
            || matches!(attr(doc, on, "class"), Some(AttrValue::Text(c)) if c == "Building")
            || inside(NodeId::Object(o))
            // A window or door makes it LOD 3, with nothing else said.
            || doc.object(o).is_some_and(|solid| {
                solid.faces().keys().any(|f| {
                    matches!(
                        face_label(doc, o, f),
                        Some(Surface::Window | Surface::Door)
                    )
                })
            })
    };
    let placed = doc.leaf_instances_under(node).into_iter().any(|i| {
        inside(NodeId::Instance(i))
            || doc.instance_def(i).is_some_and(|def| {
                doc.expanded_def_placements(def)
                    .into_iter()
                    .any(|(o, _)| marked(o))
            })
    });
    let grouped = matches!(node, NodeId::Group(g) if is_building(doc, g));
    grouped || placed || doc.leaf_objects_under(node).into_iter().any(marked)
}

/// The building `node` is or is in: its group, if it has one yet, and its
/// solids. `None` with a group or component open.
fn building(doc: &Document, node: NodeId) -> Option<(Option<GroupId>, Vec<ObjectId>)> {
    if !doc.session_stack().is_empty() || session_in_building(doc) {
        return None;
    }
    let group = match node {
        NodeId::Group(g) => Some(g),
        NodeId::Object(_) => doc.node_parent(node),
        NodeId::Instance(_) => return None,
    };
    match group {
        Some(g) => {
            let solids: Vec<ObjectId> = doc
                .group_members(g)
                .filter(|_| is_building(doc, g))?
                .into_iter()
                .filter_map(|n| match n {
                    NodeId::Object(o) => Some(o),
                    _ => None,
                })
                .collect();
            (!solids.is_empty()).then_some((group, solids))
        }
        None => {
            let NodeId::Object(o) = node else { return None };
            doc.top_level_nodes()
                .contains(&node)
                .then(|| (None, vec![o]))
        }
    }
}

/// The level of detail `object` has as it is, `group` being its building.
fn level(doc: &Document, group: Option<GroupId>, object: ObjectId) -> u8 {
    let open = |f| {
        matches!(
            face_label(doc, object, f),
            Some(Surface::Window | Surface::Door)
        )
    };
    let has_parts = group
        .and_then(|g| doc.group_members(g))
        .is_some_and(|members| {
            members.iter().any(|n| {
                matches!(n, NodeId::Instance(i)
                    if part_name(doc, EntityRef::Instance(*i)).is_some())
            })
        });
    let has_openings = doc
        .object(object)
        .is_some_and(|o| o.faces().keys().any(open));
    if has_openings || has_parts {
        return 3;
    }
    let on = EntityRef::Object(object);
    let explicit = match attr(doc, on.clone(), "lod") {
        Some(AttrValue::Int(n)) => Some(*n),
        _ => None,
    };
    let roof = match attr(doc, on, "roof") {
        Some(AttrValue::Text(s)) => Some(s.as_str()),
        _ => None,
    };
    let lod = wangungis_lod::lod_of(explicit, roof.filter(|r| RoofKind::parse(r).is_some()));
    // A solid from anywhere, with nothing said about it: a top that is not one
    // level is a roof.
    if lod == 1 && unsaid(doc, object) && uneven_top(doc, object) {
        2
    } else {
        lod
    }
}

/// Neither a level nor a roof is written on `object`.
fn unsaid(doc: &Document, object: ObjectId) -> bool {
    ["lod", "roof"]
        .iter()
        .all(|key| attr(doc, EntityRef::Object(object), key).is_none())
}

/// Whether what faces up is not all at one height.
fn uneven_top(doc: &Document, object: ObjectId) -> bool {
    let Some(solid) = doc.object(object) else {
        return false;
    };
    let (low, high) = solid
        .faces()
        .values()
        .filter(|f| f.plane.normal().z > WALL_MAX_Z)
        .flat_map(|f| solid.loop_positions(f.outer_loop))
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), p| {
            (low.min(p.z), high.max(p.z))
        });
    high - low > IN_PLANE
}

/// The solid the lower levels are made of: that of the highest `lod_rep`, else
/// of the highest level.
fn source_of(doc: &Document, group: Option<GroupId>, solids: &[ObjectId]) -> Option<ObjectId> {
    // `max_by_key` keeps the last of equals: reversed, the first.
    solids.iter().rev().copied().max_by_key(|&o| {
        let rep = lod_rep(doc, o);
        (rep.is_some(), rep.unwrap_or_else(|| level(doc, group, o)))
    })
}

fn reps(doc: &Document, solids: &[ObjectId]) -> Vec<(u8, ObjectId)> {
    let mut reps: Vec<(u8, ObjectId)> = solids
        .iter()
        .filter_map(|&o| Some((lod_rep(doc, o)?, o)))
        .collect();
    // Stable: of equals the first member stays first, as in `source_of`.
    reps.sort_by_key(|r| r.0);
    reps
}

/// The highest of `reps` that is not user-hidden.
fn shown(doc: &Document, reps: &[(u8, ObjectId)]) -> Option<u8> {
    reps.iter()
        .rev()
        .find(|&&(_, o)| !doc.node_user_hidden(NodeId::Object(o)))
        .map(|r| r.0)
}

/// How many of `reps` are not user-hidden.
fn visible(doc: &Document, reps: &[(u8, ObjectId)]) -> usize {
    reps.iter()
        .filter(|r| !doc.node_user_hidden(NodeId::Object(r.1)))
        .count()
}

/// Shows the solid of `lod` and hides the others.
fn show(doc: &mut Document, reps: &[(u8, ObjectId)], lod: u8) {
    let first = reps.iter().find(|r| r.0 == lod).map(|r| r.1);
    for &(_, o) in reps {
        doc.set_node_user_hidden(NodeId::Object(o), Some(o) != first);
    }
}

/// An opening or a part on `solid`, the top level of its building, makes that
/// level a LOD 3: below it they would be written as wall (spec 4). One without
/// `lod_rep` stays without.
pub(crate) fn raise_to_lod3(doc: &mut Document, solid: ObjectId) -> Result<(), EditError> {
    let Some(own) = lod_rep(doc, solid) else {
        return Ok(());
    };
    if own < 3 && highest_rep(doc, solid) <= Some(own) {
        let on = AttrTarget::Entity(EntityRef::Object(solid));
        doc.attr_set(on, NS, "lod_rep", AttrValue::Int(3))
            .map_err(kernel_err)?;
    }
    Ok(())
}

/// The highest `lod_rep` in the building of `object`, open or closed.
fn highest_rep(doc: &Document, object: ObjectId) -> Option<u8> {
    building_members(doc, NodeId::Object(object))
        .into_iter()
        .filter_map(|n| match n {
            NodeId::Object(o) => lod_rep(doc, o),
            _ => None,
        })
        .max()
}

/// The buildings of a tile with more than one level, and what each shows.
pub(crate) type State = Option<Vec<(GroupId, Vec<(u8, ObjectId)>, Option<u8>)>>;

/// `None` with a group or component open, where Hew hides the group itself.
pub(crate) fn state(doc: &Document) -> State {
    if !doc.session_stack().is_empty() {
        return None;
    }
    // Buildings may sit in ordinary groups, at any depth.
    let mut nodes = doc.top_level_nodes();
    let mut found = Vec::new();
    while let Some(node) = nodes.pop() {
        let NodeId::Group(g) = node else { continue };
        nodes.extend(doc.group_members(g).unwrap_or_default());
        if let Some((_, solids)) = building(doc, node) {
            let reps = reps(doc, &solids);
            if !reps.is_empty() {
                let shown = shown(doc, &reps);
                found.push((g, reps, shown));
            }
        }
    }
    Some(found)
}

/// What is hidden is view state, which undo and redo leave as it is: after
/// them, a building whose levels changed shows exactly one of them again.
pub(crate) fn settle(doc: &mut Document, before: State) {
    // The step closed the last open group.
    let Some(before) = before else {
        return surface(doc);
    };
    let Some(after) = state(doc) else {
        return;
    };
    // A solid that is no level any more was perhaps hidden as one.
    for &(_, o) in before.iter().flat_map(|b| &b.1) {
        if doc.object(o).is_some() && lod_rep(doc, o).is_none() {
            doc.set_node_user_hidden(NodeId::Object(o), false);
        }
    }
    for (g, reps, _) in after {
        let old = before.iter().find(|b| b.0 == g);
        if old.is_some_and(|b| b.1 == reps) || visible(doc, &reps) == 1 {
            continue;
        }
        let want = old
            .and_then(|b| b.2)
            .filter(|&lod| reps.iter().any(|r| r.0 == lod))
            .or_else(|| reps.last().map(|r| r.0));
        if let Some(lod) = want {
            show(doc, &reps, lod);
        }
    }
}

/// Hew's copies come out all visible: what is hidden inside a copied group (the
/// levels and parts of a building, at any depth) is hidden in the copy too.
/// `copies` as `duplicate_nodes_array` returns them: every source's first copy,
/// then every second one, and so on.
pub(crate) fn keep_hidden(doc: &mut Document, sources: &[NodeId], copies: &[NodeId]) {
    let mut pairs: Vec<(NodeId, NodeId)> = sources
        .iter()
        .copied()
        .cycle()
        .zip(copies.iter().copied())
        .collect();
    while let Some((from, to)) = pairs.pop() {
        let (NodeId::Group(a), NodeId::Group(b)) = (from, to) else {
            continue;
        };
        let members = |g| doc.group_members(g).unwrap_or_default();
        // A copy lists its members in the order of its source.
        let inside: Vec<(NodeId, NodeId)> = members(a).into_iter().zip(members(b)).collect();
        for (from, to) in inside {
            doc.set_node_user_hidden(to, doc.node_user_hidden(from));
            pairs.push((from, to));
        }
    }
}

/// Once no group is open any more: a building shows exactly one level again, the
/// highest one left if its shown level was deleted inside.
pub(crate) fn surface(doc: &mut Document) {
    for (_, reps, shown) in state(doc).into_iter().flatten() {
        if visible(doc, &reps) != 1
            && let Some(lod) = shown.or(reps.last().map(|r| r.0))
        {
            show(doc, &reps, lod);
        }
    }
}

impl Scene {
    /// The levels of the building `node` is (a building group, or a solid in
    /// one or on its own). `None` for anything else, or with a group open.
    pub fn building_lods(&self, tile: TileKey, node: NodeId) -> Option<BuildingLods> {
        let doc = self.project.tiles.get(&tile)?;
        let (group, solids) = building(doc, node)?;
        let reps = reps(doc, &solids);
        let mut present = [false; 3];
        for &(rep, _) in &reps {
            present[usize::from(rep - 1)] = true;
        }
        let shown = match shown(doc, &reps).or_else(|| reps.last().map(|r| r.0)) {
            Some(lod) => lod,
            None => {
                let lod = level(doc, group, source_of(doc, group, &solids)?);
                present[usize::from(lod - 1)] = true;
                lod
            }
        };
        Some(BuildingLods { present, shown })
    }

    /// Makes LOD 2 (from a LOD 3) and LOD 1 of the building of `node`, in the
    /// place of older ones, as one undo step. A solid on its own gets its
    /// building group. The highest is shown.
    pub fn make_lower_lods(
        &mut self,
        tile: TileKey,
        node: NodeId,
    ) -> Result<BuildingLods, EditError> {
        if self.session().is_some() {
            return Err(EditError::OutOfScope);
        }
        let doc = self.project.tiles.get(&tile).ok_or(EditError::OutOfScope)?;
        let (group, solids) = building(doc, node).ok_or(NOT_SOLID)?;
        let top = group.map_or(node, NodeId::Group);
        if !node_visible(doc, top) {
            return Err(EditError::OutOfScope);
        }
        let source = source_of(doc, group, &solids).ok_or(NOT_SOLID)?;
        let object = doc.object(source).ok_or(NOT_SOLID)?;
        single_solid(object).map_err(|_| NOT_SOLID)?;
        let mut top_lod = level(doc, group, source);
        let mesh = mesh_from(object).map_err(|_| NOT_SOLID)?;
        // LOD 2 as a mesh, and LOD 1 from it.
        let labelled = |f| {
            matches!(
                face_label(doc, source, f),
                Some(Surface::Window | Surface::Door)
            )
        };
        let mut filled = None;
        if top_lod < 3 && unsaid(doc, source) {
            // Shallow recesses nobody labelled are the openings of a LOD 3.
            // Looked for here only: `building_lods` runs every frame.
            // One that cannot be filled is the shape of the solid.
            let flat = to_lod2(&mesh, |_| false).ok();
            if let Some(flat) = flat.filter(|f| f.faces.len() < mesh.faces.len()) {
                (top_lod, filled) = (3, Some(flat));
            }
        }
        if top_lod == 1 {
            return Err(NOTHING);
        }
        let old: Vec<NodeId> = reps(doc, &solids)
            .into_iter()
            .filter(|r| r.1 != source)
            .map(|r| NodeId::Object(r.1))
            .collect();
        let flat = match filled {
            Some(flat) => flat,
            None if top_lod == 3 => to_lod2(&mesh, labelled)?,
            None => mesh,
        };
        let overhang = matches!(
            attr(doc, EntityRef::Object(source), "roof_overhang"),
            Some(AttrValue::Float(o)) if *o > 0.0
        );
        let (rings, z0, z1) = to_lod1(&flat, overhang)?;
        let block = wangungis_lod::roof_solid_polygon(&rings, z0, z1, RoofKind::Flat, 0.0, 0.0)
            .map_err(|_| EditError::Unsupported("error.lod_footprint"))?;
        let points: Vec<_> = block
            .positions
            .iter()
            .map(|p| kernel::Point3::new(p[0], p[1], p[2]))
            .collect();
        check_reach_3d(tile, &points)?;

        let mut ns = doc
            .attr_get(&AttrTarget::Entity(EntityRef::Object(source)))
            .ok()
            .flatten()
            .and_then(|d| d.get(NS))
            .cloned()
            .unwrap_or_default();
        ns.remove("roof");
        ns.remove("roof_overhang");
        ns.insert("lod".into(), AttrValue::Int(1));
        ns.insert(
            "attr.lod1_height".into(),
            AttrValue::Text("mean_roof".into()),
        );
        let mut attrs = kernel::AttrDict::default();
        attrs.insert(NS.to_string(), ns);
        let tags = doc.node_tags(NodeId::Object(source)).to_vec();
        let name = doc.object_name(source).map(str::to_owned);
        let lod1 = poly_scene(&block, "LOD1", attrs, tags);
        let lod2 = (top_lod == 3).then(|| {
            let still = Vec3::new(0.0, 0.0, 0.0);
            let from = flat.from.clone();
            let moved = BTreeSet::new();
            // An opening that could not be filled keeps its shape, not its label.
            let bare: Vec<bool> = from.iter().map(|&f| labelled(f)).collect();
            let scene = move_scene(doc, source, object, &moved, still, flat, false);
            (scene, from, bare)
        });

        self.edit_parts(tile, "Lower LODs", |doc| {
            if !old.is_empty() {
                doc.delete_selection(&old, &[], &[]).map_err(kernel_err)?;
            }
            let mut made = vec![(1, add_solid(doc, name.clone(), lod1)?.0)];
            if let Some((scene, from, bare)) = lod2 {
                let (id, faces) = add_solid(doc, name, scene)?;
                paint_like(doc, source, id, &faces, &from)?;
                for (&face, bare) in faces.iter().zip(bare) {
                    if bare {
                        doc.paint_face(id, face, None).map_err(kernel_err)?;
                    }
                }
                made.push((2, id));
            }
            let nodes: Vec<NodeId> = made.iter().map(|m| NodeId::Object(m.1)).collect();
            join_building(doc, source, &nodes)?;
            made.push((top_lod, source));
            for (lod, o) in made {
                let on = AttrTarget::Entity(EntityRef::Object(o));
                doc.attr_set(on.clone(), NS, "lod_rep", AttrValue::Int(lod.into()))
                    .map_err(kernel_err)?;
                if lod == 2 {
                    doc.attr_set(on, NS, "lod", AttrValue::Int(2))
                        .map_err(kernel_err)?;
                }
            }
            Ok(())
        })?;
        self.show_lod(tile, NodeId::Object(source), top_lod)?;
        self.building_lods(tile, NodeId::Object(source))
            .ok_or(MISSING)
    }

    /// Shows the solid of `lod` in the building of `node`. View state: no undo
    /// step.
    pub fn show_lod(&mut self, tile: TileKey, node: NodeId, lod: u8) -> Result<(), EditError> {
        if self.session().is_some() {
            return Err(EditError::OutOfScope);
        }
        let now = self.building_lods(tile, node).ok_or(MISSING)?;
        if !(1..=3).contains(&lod) || !now.present[usize::from(lod - 1)] {
            return Err(MISSING);
        }
        let doc = self.project.tiles.get_mut(&tile).ok_or(MISSING)?;
        let reps = building(doc, node).map_or_else(Vec::new, |(_, s)| reps(doc, &s));
        if !reps.is_empty() {
            show(doc, &reps, lod);
            self.touch(tile);
        }
        Ok(())
    }

    /// [`Scene::show_lod`] for every building; `None` is the highest of each.
    /// One without that level keeps what it shows.
    pub fn show_lod_all(&mut self, lod: Option<u8>) {
        if self.session().is_some() {
            return;
        }
        let mut changed = Vec::new();
        for (&tile, doc) in &mut self.project.tiles {
            for (_, reps, _) in state(doc).into_iter().flatten() {
                let want = match lod {
                    Some(lod) => Some(lod).filter(|l| reps.iter().any(|r| r.0 == *l)),
                    None => reps.last().map(|r| r.0),
                };
                let visible: Vec<u8> = reps
                    .iter()
                    .filter(|r| !doc.node_user_hidden(NodeId::Object(r.1)))
                    .map(|r| r.0)
                    .collect();
                if let Some(want) = want
                    && visible != [want]
                {
                    show(doc, &reps, want);
                    changed.push(tile);
                }
            }
        }
        for tile in changed {
            self.touch(tile);
        }
    }

    /// A part or an opening belongs to the highest level: a part put on a lower one
    /// would vanish at once.
    pub(crate) fn check_highest_lod(
        &self,
        tile: TileKey,
        object: ObjectId,
    ) -> Result<(), EditError> {
        let doc = self.project.tiles.get(&tile).ok_or(EditError::OutOfScope)?;
        let own = lod_rep(doc, object);
        if own.is_some() && own < highest_rep(doc, object) {
            return Err(EditError::Unsupported("error.part_lower_lod"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
