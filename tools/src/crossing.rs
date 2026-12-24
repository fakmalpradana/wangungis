//! Crossings of lines that Hew saw in different scenes (cells, tiles, or the
//! drawing axes). Each pair is resolved by Hew itself, in a scratch scene that
//! holds only the two lines, so aperture, tolerance, lock and drawing plane are
//! Hew's own.

use inference::{InferenceScene, Snap, SnapKind, SnapQuery};
use kernel::{
    Document, Guide, GuideSpan, Point3, Vec3,
    tol::{NORMAL_DIRECTION, POINT_MERGE},
};
use wangungis_scene::project::{Project, TileKey};

use crate::{Hit, offset, onset, shifted_plane};

#[derive(PartialEq)]
enum Of {
    Edge,
    Guide,
    Axis,
}

/// The line under one scene's answer, project-local.
struct Line {
    of: Of,
    origin: Point3,
    direction: Vec3,
    span: GuideSpan,
}

/// `hit` is an answer to a query without a lock, so its position is on the line
/// and guides and axes say which way they run.
fn line_of(project: &Project, hit: &Hit) -> Option<Line> {
    let snap = &hit.snap;
    let at = snap.position;
    let c = hit.tile.center();
    match snap.kind {
        SnapKind::OnEdge | SnapKind::Midpoint => {
            let doc = project.tiles.get(&hit.tile)?;
            let (a, b) = crate::edge_ends(doc, snap, offset(at, c))?;
            let (a, b) = (onset(a, c), onset(b, c));
            Some(Line {
                of: Of::Edge,
                origin: a,
                direction: (b - a).normalized().ok()?,
                span: GuideSpan {
                    from: Some(0.0),
                    to: Some((b - a).length()),
                },
            })
        }
        SnapKind::OnGuide => {
            let doc: &Document = project.tiles.get(&hit.tile)?;
            let along = snap.direction?.normalized().ok()?;
            doc.guide_ids().into_iter().find_map(|id| {
                let Guide::Line {
                    origin,
                    direction,
                    span,
                } = *doc.guide(id).filter(|_| doc.guide_shown(id))?
                else {
                    return None;
                };
                let origin = onset(origin, c);
                let unit = direction.normalized().ok()?;
                let t = (at - origin).dot(unit);
                let on = (at - origin).cross(unit).length() <= POINT_MERGE
                    && unit.cross(along).length() <= NORMAL_DIRECTION
                    && span.from.is_none_or(|from| t >= from - POINT_MERGE)
                    && span.to.is_none_or(|to| t <= to + POINT_MERGE);
                on.then_some(Line {
                    of: Of::Guide,
                    origin,
                    direction,
                    span,
                })
            })
        }
        // The base scene's answer: an axis through the origin or the anchor.
        SnapKind::OnAxis => Some(Line {
            of: Of::Axis,
            origin: at,
            direction: snap.direction?,
            span: GuideSpan::INFINITE,
        }),
        _ => None,
    }
}

/// Every Intersection between two of `answers` (one per scene, nearest first,
/// all resolved without the lock), as Hew would give it had it seen both lines.
// ponytail: only each scene's best answer takes part, so a line outranked in
// its own cell (by a point or another line) is not crossed; asking Hew for all
// candidates needs an upstream API.
pub(crate) fn crossings(project: &Project, query: &SnapQuery, answers: &[&Hit]) -> Vec<Hit> {
    let lines: Vec<_> = answers
        .iter()
        .filter_map(|&hit| Some((hit, line_of(project, hit)?)))
        .collect();
    let mut out = Vec::new();
    // Two guide ids, which only a document can make.
    let mut ids = Document::new();
    for (i, (a, la)) in lines.iter().enumerate() {
        for (b, lb) in &lines[i + 1..] {
            // Hew never crosses an axis with a guide or another axis.
            if (la.of == Of::Axis && lb.of != Of::Edge) || (lb.of == Of::Axis && la.of != Of::Edge)
            {
                continue;
            }
            while ids.guide_ids().len() < 2 {
                if ids
                    .add_guide_line(Point3::ORIGIN, Vec3::new(1.0, 0.0, 0.0))
                    .is_err()
                {
                    return out;
                }
            }
            let c = a.tile.center();
            let mut scene = InferenceScene::new();
            scene.set_axes_enabled(false);
            for (id, line) in ids.guide_ids().into_iter().zip([la, lb]) {
                let guide = Guide::Line {
                    origin: offset(line.origin, c),
                    direction: line.direction,
                    span: line.span,
                };
                scene.add_guide(id, &guide);
            }
            let mut local = *query;
            local.ray.origin = offset(query.ray.origin, c);
            local.anchor = query.anchor.map(|p| offset(p, c));
            local.constraint_plane = query
                .constraint_plane
                .and_then(|p| shifted_plane(p, c).ok());
            let Some(mut snap) = scene.resolve(&local) else {
                continue;
            };
            if snap.kind == SnapKind::Intersection {
                snap.position = onset(snap.position, c);
                snap.projected_from = snap.projected_from.map(|p| onset(p, c));
                let tile = provenance(&mut snap, query, (a, la), (b, lb));
                out.push(Hit {
                    tile,
                    snap,
                    cloud: None,
                });
            }
        }
    }
    out
}

/// Fills the id fields as Hew does for the same pair in one scene, and returns
/// the tile they belong to.
fn provenance(
    snap: &mut Snap,
    query: &SnapQuery,
    (a, la): (&Hit, &Line),
    (b, lb): (&Hit, &Line),
) -> TileKey {
    let (edge, other) = match (&la.of, &lb.of) {
        // Guide crossings carry nothing.
        (Of::Guide, _) | (_, Of::Guide) => return a.tile,
        (Of::Edge, _) => (a, (b, lb)),
        _ => (b, (a, la)),
    };
    snap.source = edge.snap.source;
    snap.sketch_source = edge.snap.sketch_source;
    let (hit, line) = other;
    if line.of == Of::Axis {
        // Hew ignores a lock without an anchor.
        if query.lock.is_none() || query.anchor.is_none() {
            snap.direction = Some(line.direction);
        }
    } else if hit.tile == edge.tile {
        // Ids are per tile document: a second edge of another tile would name
        // something else in `Hit::tile`, so `crossed_edge` then stays empty.
        snap.crossed_edge = match (hit.snap.source, hit.snap.sketch_source) {
            (Some(source), _) => Some(inference::CrossedEdge::Object(source)),
            (None, Some((s, e))) => Some(inference::CrossedEdge::Sketch(s, e)),
            (None, None) => None,
        };
    }
    edge.tile
}
