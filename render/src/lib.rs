//! Batched wgpu renderer with per-tile RTC (ADR-003).
//!
//! One kernel tile (one Hew `Document`, geometry ≤ 1.5 km from its frame,
//! ADR-004) becomes one render tile: all its Objects merged into one face
//! buffer and one edge buffer, positions as `f32` relative to the tile frame
//! (≤ 0.12 mm resolution at 1.5 km). Each frame, the tile frame's offset from
//! the camera is computed in `f64` and sent as an `f32` uniform, so precision
//! does not depend on how far the project sits from any origin.
//! Port of spike `wangungis-spikes/s6-native-render`.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use image::RgbaImage;
use wangungis_pointcloud::{
    CLASS_COLORS, ChangedChunk, CloudPoint, ColorMode, DrawChunk, Slice, box_in_view,
};
pub use wangungis_scene::project::Section;
use wangungis_scene::project::{def_placements_shown, node_visible};
use wgpu::util::DeviceExt;

/// How far past the section plane, on the removed side, a fragment still draws:
/// a face lying in the plane stays visible. Drawing only, not a tolerance. Its half
/// again is in `fs_count`.
const CUT_BIAS_M: f64 = 1e-3;
/// The color of a cut solid.
const CUT_FILL: [f32; 3] = [0.62, 0.36, 0.30];

const SHADER: &str = r#"
struct U { view_proj: mat4x4<f32>, offset: vec4<f32>, light: vec4<f32>, background: vec4<f32>, line: vec4<f32>, cut: vec4<f32> };
@group(0) @binding(0) var<uniform> u: U;
// `side` is how far into the removed side of the section plane: over 0 is cut.
struct O { @builtin(position) p: vec4<f32>, @location(0) n: vec3<f32>, @location(1) color: vec4<f32>, @location(3) side: f32 };
struct E { @builtin(position) p: vec4<f32>, @location(3) side: f32 };
@vertex fn vs(@location(0) pos: vec3<f32>, @location(1) n: vec3<f32>, @location(2) color: vec4<f32>) -> O {
  let rel = pos + u.offset.xyz;
  var o: O; o.p = u.view_proj * vec4<f32>(rel, 1.0); o.n = n; o.color = color;
  o.side = dot(u.cut.xyz, rel) - u.cut.w; return o;
}
@fragment fn fs(i: O) -> @location(0) vec4<f32> {
  if (i.side > 0.0) { discard; }
  let l = 0.35 + 0.65 * max(dot(normalize(i.n), u.light.xyz), 0.0);
  // Alpha is how solid the face looks, towards the view's background: geometry
  // outside an open group fades. Never blended, so depth stays right.
  return vec4<f32>(mix(u.background.xyz, i.color.rgb * l, i.color.a), 1.0);
}
fn line_at(pos: vec3<f32>) -> E {
  let rel = pos + u.offset.xyz;
  return E(u.view_proj * vec4<f32>(rel, 1.0), dot(u.cut.xyz, rel) - u.cut.w);
}
@vertex fn vs_edge(@location(0) pos: vec3<f32>) -> E { return line_at(pos); }
// For no section plane. An edge shader that may discard takes about a third more GPU
// time on a city; measured, the face shaders do not mind.
@fragment fn fs_edge_whole() -> @location(0) vec4<f32> { return vec4<f32>(0.1, 0.1, 0.1, 1.0); }
@fragment fn fs_edge(i: E) -> @location(0) vec4<f32> {
  if (i.side > 0.0) { discard; }
  return vec4<f32>(0.1, 0.1, 0.1, 1.0);
}
// Lines with the background behind them, not a face: see `ViewColors::line`.
@fragment fn fs_line(i: E) -> @location(0) vec4<f32> {
  if (i.side > 0.0) { discard; }
  return vec4<f32>(u.line.xyz, 1.0);
}
// Overlay lines carry their flat color in the `light` slot of the uniform, and
// so does the cut fill. Neither is cut.
@fragment fn fs_overlay() -> @location(0) vec4<f32> { return vec4<f32>(u.light.xyz, 1.0); }
@fragment fn fs_layer(i: E) -> @location(0) vec4<f32> {
  if (i.side > 0.0) { discard; }
  return vec4<f32>(0.15, 0.45, 0.85, 0.25);
}
// Counting crossings for the cut fill. Depth is mid-range whatever the distance,
// so neither the near nor the far plane drops one from the count.
@vertex fn vs_count(@location(0) pos: vec3<f32>) -> E {
  var o = line_at(pos);
  o.p.z = 0.5 * o.p.w;
  return o;
}
// Counts the faces beyond the plane from the eye (`light.w`: the eye is on the kept
// side), as the eye itself may be inside a solid. A face lying in the plane is taken
// as removed, here without the drawing's bias: a solid that only touches the plane
// from the removed side then counts to nothing.
@fragment fn fs_count(i: E) {
  let removed = i.side > -0.0015;
  if (removed != (u.light.w > 0.0)) { discard; }
}
"#;

/// Point cloud chunks: one quad per point, its corners from the vertex index. The
/// instance holds position as a fraction of the chunk and a color. A point outside
/// the slice, or of a hidden LAS class (the fourth component), goes outside clip
/// space, where nothing rasterizes. The height and class colours come from the
/// position too, so the instance's color is only for the file's colours.
const CLOUD_SHADER: &str = r#"
struct C {
  view_proj: mat4x4<f32>, offset: vec4<f32>, scale: vec4<f32>,
  slice_min: vec4<f32>, slice_max: vec4<f32>, half_px: vec4<f32>,
  hidden: array<vec4<u32>, 2>, ramp: vec4<f32>,
  classes: array<vec4<u32>, 5>, cut: vec4<f32>,
};
@group(0) @binding(0) var<uniform> c: C;
struct O { @builtin(position) p: vec4<f32>, @location(0) color: vec3<f32> };
@vertex fn vs_cloud(@builtin(vertex_index) i: u32, @location(0) q: vec4<f32>, @location(1) color: vec4<f32>) -> O {
  var o: O;
  o.color = color.rgb;
  let rel = c.offset.xyz + q.xyz * c.scale.xyz;
  let k = u32(round(q.w * 65535.0)) & 255u;
  if (c.ramp.z > 1.5) {
    let n = min(k, 19u);
    o.color = unpack4x8unorm(c.classes[n / 4u][n % 4u]).rgb;
  } else if (c.ramp.z > 0.5) {
    // The import's elevation ramp: blue, green, red.
    let t = clamp(c.ramp.x + q.z * c.ramp.y, 0.0, 1.0);
    let up = 2.0 * t - 1.0;
    o.color = clamp(vec3<f32>(up, 1.0 - abs(up), -up), vec3<f32>(0.0), vec3<f32>(1.0));
  }
  let word = k / 32u;
  let hidden = ((c.hidden[word / 4u][word % 4u] >> (k % 32u)) & 1u) == 1u;
  // A point is cut whole, by where it is, as the slice does.
  if (hidden || dot(c.cut.xyz, rel) > c.cut.w || (c.slice_min.w > 0.0 && (any(rel < c.slice_min.xyz) || any(rel > c.slice_max.xyz)))) {
    o.p = vec4<f32>(2.0, 2.0, 2.0, 1.0);
    return o;
  }
  var p = c.view_proj * vec4<f32>(rel, 1.0);
  let corner = vec2<f32>(f32(i & 1u) * 2.0 - 1.0, f32((i >> 1u) & 1u) * 2.0 - 1.0);
  p = vec4<f32>(p.xy + corner * c.half_px.xy * p.w, p.zw);
  o.p = p;
  return o;
}
@fragment fn fs_cloud(i: O) -> @location(0) vec4<f32> { return vec4<f32>(i.color, 1.0); }
"#;

/// Faces with an image: the plain faces' shading, times the image, which is
/// laid over the material color by its own alpha.
const TEXTURE_SHADER: &str = r#"
struct U { view_proj: mat4x4<f32>, offset: vec4<f32>, light: vec4<f32>, background: vec4<f32>, line: vec4<f32>, cut: vec4<f32> };
@group(0) @binding(0) var<uniform> u: U;
@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var wrap: sampler;
struct O { @builtin(position) p: vec4<f32>, @location(0) n: vec3<f32>, @location(1) color: vec4<f32>, @location(2) uv: vec2<f32>, @location(3) side: f32 };
@vertex fn vs_tex(@location(0) pos: vec3<f32>, @location(1) n: vec3<f32>, @location(2) color: vec4<f32>, @location(3) uv: vec2<f32>) -> O {
  let rel = pos + u.offset.xyz;
  var o: O; o.p = u.view_proj * vec4<f32>(rel, 1.0); o.n = n; o.color = color; o.uv = uv;
  o.side = dot(u.cut.xyz, rel) - u.cut.w; return o;
}
@fragment fn fs_tex(i: O) -> @location(0) vec4<f32> {
  let t = textureSample(image, wrap, i.uv);
  if (i.side > 0.0) { discard; }
  let l = 0.35 + 0.65 * max(dot(normalize(i.n), u.light.xyz), 0.0);
  let rgb = mix(i.color.rgb, i.color.rgb * t.rgb, t.a);
  return vec4<f32>(mix(u.background.xyz, rgb * l, i.color.a), 1.0);
}
"#;

/// How solid geometry outside an open group looks, in a vertex's alpha.
// ponytail: its edges stay dark, solid edges have one fixed color.
const FADED: u8 = 90;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    pos: [f32; 3],
    nrm: [f32; 3],
    color: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniform {
    view_proj: [[f32; 4]; 4],
    offset: [f32; 4],
    light: [f32; 4],
    background: [f32; 4],
    line: [f32; 4],
    /// See [`cut_for`].
    cut: [f32; 4],
}

/// Nothing is cut.
const NO_CUT: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

/// The section plane for positions relative to `eye`: the normal, and past how
/// far along it a fragment is cut. The `f64` part is done here.
fn cut_for(section: Option<Section>, eye: [f64; 3]) -> [f32; 4] {
    let Some(s) = section else { return NO_CUT };
    let n = s.normal.map(|v| v as f32);
    let d = dot(s.normal, sub(s.point, eye)) + CUT_BIAS_M;
    [n[0], n[1], n[2], d as f32]
}

/// Whether the plane is looked at from the side it removes.
fn seen_from_removed(s: Section, camera: &Camera) -> bool {
    match camera.projection {
        Projection::Perspective { .. } => dot(s.normal, sub(camera.eye, s.point)) > 0.0,
        Projection::Parallel { .. } => dot(s.normal, sub(camera.target, camera.eye)) < 0.0,
    }
}

/// The color of solid edges, which lie on faces: the same on every background.
/// Also written in `fs_edge`.
const EDGE: [f32; 3] = [0.1, 0.1, 0.1];

/// How faces are drawn, over the whole model. Clouds and layers are the same in all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FaceStyle {
    /// The material color only, without its image.
    Shaded,
    #[default]
    Textured,
    /// Faces see-through, so that every edge shows.
    XRay,
    /// Edges only.
    Wireframe,
}

/// How much of a face shows in X-ray.
// ponytail: no sorting, so where faces stack the color depends a little on draw
// order; sorting every frame costs too much on a city.
const XRAY_ALPHA: f64 = 0.4;
/// By the pass's constant, the target's alpha kept. Used without writing depth:
/// what is behind still draws.
const XRAY_BLEND: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Constant,
        dst_factor: wgpu::BlendFactor::OneMinusConstant,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
};

/// What of a view follows the theme. Values are written to the target as they are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewColors {
    /// Clear the target with [`Renderer::clear_color`]; faded faces go towards it.
    pub background: [f32; 3],
    /// Sketch lines and layer outlines, which lie against the background.
    pub line: [f32; 3],
}

impl ViewColors {
    pub const LIGHT: Self = ViewColors {
        background: [0.93, 0.94, 0.95],
        line: EDGE,
    };
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CloudUniform {
    view_proj: [[f32; 4]; 4],
    offset: [f32; 4],
    scale: [f32; 4],
    slice_min: [f32; 4],
    slice_max: [f32; 4],
    half_px: [f32; 4],
    /// `DrawChunk::hidden_classes`; the shader reads it as two `vec4<u32>`.
    hidden: [u32; 8],
    /// The height ramp's `t` at the chunk's bottom, what one chunk height adds to it,
    /// and the `ColorMode` as 0, 1, 2.
    ramp: [f32; 4],
    /// `CLASS_COLORS`, four bytes each; the shader reads them as five `vec4<u32>`.
    classes: [[u8; 4]; 20],
    cut: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TexVertex {
    base: Vertex,
    uv: [f32; 2],
}

/// The triangles of one tile that show one image.
struct TexBatch {
    image: Vec<u8>,
    verts: Vec<TexVertex>,
    /// The first `solid` vertices are of watertight objects.
    solid: usize,
    /// The rest, until the tile is all read.
    open: Vec<TexVertex>,
}

/// Where one world Object or one sketch lies in a tile's buffers.
#[derive(Clone, Default)]
struct Span {
    tris: Range<u32>,
    edges: Range<u32>,
    /// By image: its batch and the vertices in it.
    textured: Vec<(usize, Range<u32>)>,
}

/// What can be left out of a tile: see [`Renderer::set_preview`]. Component
/// instances are not listed, as they cannot be pulled.
#[derive(Clone, Default)]
struct Parts {
    objects: BTreeMap<kernel::ObjectId, Span>,
    sketches: BTreeMap<kernel::SketchId, Span>,
}

/// CPU-side merged geometry of one tile, in the tile's own frame.
#[derive(Default)]
pub struct TileMesh {
    verts: Vec<Vertex>,
    indices: Vec<u32>,
    edges: Vec<[f32; 3]>,
    /// Where in `edges` the sketch lines start: what is before lies on faces.
    sketch_from: usize,
    /// Faces with an image: not in `indices`.
    textured: Vec<TexBatch>,
    /// The first `solid` of `indices` are of watertight objects: what a cut
    /// fills. Other shapes follow.
    solid: usize,
    /// Triangles of open objects, until the tile is all read.
    open: Vec<u32>,
    parts: Parts,
}

/// The colour of each tag that has one, by path.
pub type TagColors = BTreeMap<Vec<String>, [u8; 3]>;

/// The colour of the alphabetically first of `tags` that has one.
fn tag_color(colors: &TagColors, tags: &[Vec<String>]) -> Option<[u8; 3]> {
    let coloured = tags.iter().filter(|t| colors.contains_key(*t));
    coloured.min().map(|t| colors[t])
}

/// Colour by tag, for one tile.
struct ByTag<'a> {
    colors: &'a TagColors,
    /// The tile with what is open closed again: Hew lifts the members of an
    /// open group or component out of it, away from its tags.
    // ponytail: a copy of the tile per mesh while editing inside a group.
    doc: Cow<'a, kernel::Document>,
    /// What is open, innermost first.
    open: Vec<kernel::NodeId>,
}

impl<'a> ByTag<'a> {
    fn new(doc: &'a kernel::Document, colors: &'a TagColors) -> Self {
        let mut open = doc.session_stack();
        open.reverse();
        ByTag {
            colors,
            doc: doc.session_closed(),
            open,
        }
    }

    /// The colour of `node`, else of what encloses it, going outward: its groups,
    /// then the open component it is a member of, and so on.
    fn node(&self, node: kernel::NodeId) -> Option<[u8; 3]> {
        let mut at = node;
        loop {
            if let Some(color) = tag_color(self.colors, self.doc.node_tags(at)) {
                return Some(color);
            }
            at = match self.doc.node_parent(at) {
                Some(group) => kernel::NodeId::Group(group),
                None => self.open.iter().copied().find(|&open| {
                    let kernel::NodeId::Instance(open) = open else {
                        return false;
                    };
                    let def = self.doc.instance_def(open);
                    let members = def.and_then(|def| self.doc.def_member_nodes(def));
                    members.is_some_and(|m| m.contains(&at))
                })?,
            };
        }
    }

    /// The colours of the solids of `inst`, in the order of `placements`, which
    /// is its definition as the tile lists it now.
    fn placed(
        &self,
        inst: kernel::InstanceId,
        def: kernel::ComponentId,
        placements: &[(kernel::ObjectId, kernel::Transform)],
    ) -> Vec<Option<[u8; 3]>> {
        let outer = self.node(kernel::NodeId::Instance(inst));
        let mut inner: Vec<_> = self
            .doc
            .expanded_def_placements(def)
            .into_iter()
            .zip(self.members(def))
            .map(|(place, (_, color))| (place, color))
            .collect();
        // While a definition is open the tile lists it in another order, and one
        // solid can be placed twice in it: both must match.
        let color = |place: &(kernel::ObjectId, kernel::Transform)| {
            let at = inner.iter().position(|(p, _)| p == place);
            let at = at.or_else(|| inner.iter().position(|(p, _)| p.0 == place.0))?;
            inner.remove(at).1
        };
        let colors = placements.iter().map(color);
        colors.map(|c| c.or(outer)).collect()
    }

    /// The colours inside `def`, for each placement in the order of the
    /// definition: its object and the colour of the nearest tagged thing
    /// within the definition.
    fn members(&self, def: kernel::ComponentId) -> Vec<(kernel::ObjectId, Option<[u8; 3]>)> {
        let mut out = Vec::new();
        let roots = self.doc.def_member_nodes(def).unwrap_or_default();
        let mut stack: Vec<_> = roots.into_iter().rev().map(|n| (n, None)).collect();
        while let Some((node, outer)) = stack.pop() {
            let own = tag_color(self.colors, self.doc.node_tags(node)).or(outer);
            match node {
                kernel::NodeId::Object(o) => {
                    if self.doc.object(o).is_some() {
                        out.push((o, own));
                    }
                }
                kernel::NodeId::Group(g) => {
                    let inner = self.doc.group_members(g).unwrap_or_default();
                    stack.extend(inner.into_iter().rev().map(|n| (n, own)));
                }
                // Hew bounds the depth of definitions.
                kernel::NodeId::Instance(i) => {
                    if let Some(inner) = self.doc.instance_def(i) {
                        let inner = self.members(inner);
                        out.extend(inner.into_iter().map(|(o, c)| (o, c.or(own))));
                    }
                }
            }
        }
        out
    }
}

fn is_solid(obj: &kernel::Object) -> bool {
    obj.watertight() == kernel::WatertightState::Watertight
}

/// A region as a sheet object: its outer ring, with each hole imprinted so that
/// triangulation respects it.
fn region_sheet(sk: &kernel::Sketch, region: kernel::SketchRegionId) -> Option<kernel::Object> {
    let profile = sk.profile(region).ok()?;
    let outer = profile.outer();
    let ring = (0..outer.len()).collect();
    let mut sheet = kernel::Object::from_polygons(outer, &[ring]).ok()?;
    let face = sheet.faces().keys().next()?;
    for hole in profile.holes() {
        sheet.split_face_inner(face, hole).ok()?;
    }
    Some(sheet)
}

impl TileMesh {
    /// Merges `doc`'s visible geometry (the tile's kernel document): world
    /// Objects, component instances through their poses, and sketch lines and
    /// region fills.
    pub fn from_document(doc: &kernel::Document) -> Result<Self, tessellate::TessellateError> {
        Self::build(doc, None, None)
    }

    /// As [`TileMesh::from_document`], coloured by tag when `colors` is given:
    /// what has a coloured tag, or lies in a group or component that has one,
    /// shows that colour instead of its material and image. The nearest wins,
    /// and of one node's tags the alphabetically first with a colour.
    pub fn from_document_by_tag(
        doc: &kernel::Document,
        colors: Option<&TagColors>,
    ) -> Result<Self, tessellate::TessellateError> {
        Self::build(doc, None, colors)
    }

    /// As [`TileMesh::from_document`], with only the named world Objects and
    /// sketches, and no component instances. An id that is not in `doc`, or is
    /// hidden, adds nothing.
    pub fn from_parts(
        doc: &kernel::Document,
        objects: &BTreeSet<kernel::ObjectId>,
        sketches: &BTreeSet<kernel::SketchId>,
    ) -> Result<Self, tessellate::TessellateError> {
        Self::build(doc, Some((objects, sketches)), None)
    }

    /// [`TileMesh::from_parts`], coloured as [`TileMesh::from_document_by_tag`].
    pub fn from_parts_by_tag(
        doc: &kernel::Document,
        objects: &BTreeSet<kernel::ObjectId>,
        sketches: &BTreeSet<kernel::SketchId>,
        colors: Option<&TagColors>,
    ) -> Result<Self, tessellate::TessellateError> {
        Self::build(doc, Some((objects, sketches)), colors)
    }

    fn build(
        doc: &kernel::Document,
        only: Option<(&BTreeSet<kernel::ObjectId>, &BTreeSet<kernel::SketchId>)>,
        colors: Option<&TagColors>,
    ) -> Result<Self, tessellate::TessellateError> {
        let by_tag = colors.filter(|c| !c.is_empty()).map(|c| ByTag::new(doc, c));
        let palette = doc.materials();
        let mut m = TileMesh::default();
        // With a group or component open, the rest of the tile fades.
        // ponytail: other tiles do not fade, only the session's own.
        let open = doc.session_direct_members();
        // Objects of open shapes, whose ranges move once `solid` is known.
        let mut open_objects = Vec::new();
        for node in doc.top_level_nodes() {
            if !node_visible(doc, node) {
                continue;
            }
            let faded = open.as_ref().is_some_and(|o| !o.contains(&node));
            for oid in doc.leaf_objects_under(node) {
                if !node_visible(doc, kernel::NodeId::Object(oid))
                    || only.is_some_and(|(objects, _)| !objects.contains(&oid))
                {
                    continue;
                }
                if let Some(obj) = doc.object(oid) {
                    let t = tessellate::tessellate(obj, palette)?;
                    let solid = is_solid(obj);
                    let before = m.lens(solid);
                    let tint = by_tag
                        .as_ref()
                        .and_then(|b| b.node(kernel::NodeId::Object(oid)));
                    m.push(&t, None, faded, tint, solid, palette);
                    let span = m.span_since(before, solid);
                    m.parts.objects.insert(oid, span);
                    if !solid {
                        open_objects.push(oid);
                    }
                }
            }
            let instances = if only.is_some() {
                Vec::new()
            } else {
                doc.leaf_instances_under(node)
            };
            for inst in instances {
                let (Some(def), Some(pose)) = (doc.instance_def(inst), doc.instance_pose(inst))
                else {
                    continue;
                };
                if !node_visible(doc, kernel::NodeId::Instance(inst)) {
                    continue;
                }
                let shown = def_placements_shown(doc, def);
                let placements = doc.expanded_def_placements(def);
                let tints = by_tag.as_ref().map(|b| b.placed(inst, def, &placements));
                for (i, ((member, local), shown)) in placements.into_iter().zip(shown).enumerate() {
                    let tint = tints.as_ref().and_then(|t| t[i]);
                    if shown && let Some(obj) = doc.object(member) {
                        let t = tessellate::tessellate(obj, palette)?;
                        let pose = Some(local.then(&pose));
                        m.push(&t, pose, faded, tint, is_solid(obj), palette);
                    }
                }
            }
        }
        m.sketch_from = m.edges.len();
        m.solid = m.indices.len();
        for oid in open_objects {
            let span = m.parts.objects.get_mut(&oid).expect("recorded above");
            let shift = |r: &mut Range<u32>, by: usize| *r = r.start + by as u32..r.end + by as u32;
            shift(&mut span.tris, m.solid);
            for (batch, r) in &mut span.textured {
                shift(r, m.textured[*batch].verts.len());
            }
        }
        m.indices.append(&mut m.open);
        for b in &mut m.textured {
            b.solid = b.verts.len();
            b.verts.append(&mut b.open);
        }
        for id in doc.visible_sketch_ids() {
            if only.is_some_and(|(_, sketches)| !sketches.contains(&id)) {
                continue;
            }
            let Some(sk) = doc.sketch(id) else { continue };
            let before = m.lens(true);
            for e in sk.edges().values() {
                for v in [e.from, e.to] {
                    let p = sk.vertices()[v].position;
                    m.edges.push([p.x as f32, p.y as f32, p.z as f32]);
                }
            }
            for (region, r) in sk.regions().iter() {
                if !r.faceless {
                    // Only an import gives a drawing a tag.
                    let tint = by_tag
                        .as_ref()
                        .and_then(|b| tag_color(b.colors, doc.sketch_tags(id)));
                    m.push_region(sk, region, tint);
                }
            }
            let span = m.span_since(before, true);
            m.parts.sketches.insert(id, span);
        }
        Ok(m)
    }

    /// How far the buffers that a solid, or an open shape, goes into reach.
    fn lens(&self, solid: bool) -> (usize, usize, Vec<usize>) {
        let textured = self
            .textured
            .iter()
            .map(|b| if solid { b.verts.len() } else { b.open.len() });
        let tris = if solid { &self.indices } else { &self.open };
        (tris.len(), self.edges.len(), textured.collect())
    }

    /// What was appended after `before` was taken.
    fn span_since(&self, before: (usize, usize, Vec<usize>), solid: bool) -> Span {
        let now = self.lens(solid);
        let textured = now.2.iter().enumerate().filter_map(|(batch, &end)| {
            let start = before.2.get(batch).copied().unwrap_or(0);
            (start < end).then_some((batch, start as u32..end as u32))
        });
        Span {
            tris: before.0 as u32..now.0 as u32,
            edges: before.1 as u32..now.1 as u32,
            textured: textured.collect(),
        }
    }

    /// Fills a sketch region, visible from both sides. Hew triangulates: the
    /// region becomes a throwaway sheet object, whose triangles falling in a
    /// hole are dropped. A region Hew cannot sheet keeps just its edges.
    fn push_region(
        &mut self,
        sk: &kernel::Sketch,
        region: kernel::SketchRegionId,
        tint: Option<[u8; 3]>,
    ) {
        let palette = kernel::MaterialPalette::default();
        let Some(mesh) = region_sheet(sk, region)
            .and_then(|sheet| tessellate::tessellate(&sheet, &palette).ok())
        else {
            return;
        };
        let plane = sk.plane();
        let n = plane.normal();
        let inside = |tri: &[u32]| {
            let c = (0..3).map(|k| {
                let at = |i: u32| f64::from(mesh.positions[i as usize * 3 + k]);
                (at(tri[0]) + at(tri[1]) + at(tri[2])) / 3.0
            });
            let c: Vec<f64> = c.collect();
            let p = kernel::Point3::new(c[0], c[1], c[2]);
            let p = p - n * plane.signed_distance(p);
            sk.region_contains_point(region, p).unwrap_or(false)
        };
        let base = self.verts.len() as u32;
        let front = [n.x as f32, n.y as f32, n.z as f32];
        let color = tessellate::DEFAULT_MATERIAL_RGBA;
        let color = tint.map_or([color.r, color.g, color.b, color.a], |[r, g, b]| {
            [r, g, b, color.a]
        });
        for p in mesh.positions.chunks(3) {
            let pos = [p[0], p[1], p[2]];
            self.verts.push(Vertex {
                pos,
                nrm: front,
                color,
            });
            self.verts.push(Vertex {
                pos,
                nrm: front.map(|v| -v),
                color,
            });
        }
        for tri in mesh.indices.chunks(3).filter(|t| inside(t)) {
            let at = |k: usize, back: u32| base + tri[k] * 2 + back;
            self.indices.extend([at(0, 0), at(1, 0), at(2, 0)]);
            self.indices.extend([at(2, 1), at(1, 1), at(0, 1)]);
        }
    }

    /// Appends a tessellated Object, baked through `pose` when it has one.
    fn push(
        &mut self,
        t: &tessellate::RenderMesh,
        pose: Option<kernel::Transform>,
        faded: bool,
        // Replaces the materials and their images.
        tint: Option<[u8; 3]>,
        solid: bool,
        palette: &kernel::MaterialPalette,
    ) {
        let at = |p: &[f32]| match &pose {
            None => [p[0], p[1], p[2]],
            Some(x) => {
                let q = x.apply_point(kernel::Point3::new(p[0].into(), p[1].into(), p[2].into()));
                [q.x as f32, q.y as f32, q.z as f32]
            }
        };
        let base = self.verts.len() as u32;
        for ((p, n), color) in t
            .positions
            .chunks(3)
            .zip(t.normals.chunks(3))
            .zip(t.colors.chunks(3))
        {
            let nrm = match &pose {
                None => [n[0], n[1], n[2]],
                Some(x) => {
                    let q =
                        x.apply_vector(kernel::Vec3::new(n[0].into(), n[1].into(), n[2].into()));
                    [q.x as f32, q.y as f32, q.z as f32]
                }
            };
            let color: [u8; 3] =
                tint.unwrap_or_else(|| std::array::from_fn(|i| (color[i] * 255.0).round() as u8));
            self.verts.push(Vertex {
                pos: at(p),
                nrm,
                color: [
                    color[0],
                    color[1],
                    color[2],
                    if faded { FADED } else { 255 },
                ],
            });
        }
        // A mirroring pose reverses winding, so swap two corners to keep faces outward.
        let mirrored = pose.as_ref().is_some_and(|x| x.determinant() < 0.0);
        let (b, c) = if mirrored { (2, 1) } else { (1, 2) };
        for group in &t.groups {
            if group.count == 0 {
                continue;
            }
            let run = group.start as usize..(group.start + group.count) as usize;
            let image = group
                .material
                .filter(|_| tint.is_none())
                .and_then(|id| palette.get(id))
                .and_then(|m| m.texture.as_ref());
            let Some(texture) = image else {
                let to = if solid {
                    &mut self.indices
                } else {
                    &mut self.open
                };
                for tri in t.indices[run].chunks(3) {
                    to.extend([tri[0] + base, tri[b] + base, tri[c] + base]);
                }
                continue;
            };
            // Painted on several materials, or at several sizes: still one image.
            let at = self
                .textured
                .iter()
                .position(|x| x.image == texture.image)
                .unwrap_or_else(|| {
                    self.textured.push(TexBatch {
                        image: texture.image.clone(),
                        verts: Vec::new(),
                        solid: 0,
                        open: Vec::new(),
                    });
                    self.textured.len() - 1
                });
            for tri in t.indices[run].chunks(3) {
                for i in [tri[0], tri[b], tri[c]].map(|i| i as usize) {
                    // A damaged file may map a face by any numbers.
                    let uv = [t.uvs[i * 2], t.uvs[i * 2 + 1]]
                        .map(|v| if v.is_finite() { v } else { 0.0 });
                    let v = TexVertex {
                        base: self.verts[base as usize + i],
                        uv,
                    };
                    let batch = &mut self.textured[at];
                    if solid {
                        batch.verts.push(v);
                    } else {
                        batch.open.push(v);
                    }
                }
            }
        }
        self.edges.extend(t.edge_positions.chunks(3).map(at));
    }

    pub fn triangle_count(&self) -> usize {
        let textured: usize = self.textured.iter().map(|b| b.verts.len()).sum();
        (self.indices.len() + textured) / 3
    }

    /// Axis-aligned bounds in the tile frame, sketch lines included. `None`
    /// when empty.
    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        let mut it = self
            .verts
            .iter()
            .map(|v| v.pos)
            .chain(self.edges.iter().copied());
        let first = it.next()?;
        Some(it.fold((first, first), |(lo, hi), p| {
            (
                std::array::from_fn(|k| lo[k].min(p[k])),
                std::array::from_fn(|k| hi[k].max(p[k])),
            )
        }))
    }
}

/// One polygon of a flat layer, project-local, at height `z`. Rings have no
/// closing duplicate.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerPolygon {
    pub outer: Vec<[f64; 2]>,
    pub holes: Vec<Vec<[f64; 2]>>,
    pub z: f64,
}

/// A static batch of flat polygons: outlines and a fill, as `f32` around one
/// center (RTC). Built once, uploaded with [`Renderer::set_layer`].
// ponytail: one center per layer, 4 mm at 50 km from it; per tile if layers get wider.
pub struct LayerMesh {
    origin: [f64; 3],
    /// Triangle list.
    fill: Vec<[f32; 3]>,
    /// Line list.
    lines: Vec<[f32; 3]>,
}

impl LayerMesh {
    /// Hew triangulates each polygon. One it cannot take keeps just its outline.
    pub fn new(polygons: &[LayerPolygon]) -> Self {
        let mut bounds = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for p in polygons {
            for v in &p.outer {
                for (k, x) in [v[0], v[1], p.z].into_iter().enumerate() {
                    bounds.0[k] = bounds.0[k].min(x);
                    bounds.1[k] = bounds.1[k].max(x);
                }
            }
        }
        let origin: [f64; 3] = std::array::from_fn(|k| {
            let mid = (bounds.0[k] + bounds.1[k]) / 2.0;
            if mid.is_finite() { mid.round() } else { 0.0 }
        });
        let mut mesh = LayerMesh {
            origin,
            fill: Vec::new(),
            lines: Vec::new(),
        };
        for p in polygons {
            let z = (p.z - origin[2]) as f32;
            let at = |v: [f64; 2]| [(v[0] - origin[0]) as f32, (v[1] - origin[1]) as f32, z];
            for ring in std::iter::once(&p.outer).chain(&p.holes) {
                for k in 0..ring.len() {
                    mesh.lines
                        .extend([at(ring[k]), at(ring[(k + 1) % ring.len()])]);
                }
            }
            mesh.push_fill(p);
        }
        mesh
    }

    /// As [`TileMesh::push_region`]: a throwaway sheet object, without the
    /// triangles that fall in a hole.
    fn push_fill(&mut self, p: &LayerPolygon) {
        let Some(&first) = p.outer.first() else {
            return;
        };
        // Around the polygon's own first point, so `f32` out of Hew stays fine.
        let local = |v: &[f64; 2]| kernel::Point3::new(v[0] - first[0], v[1] - first[1], 0.0);
        let outer: Vec<_> = p.outer.iter().map(local).collect();
        let ring = (0..outer.len()).collect();
        let Ok(mut sheet) = kernel::Object::from_polygons(&outer, &[ring]) else {
            return;
        };
        let Some(face) = sheet.faces().keys().next() else {
            return;
        };
        for hole in &p.holes {
            let hole: Vec<_> = hole.iter().map(local).collect();
            if sheet.split_face_inner(face, &hole).is_err() {
                return;
            }
        }
        let Ok(t) = tessellate::tessellate(&sheet, &kernel::MaterialPalette::default()) else {
            return;
        };
        let shift = [first[0] - self.origin[0], first[1] - self.origin[1]];
        let z = (p.z - self.origin[2]) as f32;
        for tri in t.indices.chunks(3) {
            let v: [[f64; 2]; 3] = std::array::from_fn(|k| {
                let i = tri[k] as usize * 3;
                [f64::from(t.positions[i]), f64::from(t.positions[i + 1])]
            });
            let c = [
                (v[0][0] + v[1][0] + v[2][0]) / 3.0 + first[0],
                (v[0][1] + v[1][1] + v[2][1]) / 3.0 + first[1],
            ];
            if p.holes.iter().any(|h| in_ring(c, h)) {
                continue;
            }
            self.fill
                .extend(v.map(|v| [(v[0] + shift[0]) as f32, (v[1] + shift[1]) as f32, z]));
        }
    }

    /// Triangles in the fill.
    pub fn triangle_count(&self) -> usize {
        self.fill.len() / 3
    }

    /// The box around the outlines, project-local. `None` when empty.
    pub fn bounds(&self) -> Option<([f64; 3], [f64; 3])> {
        let mut it = self
            .lines
            .iter()
            .map(|p| std::array::from_fn::<f64, 3, _>(|k| self.origin[k] + f64::from(p[k])));
        let first = it.next()?;
        Some(it.fold((first, first), |(lo, hi), p| {
            (
                std::array::from_fn(|k| lo[k].min(p[k])),
                std::array::from_fn(|k| hi[k].max(p[k])),
            )
        }))
    }
}

/// Even-odd point in polygon.
fn in_ring(p: [f64; 2], ring: &[[f64; 2]]) -> bool {
    let mut inside = false;
    for k in 0..ring.len() {
        let (a, b) = (ring[k], ring[(k + 1) % ring.len()]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
        {
            inside = !inside;
        }
    }
    inside
}

/// How a [`Camera`] projects.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Projection {
    /// Vertical field of view (rad).
    Perspective { fovy: f32 },
    /// World height (m) of what the view shows, at any depth.
    Parallel { height: f32 },
}

/// Camera in project-local `f64` coordinates (z up).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// The point everything is drawn relative to. Keep it near `target`, in
    /// parallel too: a far-away one costs `f32` precision.
    pub eye: [f64; 3],
    pub target: [f64; 3],
    /// Which way is up on screen: any vector not along the view. An orbit passes
    /// its exact one, so that looking straight down does not roll.
    pub up: [f64; 3],
    pub projection: Projection,
    pub aspect: f32,
    /// Distances ahead of `eye`; in parallel they may be negative.
    pub near: f32,
    pub far: f32,
}

impl Camera {
    /// View rotation + projection with the eye at the origin (column-major):
    /// translation is left out and applied per tile as an `f64` offset.
    pub fn view_proj_at_eye(&self) -> [[f32; 4]; 4] {
        let f = norm_or(sub(self.target, self.eye), [0.0, 1.0, 0.0]);
        // An up hint along the view says nothing: take world Y then.
        let s = norm_or(
            cross(f, self.up),
            norm_or(cross(f, [0.0, 1.0, 0.0]), [1.0, 0.0, 0.0]),
        );
        let up = cross(s, f);
        let c = |v: [f64; 3]| v.map(|x| x as f32);
        let (s, up, f) = (c(s), c(up), c(f));
        let view = [
            [s[0], up[0], -f[0], 0.0],
            [s[1], up[1], -f[1], 0.0],
            [s[2], up[2], -f[2], 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let (n, fa) = (self.near, self.far);
        let proj = match self.projection {
            Projection::Perspective { fovy } => {
                let t = 1.0 / (fovy / 2.0).tan();
                [
                    [t / self.aspect, 0.0, 0.0, 0.0],
                    [0.0, t, 0.0, 0.0],
                    [0.0, 0.0, fa / (n - fa), -1.0],
                    [0.0, 0.0, n * fa / (n - fa), 0.0],
                ]
            }
            Projection::Parallel { height } => {
                let t = 2.0 / height;
                [
                    [t / self.aspect, 0.0, 0.0, 0.0],
                    [0.0, t, 0.0, 0.0],
                    [0.0, 0.0, 1.0 / (n - fa), 0.0],
                    [0.0, 0.0, n / (n - fa), 1.0],
                ]
            }
        };
        std::array::from_fn(|col| {
            std::array::from_fn(|row| (0..4).map(|k| proj[k][row] * view[col][k]).sum())
        })
    }
}

/// The part of the segment `a`..`b`, given from the eye, that `view_proj` shows:
/// where along it that part starts and ends, from 0 to 1.
fn visible_span(view_proj: &[[f32; 4]; 4], a: [f64; 3], b: [f64; 3]) -> Option<(f64, f64)> {
    // How far inside each of the six planes of the view a point is.
    let inside = |p: [f64; 3]| {
        let c: [f64; 4] = std::array::from_fn(|r| {
            (0..3)
                .map(|col| f64::from(view_proj[col][r]) * p[col])
                .sum::<f64>()
                + f64::from(view_proj[3][r])
        });
        [
            c[3] + c[0],
            c[3] - c[0],
            c[3] + c[1],
            c[3] - c[1],
            c[2],
            c[3] - c[2],
        ]
    };
    let (ia, ib) = (inside(a), inside(b));
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (da, db) in ia.into_iter().zip(ib) {
        match (da < 0.0, db < 0.0) {
            (true, true) => return None,
            (true, false) => t0 = t0.max(da / (da - db)),
            (false, true) => t1 = t1.min(da / (da - db)),
            (false, false) => {}
        }
    }
    (t0 < t1).then_some((t0, t1))
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
/// Unit vector along `a`, or `fallback` when `a` has (almost) no length.
fn norm_or(a: [f64; 3], fallback: [f64; 3]) -> [f64; 3] {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    if l < 1e-12 {
        fallback
    } else {
        a.map(|x| x / l)
    }
}

/// The box around what a tile or layer draws, project-local, as min and size.
#[derive(Clone, Copy)]
struct Content {
    min: [f64; 3],
    size: [f64; 3],
    /// In the view of the last [`Renderer::prepare`].
    seen: bool,
}

impl Content {
    /// `None` bounds: nothing to draw, so the box does not matter.
    fn new(bounds: Option<([f64; 3], [f64; 3])>) -> Self {
        let (lo, hi) = bounds.unwrap_or_default();
        Content {
            min: lo,
            size: std::array::from_fn(|k| hi[k] - lo[k]),
            seen: true,
        }
    }

    /// Wholly on the side `section` removes.
    fn cut_away(&self, s: Section) -> bool {
        let spread: f64 = (0..3).map(|k| (s.normal[k] * self.size[k]).min(0.0)).sum();
        dot(s.normal, sub(self.min, s.point)) + spread > CUT_BIAS_M
    }
}

struct Tile {
    origin: [f64; 3],
    content: Content,
    vb: wgpu::Buffer,
    ib: wgpu::Buffer,
    eb: wgpu::Buffer,
    n_idx: u32,
    /// Of `n_idx`, the first ones: watertight objects.
    n_solid: u32,
    n_edge: u32,
    n_solid_edge: u32,
    ub: wgpu::Buffer,
    bg: wgpu::BindGroup,
    textured: Vec<TileImage>,
    parts: Parts,
    /// Ranges not drawn while a preview stands in for them.
    skip: Skip,
    /// The preview itself: see [`Renderer::set_preview`].
    preview: bool,
}

/// Sorted ranges to leave out of a tile's buffers.
#[derive(Default)]
struct Skip {
    tris: Vec<Range<u32>>,
    edges: Vec<Range<u32>>,
    /// By image, as `Tile::textured`.
    textured: Vec<Vec<Range<u32>>>,
}

impl Skip {
    /// The ranges of the named Objects and sketches in a tile of `batches` images.
    fn new(
        parts: &Parts,
        batches: usize,
        objects: &BTreeSet<kernel::ObjectId>,
        sketches: &BTreeSet<kernel::SketchId>,
    ) -> Self {
        let spans: Vec<&Span> = objects
            .iter()
            .filter_map(|id| parts.objects.get(id))
            .chain(sketches.iter().filter_map(|id| parts.sketches.get(id)))
            .collect();
        let sorted = |mut runs: Vec<Range<u32>>| {
            runs.retain(|r| !r.is_empty());
            runs.sort_unstable_by_key(|r| r.start);
            runs
        };
        let textured = |batch| {
            let of = spans.iter().flat_map(|s| &s.textured);
            sorted(of.filter(|r| r.0 == batch).map(|r| r.1.clone()).collect())
        };
        Skip {
            tris: sorted(spans.iter().map(|s| s.tris.clone()).collect()),
            edges: sorted(spans.iter().map(|s| s.edges.clone()).collect()),
            textured: (0..batches).map(textured).collect(),
        }
    }

    fn textured(&self, batch: usize) -> &[Range<u32>] {
        self.textured.get(batch).map_or(&[], Vec::as_slice)
    }
}

/// `run` less the sorted, disjoint `holes`: the non-empty pieces left.
fn around(run: Range<u32>, holes: &[Range<u32>]) -> impl Iterator<Item = Range<u32>> {
    let mut at = run.start;
    let end = run.end;
    holes
        .iter()
        .cloned()
        .chain(std::iter::once(end..end))
        .filter_map(move |hole| {
            let piece = at..hole.start.min(end);
            at = at.max(hole.end);
            (!piece.is_empty()).then_some(piece)
        })
}

/// One image's triangles on the GPU. The image is shared by all that show it,
/// and dropped from the cache when none does.
struct TileImage {
    image: Arc<wgpu::BindGroup>,
    vb: wgpu::Buffer,
    n: u32,
    n_solid: u32,
}

/// What fills the cut through solids: the pipelines that count crossings in the
/// stencil, the one that paints where the count is not zero, and its quad.
struct Fill {
    count: wgpu::RenderPipeline,
    count_textured: wgpu::RenderPipeline,
    paint: wgpu::RenderPipeline,
    paint_xray: wgpu::RenderPipeline,
    quad: wgpu::Buffer,
    ub: wgpu::Buffer,
    bg: wgpu::BindGroup,
    /// Set by `prepare`: this view shows a fill.
    on: bool,
}

/// Uploaded images by their file bytes. One that cannot be read is held as
/// plain white, so its faces show their color and it is not tried again.
// ponytail: whole files as keys, hashed per tile rebuild; a digest if big images drag.
#[derive(Default)]
struct Images {
    held: HashMap<Vec<u8>, Arc<wgpu::BindGroup>>,
    decoded: usize,
}

impl Images {
    fn evict(&mut self) {
        self.held.retain(|_, bg| Arc::strong_count(bg) > 1);
    }
}

/// `image` and its mip levels, no side over `limit`.
fn mips(image: RgbaImage, limit: u32) -> Vec<RgbaImage> {
    let (w, h) = image.dimensions();
    let first = if w.max(h) > limit {
        let fit = |v: u32| (u64::from(v) * u64::from(limit) / u64::from(w.max(h))).max(1) as u32;
        image::imageops::thumbnail(&image, fit(w), fit(h))
    } else {
        image
    };
    let mut levels = vec![first];
    loop {
        let last = &levels[levels.len() - 1];
        let (w, h) = last.dimensions();
        if w == 1 && h == 1 {
            return levels;
        }
        // ponytail: box filter on the stored (sRGB) values, slightly dark far away.
        let next = image::imageops::thumbnail(last, (w / 2).max(1), (h / 2).max(1));
        levels.push(next);
    }
}

/// Tool feedback drawn over the model: one flat color, project-local.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OverlayLines {
    pub color: [f32; 3],
    pub lines: Vec<([f64; 3], [f64; 3])>,
}

/// Vertices per buffer of a layer: whole triangles and lines, 72 MB, under the
/// smallest limit a device may have (256 MiB).
const LAYER_CHUNK: usize = 6_000_000;

/// A [`LayerMesh`] on the GPU.
struct Layer {
    id: u32,
    origin: [f64; 3],
    content: Content,
    /// Buffers of at most [`LAYER_CHUNK`] vertices, with their counts.
    fill: Vec<(wgpu::Buffer, u32)>,
    lines: Vec<(wgpu::Buffer, u32)>,
    ub: wgpu::Buffer,
    bg: wgpu::BindGroup,
}

struct Overlay {
    origin: [f64; 3],
    color: [f32; 3],
    lines: Vec<([f64; 3], [f64; 3])>,
    vb: wgpu::Buffer,
    n: u32,
    ub: wgpu::Buffer,
    bg: wgpu::BindGroup,
}

/// One chunk of points on the GPU.
struct CloudChunk {
    min: [f64; 3],
    size: [f64; 3],
    vb: wgpu::Buffer,
    n: u32,
    ub: wgpu::Buffer,
    bg: wgpu::BindGroup,
}

pub struct Renderer {
    cloud: wgpu::RenderPipeline,
    cloud_chunks: std::collections::HashMap<(u32, usize), CloudChunk>,
    /// What the next [`Renderer::draw`] shows, in draw order.
    cloud_draws: Vec<DrawChunk>,
    tri: wgpu::RenderPipeline,
    /// The plain faces' shading over [`TexVertex`]es: an image skipped.
    tri_skip: wgpu::RenderPipeline,
    xray: wgpu::RenderPipeline,
    xray_textured: wgpu::RenderPipeline,
    style: FaceStyle,
    edge: wgpu::RenderPipeline,
    /// `edge`, for while there is a section plane.
    edge_cut: wgpu::RenderPipeline,
    over: wgpu::RenderPipeline,
    free: wgpu::RenderPipeline,
    colors: ViewColors,
    flat: wgpu::RenderPipeline,
    layers: Vec<Layer>,
    bgl: wgpu::BindGroupLayout,
    textured: wgpu::RenderPipeline,
    image_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Images are stored as the target stores colors, so a texel comes out as
    /// the same face color would.
    image_format: wgpu::TextureFormat,
    images: Images,
    tiles: Vec<Tile>,
    overlays: Vec<Overlay>,
    culling: bool,
    section: Option<Section>,
    depth_format: wgpu::TextureFormat,
    /// `None`: the device has no stencil with 32-bit depth.
    fill: Option<Fill>,
}

impl Renderer {
    /// Pipelines for a color target of `format` with a depth buffer of
    /// [`Renderer::depth_format`]. A device with `DEPTH32FLOAT_STENCIL8` enabled
    /// also fills cut solids.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tile"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("render"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&bgl)],
            ..Default::default()
        });
        // 24-bit depth with stencil is too coarse for a city, so no fill instead.
        let stencil = device
            .features()
            .contains(wgpu::Features::DEPTH32FLOAT_STENCIL8);
        let depth_format = if stencil {
            wgpu::TextureFormat::Depth32FloatStencil8
        } else {
            wgpu::TextureFormat::Depth32Float
        };
        // Faces are pushed slightly back so coplanar edges win the depth test.
        let depth = |write: bool, bias| {
            Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: Some(write),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: Default::default(),
                bias,
            })
        };
        let face_bias = wgpu::DepthBiasState {
            constant: 2,
            slope_scale: 1.0,
            clamp: 0.0,
        };
        let target = [Some(wgpu::ColorTargetState {
            format,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let tri_attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Unorm8x4];
        let edge_attrs = wgpu::vertex_attr_array![0 => Float32x3];
        let pipeline = |vs: &str,
                        fs: &str,
                        stride: u64,
                        attrs: &[wgpu::VertexAttribute],
                        primitive,
                        depth_stencil| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(vs),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: stride,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: attrs,
                    })],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &target,
                }),
                primitive,
                depth_stencil,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let tri = pipeline(
            "vs",
            "fs",
            28,
            &tri_attrs,
            wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth(true, face_bias),
        );
        let [edge, edge_cut] = ["fs_edge_whole", "fs_edge"].map(|fs| {
            pipeline(
                "vs_edge",
                fs,
                12,
                &edge_attrs,
                wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::LineList,
                    ..Default::default()
                },
                depth(false, Default::default()),
            )
        });
        let free = pipeline(
            "vs_edge",
            "fs_line",
            12,
            &edge_attrs,
            wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::LineList,
                ..Default::default()
            },
            depth(false, Default::default()),
        );
        // Always on top: a rubber band must stay visible inside a solid.
        let over = pipeline(
            "vs_edge",
            "fs_overlay",
            12,
            &edge_attrs,
            wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::LineList,
                ..Default::default()
            },
            Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
        );
        // Blended, seen from both sides, no depth written. Faces are biased back,
        // so a fill lying in a ground face wins without a bias of its own.
        let flat = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("layer"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_edge"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 12,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &edge_attrs,
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_layer"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: depth(false, Default::default()),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let cloud_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cloud"),
            source: wgpu::ShaderSource::Wgsl(CLOUD_SHADER.into()),
        });
        let cloud_attrs = wgpu::vertex_attr_array![0 => Unorm16x4, 1 => Unorm8x4];
        let cloud = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cloud"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &cloud_module,
                entry_point: Some("vs_cloud"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<CloudPoint>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &cloud_attrs,
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &cloud_module,
                entry_point: Some("fs_cloud"),
                compilation_options: Default::default(),
                targets: &target,
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: depth(true, Default::default()),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let image_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("image"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("image"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let tex_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("textured"),
            source: wgpu::ShaderSource::Wgsl(TEXTURE_SHADER.into()),
        });
        let tex_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&bgl), Some(&image_bgl)],
            ..Default::default()
        });
        let tex_attrs = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32x3, 2 => Unorm8x4, 3 => Float32x2
        ];
        let textured = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("textured"),
            layout: Some(&tex_layout),
            vertex: wgpu::VertexState {
                module: &tex_module,
                entry_point: Some("vs_tex"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<TexVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &tex_attrs,
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &tex_module,
                entry_point: Some("fs_tex"),
                compilation_options: Default::default(),
                targets: &target,
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: depth(true, face_bias),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        // The other face styles: the same shaders and buffers.
        let styled = |module: &wgpu::ShaderModule,
                      layout: &wgpu::PipelineLayout,
                      (vs, fs): (&str, &str),
                      stride: u64,
                      attrs: &[wgpu::VertexAttribute],
                      xray: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("style"),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: stride,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: attrs,
                    })],
                },
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: xray.then_some(XRAY_BLEND),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    cull_mode: Some(wgpu::Face::Back),
                    ..Default::default()
                },
                depth_stencil: depth(!xray, face_bias),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let tex_stride = std::mem::size_of::<TexVertex>() as u64;
        let tri_skip = styled(
            &module,
            &layout,
            ("vs", "fs"),
            tex_stride,
            &tri_attrs,
            false,
        );
        let xray = styled(&module, &layout, ("vs", "fs"), 28, &tri_attrs, true);
        let xray_textured = styled(
            &tex_module,
            &tex_layout,
            ("vs_tex", "fs_tex"),
            tex_stride,
            &tex_attrs,
            true,
        );
        let fill = stencil.then(|| {
            // Back faces count up and front faces down, wrapping, so overlapping
            // solids add up.
            // ponytail: 8 bits; 256 solids inside one another read as none.
            let face = |pass_op| wgpu::StencilFaceState {
                pass_op,
                ..wgpu::StencilFaceState::IGNORE
            };
            let count = |layout, module, stride| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("count"),
                    layout: Some(layout),
                    vertex: wgpu::VertexState {
                        module,
                        entry_point: Some("vs_count"),
                        compilation_options: Default::default(),
                        buffers: &[Some(wgpu::VertexBufferLayout {
                            array_stride: stride,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &edge_attrs,
                        })],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module,
                        entry_point: Some("fs_count"),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format,
                            blend: None,
                            write_mask: wgpu::ColorWrites::empty(),
                        })],
                    }),
                    primitive: Default::default(),
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: depth_format,
                        depth_write_enabled: Some(false),
                        depth_compare: Some(wgpu::CompareFunction::Always),
                        stencil: wgpu::StencilState {
                            front: face(wgpu::StencilOperation::DecrementWrap),
                            back: face(wgpu::StencilOperation::IncrementWrap),
                            read_mask: 0xff,
                            write_mask: 0xff,
                        },
                        bias: Default::default(),
                    }),
                    multisample: Default::default(),
                    multiview_mask: None,
                    cache: None,
                })
            };
            let painted = wgpu::StencilFaceState {
                compare: wgpu::CompareFunction::NotEqual,
                ..wgpu::StencilFaceState::IGNORE
            };
            let paint = |xray: bool| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("cut"),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &module,
                        entry_point: Some("vs_edge"),
                        compilation_options: Default::default(),
                        buffers: &[Some(wgpu::VertexBufferLayout {
                            array_stride: 12,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &edge_attrs,
                        })],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &module,
                        entry_point: Some("fs_overlay"),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format,
                            blend: xray.then_some(XRAY_BLEND),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleStrip,
                        ..Default::default()
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: depth_format,
                        depth_write_enabled: Some(!xray),
                        depth_compare: Some(wgpu::CompareFunction::LessEqual),
                        stencil: wgpu::StencilState {
                            front: painted,
                            back: painted,
                            read_mask: 0xff,
                            write_mask: 0,
                        },
                        // Further back than faces: one lying in the plane wins.
                        bias: wgpu::DepthBiasState {
                            constant: 4,
                            slope_scale: 2.0,
                            clamp: 0.0,
                        },
                    }),
                    multisample: Default::default(),
                    multiview_mask: None,
                    cache: None,
                })
            };
            let ub = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("cut"),
                size: std::mem::size_of::<Uniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("cut"),
                layout: &bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ub.as_entire_binding(),
                }],
            });
            Fill {
                count: count(&layout, &module, 28),
                count_textured: count(&layout, &module, std::mem::size_of::<TexVertex>() as u64),
                paint: paint(false),
                paint_xray: paint(true),
                quad: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("cut"),
                    size: 4 * 12,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                ub,
                bg,
                on: false,
            }
        });
        let image_format = if format.is_srgb() {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        Renderer {
            textured,
            image_bgl,
            sampler,
            image_format,
            images: Images::default(),
            cloud,
            cloud_chunks: Default::default(),
            cloud_draws: Vec::new(),
            tri,
            tri_skip,
            xray,
            xray_textured,
            style: FaceStyle::default(),
            edge,
            edge_cut,
            over,
            free,
            colors: ViewColors::LIGHT,
            flat,
            layers: Vec::new(),
            bgl,
            tiles: Vec::new(),
            overlays: Vec::new(),
            culling: true,
            section: None,
            depth_format,
            fill,
        }
    }

    /// The format of the depth buffer [`Renderer::draw`] needs.
    pub fn depth_format(&self) -> wgpu::TextureFormat {
        self.depth_format
    }

    /// Whether cut solids are filled on this device.
    pub fn can_fill(&self) -> bool {
        self.fill.is_some()
    }

    /// The depth attachment of a pass for [`Renderer::draw`], cleared.
    pub fn depth_attachment<'a>(
        &self,
        view: &'a wgpu::TextureView,
    ) -> wgpu::RenderPassDepthStencilAttachment<'a> {
        wgpu::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.0),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: self.fill.is_some().then_some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(0),
                store: wgpu::StoreOp::Store,
            }),
        }
    }

    /// Cuts the view at `section`; `None`, or a plane that is off, cuts nothing.
    /// Takes effect at the next [`Renderer::prepare`] and
    /// [`Renderer::prepare_clouds`]. Uploads nothing.
    pub fn set_section(&mut self, section: Option<Section>) {
        self.section = section.filter(|s| s.active);
    }

    /// Takes effect at the next [`Renderer::prepare`].
    pub fn set_colors(&mut self, colors: ViewColors) {
        self.colors = colors;
    }

    /// Takes effect at the next [`Renderer::prepare`]. No mesh is uploaded again.
    pub fn set_face_style(&mut self, style: FaceStyle) {
        self.style = style;
    }

    /// What to clear the color target with, so that it matches the faded faces.
    pub fn clear_color(&self) -> wgpu::Color {
        let [r, g, b] = self.colors.background.map(f64::from);
        wgpu::Color { r, g, b, a: 1.0 }
    }

    /// One uniform buffer and its bind group.
    fn uniform(&self, device: &wgpu::Device) -> (wgpu::Buffer, wgpu::BindGroup) {
        let ub = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uniform"),
            size: std::mem::size_of::<Uniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: ub.as_entire_binding(),
            }],
        });
        (ub, bg)
    }

    /// Replaces what the overlay draws. Each group is one draw call, positions
    /// relative to its own first point, so precision holds at UTM.
    pub fn set_overlay(&mut self, device: &wgpu::Device, groups: &[OverlayLines]) {
        self.overlays = groups
            .iter()
            .filter(|g| !g.lines.is_empty())
            .map(|g| {
                let n = 2 * g.lines.len() as u32;
                let (ub, bg) = self.uniform(device);
                Overlay {
                    origin: g.lines[0].0,
                    color: g.color,
                    lines: g.lines.clone(),
                    // Filled by `prepare`, as what shows depends on the camera.
                    vb: device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("overlay"),
                        size: u64::from(n) * 12,
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    }),
                    n,
                    ub,
                    bg,
                }
            })
            .collect();
    }

    /// Uploads the tile whose frame sits at `origin` (project-local `f64`),
    /// replacing the one already there. Origins are computed, never typed, so
    /// the same tile has the same bits.
    pub fn add_tile(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        origin: [f64; 3],
        mesh: &TileMesh,
    ) {
        let tile = self.upload_tile(device, queue, origin, mesh);
        self.tiles
            .retain(|t| t.origin.map(f64::to_bits) != origin.map(f64::to_bits));
        self.tiles.push(tile);
        self.images.evict();
    }

    /// Draws `mesh`, in the frame at `origin`, in place of the named Objects and
    /// sketches of the tile there, until [`Renderer::clear_preview`] or the next
    /// [`Renderer::add_tile`] at that origin. One preview at a time. The fill of a cut still
    /// shows the tile as it is.
    pub fn set_preview(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        origin: [f64; 3],
        mesh: &TileMesh,
        objects: &BTreeSet<kernel::ObjectId>,
        sketches: &BTreeSet<kernel::SketchId>,
    ) {
        let mut tile = self.upload_tile(device, queue, origin, mesh);
        tile.preview = true;
        self.clear_preview();
        let there = |t: &&mut Tile| t.origin.map(f64::to_bits) == origin.map(f64::to_bits);
        if let Some(t) = self.tiles.iter_mut().find(there) {
            t.skip = Skip::new(&t.parts, t.textured.len(), objects, sketches);
        }
        self.tiles.push(tile);
        self.images.evict();
    }

    /// Takes the preview off and shows the whole tile again.
    pub fn clear_preview(&mut self) {
        if !self.has_preview() {
            return;
        }
        self.tiles.retain(|t| !t.preview);
        for t in &mut self.tiles {
            t.skip = Skip::default();
        }
        self.images.evict();
    }

    pub fn has_preview(&self) -> bool {
        self.tiles.iter().any(|t| t.preview)
    }

    fn upload_tile(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        origin: [f64; 3],
        mesh: &TileMesh,
    ) -> Tile {
        // Looked up while the old tile still holds them, so they are not read again.
        let textured: Vec<TileImage> = mesh
            .textured
            .iter()
            .map(|b| TileImage {
                image: self.image(device, queue, &b.image),
                vb: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("textured"),
                    contents: bytemuck::cast_slice(&b.verts),
                    usage: wgpu::BufferUsages::VERTEX,
                }),
                n: b.verts.len() as u32,
                n_solid: b.solid as u32,
            })
            .collect();
        let buf = |contents: &[u8], usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents,
                usage,
            })
        };
        let (ub, bg) = self.uniform(device);
        let bounds = mesh.bounds().map(|(lo, hi)| {
            let at = |p: [f32; 3]| std::array::from_fn(|k| origin[k] + f64::from(p[k]));
            (at(lo), at(hi))
        });
        Tile {
            origin,
            content: Content::new(bounds),
            vb: buf(
                bytemuck::cast_slice(&mesh.verts),
                wgpu::BufferUsages::VERTEX,
            ),
            ib: buf(
                bytemuck::cast_slice(&mesh.indices),
                wgpu::BufferUsages::INDEX,
            ),
            eb: buf(
                bytemuck::cast_slice(&mesh.edges),
                wgpu::BufferUsages::VERTEX,
            ),
            n_idx: mesh.indices.len() as u32,
            n_solid: mesh.solid as u32,
            n_edge: mesh.edges.len() as u32,
            n_solid_edge: mesh.sketch_from as u32,
            ub,
            bg,
            textured,
            parts: mesh.parts.clone(),
            skip: Skip::default(),
            preview: false,
        }
    }

    /// Uploads the flat layer `id`, replacing the one there.
    pub fn set_layer(&mut self, device: &wgpu::Device, id: u32, mesh: &LayerMesh) {
        let buf = |points: &[[f32; 3]]| {
            let one = |part: &[[f32; 3]]| {
                let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("layer"),
                    contents: bytemuck::cast_slice(part),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                (buffer, part.len() as u32)
            };
            points.chunks(LAYER_CHUNK).map(one).collect()
        };
        let (ub, bg) = self.uniform(device);
        self.remove_layer(id);
        self.layers.push(Layer {
            id,
            origin: mesh.origin,
            content: Content::new(mesh.bounds()),
            fill: buf(&mesh.fill),
            lines: buf(&mesh.lines),
            ub,
            bg,
        });
    }

    pub fn remove_layer(&mut self, id: u32) {
        self.layers.retain(|l| l.id != id);
    }

    pub fn clear_layers(&mut self) {
        self.layers.clear();
    }

    pub fn clear_tiles(&mut self) {
        self.tiles.clear();
        self.images.evict();
    }

    /// Images held for the tiles now uploaded.
    pub fn image_count(&self) -> usize {
        self.images.held.len()
    }

    /// Images read since the start, the unreadable ones included.
    pub fn images_decoded(&self) -> usize {
        self.images.decoded
    }

    /// The bind group of the image in `bytes`, uploading it the first time.
    fn image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bytes: &[u8],
    ) -> Arc<wgpu::BindGroup> {
        if let Some(held) = self.images.held.get(bytes) {
            return held.clone();
        }
        self.images.decoded += 1;
        let limit = device.limits().max_texture_dimension_2d;
        let levels = mips(
            wangungis_scene::texture::decode(bytes)
                .unwrap_or_else(|_| RgbaImage::from_pixel(1, 1, image::Rgba([255; 4]))),
            limit,
        );
        let (width, height) = levels[0].dimensions();
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("image"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: levels.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.image_format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (level, pixels) in levels.iter().enumerate() {
            let (width, height) = pixels.dimensions();
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    mip_level: level as u32,
                    ..texture.as_image_copy()
                },
                pixels.as_raw(),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: Some(height),
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }
        let view = texture.create_view(&Default::default());
        let bg = Arc::new(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("image"),
            layout: &self.image_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        }));
        self.images.held.insert(bytes.to_vec(), bg.clone());
        bg
    }

    /// Replaces one chunk of a cloud's points. None left: drops it.
    pub fn set_cloud_chunk(&mut self, device: &wgpu::Device, chunk: ChangedChunk<'_>) {
        let key = (chunk.id, chunk.chunk);
        if chunk.points.is_empty() {
            self.cloud_chunks.remove(&key);
            return;
        }
        let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("cloud"),
            contents: bytemuck::cast_slice(chunk.points),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let (ub, bg) = match self.cloud_chunks.remove(&key) {
            Some(old) => (old.ub, old.bg),
            None => {
                let ub = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("cloud"),
                    size: std::mem::size_of::<CloudUniform>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &self.bgl,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: ub.as_entire_binding(),
                    }],
                });
                (ub, bg)
            }
        };
        self.cloud_chunks.insert(
            key,
            CloudChunk {
                min: chunk.min,
                size: chunk.size,
                vb,
                n: chunk.points.len() as u32,
                ub,
                bg,
            },
        );
    }

    /// Drops one cloud from the GPU.
    pub fn remove_cloud(&mut self, id: u32) {
        self.cloud_chunks.retain(|k, _| k.0 != id);
    }

    pub fn clear_clouds(&mut self) {
        self.cloud_chunks.clear();
        self.cloud_draws.clear();
    }

    /// Sets what the next [`Renderer::draw`] shows of the clouds. `viewport`: the
    /// target's size in pixels, `scale`: pixels per screen point.
    pub fn prepare_clouds(
        &mut self,
        queue: &wgpu::Queue,
        camera: &Camera,
        draws: &[DrawChunk],
        viewport: [u32; 2],
        scale: f32,
        slice: Option<Slice>,
    ) {
        let view_proj = camera.view_proj_at_eye();
        let at = |p: [f64; 3], on: f32| {
            let r = sub(p, camera.eye).map(|x| x as f32);
            [r[0], r[1], r[2], on]
        };
        let (slice_min, slice_max) =
            slice.map_or(([0.0; 4], [0.0; 4]), |s| (at(s.min, 1.0), at(s.max, 1.0)));
        let cut = cut_for(self.section, camera.eye);
        self.cloud_draws.clear();
        for d in draws {
            let Some(c) = self.cloud_chunks.get(&(d.id, d.chunk)) else {
                continue;
            };
            // A quad's half size in clip units: a pixel is 2 / width of them, so half of
            // `px` pixels is `px / width`.
            let px = d.point_size * scale;
            let half_px = [
                px / viewport[0].max(1) as f32,
                px / viewport[1].max(1) as f32,
                0.0,
                0.0,
            ];
            // The f64 subtraction is the RTC step, as for tiles.
            let moved = std::array::from_fn(|k| c.min[k] + d.offset[k]);
            let o = sub(moved, camera.eye).map(|x| x as f32);
            let s = c.size.map(|x| x as f32);
            // Both Z are from before the offset, which moves them alike. A flat cloud
            // shows the middle of the ramp.
            let [low, high] = d.height;
            let (t0, t1) = if high > low {
                ((c.min[2] - low) / (high - low), c.size[2] / (high - low))
            } else {
                (0.5, 0.0)
            };
            let mode = match d.color_mode {
                ColorMode::File => 0.0,
                ColorMode::Height => 1.0,
                ColorMode::Class => 2.0,
            };
            let u = CloudUniform {
                view_proj,
                offset: [o[0], o[1], o[2], 0.0],
                scale: [s[0], s[1], s[2], 0.0],
                slice_min,
                slice_max,
                half_px,
                hidden: d.hidden_classes,
                ramp: [t0 as f32, t1 as f32, mode, 0.0],
                classes: CLASS_COLORS.map(|[r, g, b]| [r, g, b, 255]),
                cut,
            };
            queue.write_buffer(&c.ub, 0, bytemuck::bytes_of(&u));
            self.cloud_draws.push(*d);
        }
    }

    /// For tests: draws every tile and layer, in view or not, from the next
    /// [`Renderer::prepare`] on.
    #[doc(hidden)]
    pub fn set_culling(&mut self, on: bool) {
        self.culling = on;
    }

    /// Writes each uniform for `camera` and notes which tiles and layers it
    /// shows. Call before [`Renderer::draw`].
    pub fn prepare(&mut self, queue: &wgpu::Queue, camera: &Camera) {
        let view_proj = camera.view_proj_at_eye();
        let wide = |c: [f32; 3]| [c[0], c[1], c[2], 0.0];
        let (background, line) = (wide(self.colors.background), wide(self.colors.line));
        let culling = self.culling;
        let section = self.section;
        let cut = cut_for(section, camera.eye);
        let from_kept = f32::from(section.is_some_and(|s| !seen_from_removed(s, camera)));
        let see = |c: &mut Content| {
            c.seen = !culling
                || box_in_view(&view_proj, camera.eye, c.min, c.size)
                    && !section.is_some_and(|s| c.cut_away(s));
            c.seen
        };
        for t in &mut self.tiles {
            if !see(&mut t.content) {
                continue;
            }
            // The f64 subtraction is the RTC step: only the small result is narrowed.
            let o = sub(t.origin, camera.eye).map(|x| x as f32);
            let u = Uniform {
                view_proj,
                offset: [o[0], o[1], o[2], 0.0],
                // Unit vector; lights the two walls facing -x and -y differently.
                light: [-0.4, -0.6, 0.6928, from_kept],
                background,
                line,
                cut,
            };
            queue.write_buffer(&t.ub, 0, bytemuck::bytes_of(&u));
        }
        for l in &mut self.layers {
            if !see(&mut l.content) {
                continue;
            }
            let o = sub(l.origin, camera.eye).map(|x| x as f32);
            let u = Uniform {
                view_proj,
                offset: [o[0], o[1], o[2], 0.0],
                light: [0.0; 4],
                background,
                line,
                cut,
            };
            queue.write_buffer(&l.ub, 0, bytemuck::bytes_of(&u));
        }
        for o in &self.overlays {
            let d = sub(o.origin, camera.eye).map(|x| x as f32);
            let c = o.color;
            let u = Uniform {
                view_proj,
                offset: [d[0], d[1], d[2], 0.0],
                light: [c[0], c[1], c[2], 0.0],
                background,
                line,
                cut: NO_CUT,
            };
            queue.write_buffer(&o.ub, 0, bytemuck::bytes_of(&u));
            // Cut to the view here rather than leave it to the driver: lavapipe
            // loses a line of 200 m or more whole in a wide view, seemingly as its
            // clipped end lands too far off screen.
            // ponytail: every line, every frame; overlays hold few. Skip this
            // when the camera has not moved if a huge preview shows up in a profile.
            let verts: Vec<[f32; 3]> = o
                .lines
                .iter()
                .flat_map(|(a, b)| {
                    let (ea, eb) = (sub(*a, camera.eye), sub(*b, camera.eye));
                    // Out of view: no length, on a point out of view.
                    let (t0, t1) = visible_span(&view_proj, ea, eb).unwrap_or((0.0, 0.0));
                    let at = |t: f64| {
                        let start = sub(*a, o.origin);
                        let along = sub(*b, *a);
                        std::array::from_fn(|k| (start[k] + along[k] * t) as f32)
                    };
                    [at(t0), at(t1)]
                })
                .collect();
            queue.write_buffer(&o.vb, 0, bytemuck::cast_slice(&verts));
        }
        self.prepare_fill(queue, camera, view_proj);
    }

    /// Places the quad that paints the cut over what the solids in view reach.
    fn prepare_fill(&mut self, queue: &wgpu::Queue, camera: &Camera, view_proj: [[f32; 4]; 4]) {
        let Some(fill) = &mut self.fill else { return };
        fill.on = false;
        let Some(s) = self.section else { return };
        if self.style == FaceStyle::Wireframe {
            return;
        }
        // Seen from the side that is kept, a cut is inside its solid: no fill, but
        // in X-ray it shows through.
        let towards = seen_from_removed(s, camera);
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for t in self.tiles.iter().filter(|t| !t.preview) {
            let solid = t.n_solid > 0 || t.textured.iter().any(|i| i.n_solid > 0);
            if t.content.seen && solid {
                let c = &t.content;
                lo = std::array::from_fn(|k| lo[k].min(c.min[k]));
                hi = std::array::from_fn(|k| hi[k].max(c.min[k] + c.size[k]));
            }
        }
        if !(towards || self.style == FaceStyle::XRay) || lo[0] > hi[0] {
            return;
        }
        // A square in the plane, around the box's center dropped onto it, as
        // wide as the box's diagonal to every side.
        let mid: [f64; 3] = std::array::from_fn(|k| (lo[k] + hi[k]) / 2.0);
        let off = dot(s.normal, sub(mid, s.point));
        let half = dot(sub(hi, lo), sub(hi, lo)).sqrt() / 2.0 + 1.0;
        if off.abs() > half {
            return;
        }
        let axis = if s.normal[2].abs() < 0.9 {
            [0.0, 0.0, 1.0]
        } else {
            [1.0, 0.0, 0.0]
        };
        let u = norm_or(cross(axis, s.normal), [1.0, 0.0, 0.0]);
        let v = cross(s.normal, u);
        let corners = [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)].map(|(a, b)| {
            std::array::from_fn::<f32, 3, _>(|k| {
                (mid[k] - off * s.normal[k] - camera.eye[k] + half * (a * u[k] + b * v[k])) as f32
            })
        });
        queue.write_buffer(&fill.quad, 0, bytemuck::cast_slice(&corners));
        let [r, g, b] = CUT_FILL;
        let uniform = Uniform {
            view_proj,
            offset: [0.0; 4],
            light: [r, g, b, 0.0],
            background: [0.0; 4],
            line: [0.0; 4],
            cut: NO_CUT,
        };
        queue.write_buffer(&fill.ub, 0, bytemuck::bytes_of(&uniform));
        fill.on = true;
    }

    /// The fill of cut solids: counts the kept faces over and under each pixel,
    /// then paints the plane where the count says it is inside.
    fn draw_fill(&self, pass: &mut wgpu::RenderPass<'_>) -> usize {
        let Some(fill) = self.fill.as_ref().filter(|f| f.on) else {
            return 0;
        };
        let mut calls = 0;
        for t in self.tiles.iter().filter(|t| t.content.seen && !t.preview) {
            pass.set_bind_group(0, &t.bg, &[]);
            if t.n_solid > 0 {
                pass.set_pipeline(&fill.count);
                pass.set_vertex_buffer(0, t.vb.slice(..));
                pass.set_index_buffer(t.ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..t.n_solid, 0, 0..1);
                calls += 1;
            }
            for i in t.textured.iter().filter(|i| i.n_solid > 0) {
                pass.set_pipeline(&fill.count_textured);
                pass.set_vertex_buffer(0, i.vb.slice(..));
                pass.draw(0..i.n_solid, 0..1);
                calls += 1;
            }
        }
        pass.set_pipeline(if self.style == FaceStyle::XRay {
            &fill.paint_xray
        } else {
            &fill.paint
        });
        pass.set_bind_group(0, &fill.bg, &[]);
        pass.set_vertex_buffer(0, fill.quad.slice(..));
        pass.draw(0..4, 0..1);
        calls + 1
    }

    fn draw_clouds(&self, pass: &mut wgpu::RenderPass<'_>) -> usize {
        let mut calls = 0;
        if !self.cloud_draws.is_empty() {
            pass.set_pipeline(&self.cloud);
        }
        for d in &self.cloud_draws {
            let Some(c) = self.cloud_chunks.get(&(d.id, d.chunk)) else {
                continue;
            };
            pass.set_bind_group(0, &c.bg, &[]);
            pass.set_vertex_buffer(0, c.vb.slice(..));
            pass.draw(0..4, 0..d.count.min(c.n));
            calls += 1;
        }
        calls
    }

    /// Records the draws: per tile the faces, one per image, and the edges; then one per overlay
    /// group; empty buffers, and tiles and layers out of view, are skipped. Returns the number of draw calls issued.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) -> usize {
        let mut calls = 0;
        // X-ray: the faces of every tile first, so that no tile's tint another's edges.
        // Points before them: they have depth, faces in X-ray do not, and a point
        // behind a face is to be seen through it, not over it.
        if self.style == FaceStyle::XRay {
            calls += self.draw_clouds(pass);
            pass.set_blend_constant(wgpu::Color {
                r: XRAY_ALPHA,
                g: XRAY_ALPHA,
                b: XRAY_ALPHA,
                a: XRAY_ALPHA,
            });
            for t in self.tiles.iter().filter(|t| t.content.seen) {
                pass.set_bind_group(0, &t.bg, &[]);
                for run in around(0..t.n_idx, &t.skip.tris) {
                    pass.set_pipeline(&self.xray);
                    pass.set_vertex_buffer(0, t.vb.slice(..));
                    pass.set_index_buffer(t.ib.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(run, 0, 0..1);
                    calls += 1;
                }
                for (batch, i) in t.textured.iter().enumerate() {
                    for run in around(0..i.n, t.skip.textured(batch)) {
                        pass.set_pipeline(&self.xray_textured);
                        pass.set_bind_group(1, &*i.image, &[]);
                        pass.set_vertex_buffer(0, i.vb.slice(..));
                        pass.draw(run, 0..1);
                        calls += 1;
                    }
                }
            }
        }
        let opaque = matches!(self.style, FaceStyle::Shaded | FaceStyle::Textured);
        for t in self.tiles.iter().filter(|t| t.content.seen) {
            pass.set_bind_group(0, &t.bg, &[]);
            for run in around(0..t.n_idx, &t.skip.tris).filter(|_| opaque) {
                pass.set_pipeline(&self.tri);
                pass.set_vertex_buffer(0, t.vb.slice(..));
                pass.set_index_buffer(t.ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(run, 0, 0..1);
                calls += 1;
            }
            for (batch, i) in t.textured.iter().enumerate().filter(|_| opaque) {
                for run in around(0..i.n, t.skip.textured(batch)) {
                    if self.style == FaceStyle::Shaded {
                        pass.set_pipeline(&self.tri_skip);
                    } else {
                        pass.set_pipeline(&self.textured);
                        pass.set_bind_group(1, &*i.image, &[]);
                    }
                    pass.set_vertex_buffer(0, i.vb.slice(..));
                    pass.draw(run, 0..1);
                    calls += 1;
                }
            }
            // One call for both while the two colors are the same. Wireframe has no
            // faces under its lines, so all of them take the theme's line color.
            let solid = if self.style == FaceStyle::Wireframe {
                0
            } else if self.colors.line == EDGE {
                t.n_edge
            } else {
                t.n_solid_edge
            };
            let edge = if self.section.is_some() {
                &self.edge_cut
            } else {
                &self.edge
            };
            for (pipeline, run) in [(edge, 0..solid), (&self.free, solid..t.n_edge)] {
                for run in around(run, &t.skip.edges) {
                    pass.set_pipeline(pipeline);
                    pass.set_vertex_buffer(0, t.eb.slice(..));
                    pass.draw(run, 0..1);
                    calls += 1;
                }
            }
        }
        // After every tile's faces, as the count runs over all of them.
        calls += self.draw_fill(pass);
        if self.style != FaceStyle::XRay {
            calls += self.draw_clouds(pass);
        }
        // After what is solid: the fill blends over it.
        for l in self.layers.iter().filter(|l| l.content.seen) {
            pass.set_bind_group(0, &l.bg, &[]);
            for (pipeline, parts) in [(&self.flat, &l.fill), (&self.free, &l.lines)] {
                pass.set_pipeline(pipeline);
                for (buffer, n) in parts {
                    pass.set_vertex_buffer(0, buffer.slice(..));
                    pass.draw(0..*n, 0..1);
                    calls += 1;
                }
            }
        }
        for o in &self.overlays {
            pass.set_pipeline(&self.over);
            pass.set_bind_group(0, &o.bg, &[]);
            pass.set_vertex_buffer(0, o.vb.slice(..));
            pass.draw(0..o.n, 0..1);
            calls += 1;
        }
        calls
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(m: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 4] {
        std::array::from_fn(|r| (0..3).map(|c| m[c][r] * p[c]).sum::<f32>() + m[3][r])
    }

    /// Every triangle's winding normal agrees with its vertex normals.
    fn all_outward(m: &TileMesh) -> bool {
        let sub = |a: [f32; 3], b: [f32; 3]| std::array::from_fn::<f32, 3, _>(|i| a[i] - b[i]);
        m.indices.chunks(3).all(|t| {
            let v = |k: usize| &m.verts[t[k] as usize];
            let (e1, e2) = (sub(v(1).pos, v(0).pos), sub(v(2).pos, v(0).pos));
            let g = [
                e1[1] * e2[2] - e1[2] * e2[1],
                e1[2] * e2[0] - e1[0] * e2[2],
                e1[0] * e2[1] - e1[1] * e2[0],
            ];
            (0..3).map(|i| g[i] * v(0).nrm[i]).sum::<f32>() > 0.0
        })
    }

    #[test]
    fn mirrored_instance_keeps_faces_outward() {
        use kernel::{Document, Plane, Point3, Transform, Vec3};
        let mut doc = Document::new();
        let ring = [
            Point3::new(0.0, 0.0, 0.0),
            Point3::new(5.0, 0.0, 0.0),
            Point3::new(5.0, 4.0, 0.0),
            Point3::new(0.0, 4.0, 0.0),
        ];
        let sk = doc.add_sketch(Plane::from_polygon(&ring).unwrap());
        let s = doc.sketch_mut(sk).unwrap();
        for k in 0..4 {
            s.add_segment(ring[k], ring[(k + 1) % 4]).unwrap();
        }
        let r = doc.extrudable_regions(sk).unwrap();
        doc.extrude_region(sk, r[0], 3.0).unwrap();
        let node = doc.top_level_nodes()[0];
        let (_, inst, _) = doc.make_component(&[node]).unwrap();
        let plain = TileMesh::from_document(&doc).unwrap();
        assert_eq!(plain.triangle_count(), 12);
        assert!(all_outward(&plain), "un-mirrored instance");
        doc.transform_selection(
            &[kernel::NodeId::Instance(inst)],
            &[],
            &Transform::scale(Vec3::new(-1.0, 1.0, 1.0)),
        )
        .unwrap();
        assert!(doc.instance_pose(inst).unwrap().determinant() < 0.0);
        let mirrored = TileMesh::from_document(&doc).unwrap();
        assert_eq!(mirrored.triangle_count(), 12);
        assert!(all_outward(&mirrored), "mirrored instance");
    }

    #[test]
    fn visible_span_cuts_a_line_to_the_view() {
        let cam = Camera {
            eye: [0.0, 0.0, 0.0],
            target: [0.0, 10.0, 0.0],
            up: [0.0, 0.0, 1.0],
            projection: Projection::Perspective { fovy: 0.8 },
            aspect: 2.0,
            near: 0.5,
            far: 100.0,
        };
        let m = cam.view_proj_at_eye();
        let span = |a, b| visible_span(&m, a, b);
        // Wholly inside: untouched.
        assert_eq!(span([-1.0, 10.0, 0.0], [1.0, 10.0, 0.0]), Some((0.0, 1.0)));
        // Wholly off to one side, past the far plane, or behind the eye: nothing.
        assert_eq!(span([500.0, 10.0, 0.0], [600.0, 10.0, 0.0]), None);
        assert_eq!(span([0.0, 200.0, 0.0], [0.0, 300.0, 0.0]), None);
        assert_eq!(span([-1.0, -10.0, 0.0], [1.0, -10.0, 0.0]), None);
        // From behind the eye to the far side: starts at the near plane, ends at the far.
        let (t0, t1) = span([0.0, -100.0, 0.0], [0.0, 300.0, 0.0]).unwrap();
        assert!((-100.0 + 400.0 * t0 - 0.5).abs() < 1e-3, "{t0}");
        assert!((-100.0 + 400.0 * t1 - 100.0).abs() < 1e-3, "{t1}");
        // Across the view, wider than it: symmetric, and inside what the fov allows.
        let half = 10.0 * (0.4f64).tan() * 2.0;
        let (t0, t1) = span([-1000.0, 10.0, 0.0], [1000.0, 10.0, 0.0]).unwrap();
        assert!((-1000.0 + 2000.0 * t0 + half).abs() < 1e-3, "{t0}");
        assert!((-1000.0 + 2000.0 * t1 - half).abs() < 1e-3, "{t1}");
        // Both ends out, passing the view by on the outside of a corner: nothing.
        assert_eq!(span([100.0, 10.0, 0.0], [10.0, 0.0, 0.0]), None);
    }

    #[test]
    fn straight_down_and_degenerate_views_are_finite() {
        let mut cam = Camera {
            eye: [5.0, 5.0, 100.0],
            target: [5.0, 5.0, 0.0],
            up: [0.0, 0.0, 1.0],
            projection: Projection::Perspective { fovy: 0.8 },
            aspect: 1.0,
            near: 0.5,
            far: 500.0,
        };
        assert!(
            cam.view_proj_at_eye()
                .iter()
                .flatten()
                .all(|v| v.is_finite()),
            "top-down view"
        );
        cam.target = cam.eye;
        assert!(
            cam.view_proj_at_eye()
                .iter()
                .flatten()
                .all(|v| v.is_finite()),
            "eye == target"
        );
        cam.target = [5.0, 5.0, 0.0];
        let c = clip(&cam.view_proj_at_eye(), [0.0, 0.0, -100.0]);
        assert!(
            c[3] > 0.0 && (c[0] / c[3]).abs() < 1e-5 && (c[1] / c[3]).abs() < 1e-5,
            "top-down target not centered: {c:?}"
        );
    }

    #[test]
    fn target_projects_to_screen_center_in_front() {
        let cam = Camera {
            eye: [430_010.0, 9_150_020.0, 30.0],
            target: [430_000.0, 9_150_000.0, 5.0],
            up: [0.0, 0.0, 1.0],
            projection: Projection::Perspective { fovy: 0.8 },
            aspect: 1.5,
            near: 0.5,
            far: 500.0,
        };
        let m = cam.view_proj_at_eye();
        // The target relative to the eye, computed in f64 as the renderer does.
        let rel = sub(cam.target, cam.eye).map(|x| x as f32);
        let c = clip(&m, rel);
        assert!(c[3] > 0.0, "target behind the camera");
        assert!(
            (c[0] / c[3]).abs() < 1e-5 && (c[1] / c[3]).abs() < 1e-5,
            "not centered: {c:?}"
        );
        let depth = c[2] / c[3];
        assert!((0.0..1.0).contains(&depth), "outside depth range: {depth}");
    }

    /// Triangles as sorted corners on a 0.1 mm grid, with whether they are faded.
    fn triangles(m: &TileMesh) -> Vec<([[i64; 3]; 3], bool)> {
        let mut out: Vec<_> = m
            .indices
            .chunks(3)
            .map(|t| {
                let at = |k: usize| m.verts[t[k] as usize].pos;
                let mut c: [[i64; 3]; 3] =
                    std::array::from_fn(|k| at(k).map(|v| (f64::from(v) * 1e4).round() as i64));
                c.sort_unstable();
                (c, m.verts[t[0] as usize].color[3] == FADED)
            })
            .collect();
        out.sort_unstable();
        out
    }

    /// While a component is open its other copies stay, faded, and show each edit,
    /// undo and redo as the closed tile would: also a copy in a group and one inside
    /// another component, rotated and mirrored.
    #[test]
    fn copies_follow_the_open_component() {
        use inference::{Axis, PickRay};
        use kernel::{NodeId, Point3, Transform, Vec3};
        use std::num::NonZeroU32;
        use wangungis_scene::project::{Project, TileKey};
        use wangungis_tools::{Movable, Scene, Selection};

        let key = TileKey::ORIGIN;
        let ground =
            kernel::Plane::from_point_normal(Point3::ORIGIN, Vec3::new(0.0, 0.0, 1.0)).unwrap();
        let add = |s: &mut Scene, x: f64, y: f64| {
            let p = |a: f64, b: f64| Point3::new(x + a, y + b, 0.0);
            let r = [p(0.0, 0.0), p(4.0, 0.0), p(4.0, 3.0), p(0.0, 3.0)];
            let segs: Vec<_> = (0..4).map(|k| (r[k], r[(k + 1) % 4])).collect();
            let drawn = s.draw(None, ground, &segs).unwrap();
            let sk = drawn.sketch.unwrap();
            let region = s.project().tiles[&key].extrudable_regions(sk).unwrap()[0];
            s.extrude(key, sk, region, 2.0).unwrap();
        };
        let mut s = Scene::new(Project::new(None).unwrap());
        add(&mut s, 0.0, 0.0);
        let first = s.project().tiles[&key].top_level_nodes();
        let open = s.make_component(key, &first).unwrap();
        let copy = |s: &mut Scene, dy: f64| {
            let before = s.project().tiles[&key].instance_ids();
            let m = Movable::Node {
                tile: key,
                node: open,
            };
            let step = Transform::translation(Vec3::new(0.0, dy, 0.0));
            s.copy(&m, &step, NonZeroU32::MIN).unwrap();
            let after = s.project().tiles[&key].instance_ids();
            NodeId::Instance(*after.iter().find(|i| !before.contains(i)).unwrap())
        };
        // A plain copy, a turned one, a mirrored one, one in a group, one in a component.
        copy(&mut s, 10.0);
        let turned = copy(&mut s, 20.0);
        let turn = Transform::rotation(Vec3::new(0.0, 0.0, 1.0), 0.7).unwrap();
        s.transform_nodes(key, &[turned], &turn).unwrap();
        let mirrored = copy(&mut s, 30.0);
        let m = Movable::Node {
            tile: key,
            node: mirrored,
        };
        let at = s.movable_center(&m).unwrap();
        s.mirror(&Selection::One(m), at, Axis::X, false).unwrap();
        let grouped = copy(&mut s, 40.0);
        s.group(key, &[grouped]).unwrap();
        let nested = copy(&mut s, 50.0);
        s.make_component(key, &[nested]).unwrap();

        let copies = 6;
        s.enter(key, open).unwrap();
        // The open one is drawn solid, the other five faded, and all are what closing
        // would leave.
        let check = |s: &Scene, per_copy: usize, when: &str| {
            let doc = &s.project().tiles[&key];
            let live = triangles(&TileMesh::from_document(doc).unwrap());
            let closed = TileMesh::from_document(&doc.session_closed()).unwrap();
            let shape = |t: &[([[i64; 3]; 3], bool)]| t.iter().map(|t| t.0).collect::<Vec<_>>();
            assert_eq!(shape(&live), shape(&triangles(&closed)), "{when}");
            assert_eq!(live.len(), per_copy * copies, "{when}");
            let faded = live.iter().filter(|t| t.1).count();
            assert_eq!(faded, per_copy * (copies - 1), "{when}");
            assert_eq!(
                TileMesh::from_document(doc).unwrap().edges.len(),
                closed.edges.len(),
                "{when}"
            );
            live
        };
        let start = check(&s, 12, "opened");

        // Push the top of the open box, move it, then add a second box.
        let top = |s: &mut Scene| {
            let ray = PickRay {
                origin: Point3::new(2.0, 1.5, 50.0),
                direction: Vec3::new(0.0, 0.0, -1.0),
            };
            s.editable_face(&ray).expect("the open box")
        };
        let face = top(&mut s);
        s.push_pull(face.tile, face.source, 1.0).unwrap();
        let pushed = check(&s, 12, "push");
        assert_ne!(pushed, start);
        let member = s.project().tiles[&key].session_direct_members().unwrap()[0];
        let by = Transform::translation(Vec3::new(1.0, 0.0, 0.0));
        s.transform_nodes(key, &[member], &by).unwrap();
        let moved = check(&s, 12, "move");
        assert_ne!(moved, pushed);
        add(&mut s, 0.0, 5.0);
        let added = check(&s, 24, "add");

        // Drawing and pulling are two steps.
        s.undo().unwrap();
        s.undo().unwrap();
        assert_eq!(check(&s, 12, "undo add"), moved);
        s.undo().unwrap();
        assert_eq!(check(&s, 12, "undo move"), pushed);
        s.undo().unwrap();
        assert_eq!(check(&s, 12, "undo push"), start);
        for want in [&pushed, &moved] {
            s.redo().unwrap();
            assert_eq!(&check(&s, 12, "redo"), want);
        }
        s.redo().unwrap();
        s.redo().unwrap();
        assert_eq!(check(&s, 24, "redo add"), added);
        s.leave().unwrap();
        let closed = triangles(&TileMesh::from_document(&s.project().tiles[&key]).unwrap());
        let shape = |t: &[([[i64; 3]; 3], bool)]| t.iter().map(|t| t.0).collect::<Vec<_>>();
        assert_eq!(shape(&closed), shape(&added));
        assert!(closed.iter().all(|t| !t.1));
    }

    /// While a group or component is open, also one inside another, every colour by
    /// tag is the one it has when all is closed.
    #[test]
    fn tag_colours_are_the_same_while_something_is_open() {
        use kernel::{NodeId, Point3, Transform, Vec3};

        let tag = |name: &str| vec![name.to_owned()];
        let colors = TagColors::from([
            (tag("red"), [255, 0, 0]),
            (tag("green"), [0, 255, 0]),
            (tag("blue"), [0, 0, 255]),
        ]);
        let mut doc = kernel::Document::new();
        let add = |doc: &mut kernel::Document, x: f64| {
            let p = |a: f64, b: f64| Point3::new(x + a, b, 0.0);
            let ring = [p(0.0, 0.0), p(4.0, 0.0), p(4.0, 3.0), p(0.0, 3.0)];
            let sk = doc.add_sketch(kernel::Plane::from_polygon(&ring).unwrap());
            for k in 0..4 {
                let sketch = doc.sketch_mut(sk).unwrap();
                sketch.add_segment(ring[k], ring[(k + 1) % 4]).unwrap();
            }
            let region = doc.extrudable_regions(sk).unwrap()[0];
            NodeId::Object(doc.extrude_region(sk, region, 3.0).unwrap().0)
        };
        let step = |y: f64| Transform::translation(Vec3::new(0.0, y, 0.0));
        // Two copies of one box, tagged differently, beside a plain box, a box in a
        // group, and a tagged one: all in a tagged component that is placed twice.
        let one = add(&mut doc, 0.0);
        let (small, first, _) = doc.make_component(&[one]).unwrap();
        let (second, _) = doc.place_instance(small, step(8.0)).unwrap();
        doc.add_node_tag(NodeId::Instance(first), tag("red"))
            .unwrap();
        doc.add_node_tag(NodeId::Instance(second), tag("blue"))
            .unwrap();
        let plain = add(&mut doc, 10.0);
        let deep = add(&mut doc, 20.0);
        let (group, _) = doc.group_nodes(&[deep]).unwrap();
        let own = add(&mut doc, 30.0);
        doc.add_node_tag(own, tag("blue")).unwrap();
        let members = [
            NodeId::Instance(first),
            NodeId::Instance(second),
            plain,
            NodeId::Group(group),
            own,
        ];
        let (big, outer, _) = doc.make_component(&members).unwrap();
        doc.place_instance(big, step(50.0)).unwrap();
        doc.add_node_tag(NodeId::Instance(outer), tag("green"))
            .unwrap();
        let bystander = add(&mut doc, 100.0);
        let (wide, _) = doc.group_nodes(&[bystander]).unwrap();
        doc.add_node_tag(NodeId::Group(wide), tag("red")).unwrap();

        // Every corner with its colour, whatever fades.
        let look = |doc: &kernel::Document| {
            let m = TileMesh::from_document_by_tag(doc, Some(&colors)).unwrap();
            let corner = |i: &u32| {
                let v = &m.verts[*i as usize];
                (
                    v.pos.map(|c| (f64::from(c) * 1e4).round() as i64),
                    [v.color[0], v.color[1], v.color[2]],
                )
            };
            let mut all: Vec<_> = m.indices.iter().map(corner).collect();
            all.sort_unstable();
            all
        };
        let closed = look(&doc);
        // Boxes in each colour: 36 corners a box. The untagged copy of the big
        // component leaves two boxes without a colour.
        for (color, boxes) in [([255, 0, 0], 3), ([0, 0, 255], 4), ([0, 255, 0], 2)] {
            let found = closed.iter().filter(|c| c.1 == color).count();
            assert_eq!(found, boxes * 36, "{color:?}");
        }
        let opened = |doc: &kernel::Document, what: &str| assert!(look(doc) == closed, "{what}");
        let mut beside = doc.clone();
        beside.open_group_session(wide).unwrap();
        opened(&beside, "the group beside it");
        doc.open_explode_session(outer).unwrap();
        opened(&doc, "the component");
        for node in doc.session_direct_members().unwrap() {
            let mut doc = doc.clone();
            match node {
                NodeId::Group(g) => doc.open_group_session(g).unwrap(),
                NodeId::Instance(i) => doc.open_explode_session(i).unwrap(),
                NodeId::Object(_) => continue,
            };
            opened(&doc, "what is in it");
        }
    }

    /// A building inside an open component: its other copies show the level of detail on
    /// screen, though Hew then lists the definition in another order.
    #[test]
    fn copies_of_a_building_keep_the_level_of_detail() {
        use kernel::{NodeId, Point3, Transform, Vec3};
        use std::num::NonZeroU32;
        use wangungis_scene::project::{Project, TileKey};
        use wangungis_tools::{Movable, Part, PartPlace, Prism, Scene};

        let key = TileKey::ORIGIN;
        for (lod, deeper) in [(1, false), (2, false), (3, false), (1, true), (3, true)] {
            let mut s = Scene::new(Project::new(None).unwrap());
            s.add_footprints(&[Prism {
                outer: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 8.0], [0.0, 8.0]],
                holes: vec![],
                height: 6.0,
                attrs: vec![],
            }])
            .unwrap();
            let o = s.project().tiles[&key].visible_object_ids()[0];
            let balcony = Part::Balcony {
                width: 2.4,
                depth: 1.2,
                slab: 0.15,
                parapet_height: 1.0,
                parapet_thickness: 0.1,
            };
            let place = PartPlace {
                tile: key,
                object: Some(o),
                at: Point3::new(5.0, 0.0, 3.0),
                outward: Vec3::new(0.0, -1.0, 0.0),
            };
            s.add_part(&place, &balcony).unwrap();
            s.make_lower_lods(key, NodeId::Object(o)).unwrap();
            let group = NodeId::Group(
                s.project().tiles[&key]
                    .node_parent(NodeId::Object(o))
                    .unwrap(),
            );
            s.show_lod(key, group, lod).unwrap();
            let open = s.make_component(key, &[group]).unwrap();
            let copy = Movable::Node {
                tile: key,
                node: open,
            };
            let by = Transform::translation(Vec3::new(30.0, 0.0, 0.0));
            s.copy(&copy, &by, NonZeroU32::MIN).unwrap();
            // The copy lies east of x = 25.
            let copy_triangles = |s: &Scene| {
                let mut t = triangles(&TileMesh::from_document(&s.project().tiles[&key]).unwrap());
                t.retain(|t| t.0[0][0] > 250_000);
                t.into_iter().map(|t| t.0).collect::<Vec<_>>()
            };
            let closed = copy_triangles(&s);
            s.enter(key, open).unwrap();
            if deeper {
                let inner = s.project().tiles[&key].session_direct_members().unwrap()[0];
                s.enter(key, inner).unwrap();
            }
            assert_eq!(copy_triangles(&s), closed, "lod {lod} deeper {deeper}");
        }
    }

    /// Everything a mesh draws, less what `skip` names: the corners of its
    /// triangles with their colour (and place in an image), and its lines.
    fn drawn(m: &TileMesh, skip: &Skip) -> (Vec<String>, Vec<String>) {
        let corner = |v: &Vertex| format!("{:?} {:?} {:?}", v.pos, v.nrm, v.color);
        let mut tris: Vec<String> = around(0..m.indices.len() as u32, &skip.tris)
            .flat_map(|r| m.indices[r.start as usize..r.end as usize].chunks(3))
            .map(|t| t.iter().map(|&i| corner(&m.verts[i as usize])).collect())
            .collect();
        for (batch, b) in m.textured.iter().enumerate() {
            for r in around(0..b.verts.len() as u32, skip.textured(batch)) {
                let verts = &b.verts[r.start as usize..r.end as usize];
                tris.extend(verts.chunks(3).map(|t| {
                    t.iter()
                        .map(|v| format!("{} {:?}", corner(&v.base), v.uv))
                        .collect::<String>()
                }));
            }
        }
        let mut lines: Vec<String> = around(0..m.edges.len() as u32, &skip.edges)
            .flat_map(|r| m.edges[r.start as usize..r.end as usize].chunks(2))
            .map(|l| format!("{l:?}"))
            .collect();
        tris.sort();
        lines.sort();
        (tris, lines)
    }

    /// Leaving an Object or a sketch out of a mesh is the mesh of the document
    /// without it, and meshing it alone is all that was left out.
    #[test]
    fn a_part_left_out_of_a_mesh_is_a_document_without_it() {
        let mut doc = kernel::Document::new();
        let mut boxes = Vec::new();
        for x in [0.0, 8.0, 16.0] {
            let p = |a: f64, b: f64| kernel::Point3::new(x + a, b, 0.0);
            let ring = [p(0.0, 0.0), p(4.0, 0.0), p(4.0, 3.0), p(0.0, 3.0)];
            let sk = doc.add_sketch(kernel::Plane::from_polygon(&ring).unwrap());
            for k in 0..4 {
                let sketch = doc.sketch_mut(sk).unwrap();
                sketch.add_segment(ring[k], ring[(k + 1) % 4]).unwrap();
            }
            let region = doc.extrudable_regions(sk).unwrap()[0];
            boxes.push(doc.extrude_region(sk, region, 3.0).unwrap().0);
        }
        // The first is painted with an image, and two drawings lie beside them.
        let texture = kernel::Texture {
            image: vec![1, 2, 3],
            format: kernel::ImageFormat::Png,
            world_size: [1.0, 1.0],
        };
        let white = kernel::Rgba8::rgb(255, 255, 255);
        let image = doc.add_material(kernel::Material::textured("image", white, texture));
        let faces: Vec<_> = doc.object(boxes[0]).unwrap().faces().keys().collect();
        for &face in &faces[..3] {
            doc.paint_face(boxes[0], face, Some(image)).unwrap();
        }
        let mut sketches = Vec::new();
        for y in [10.0, 20.0] {
            let p = |a: f64, b: f64| kernel::Point3::new(a, y + b, 0.0);
            let ring = [p(0.0, 0.0), p(2.0, 0.0), p(2.0, 2.0), p(0.0, 2.0)];
            let sk = doc.add_sketch(kernel::Plane::from_polygon(&ring).unwrap());
            for k in 0..4 {
                let sketch = doc.sketch_mut(sk).unwrap();
                sketch.add_segment(ring[k], ring[(k + 1) % 4]).unwrap();
            }
            sketches.push(sk);
        }
        let whole = TileMesh::from_document(&doc).unwrap();
        let none = BTreeSet::new();
        let no_sketch = BTreeSet::new();
        assert_eq!(whole.textured.len(), 1);
        for &gone in &boxes {
            let objects = BTreeSet::from([gone]);
            let skip = Skip::new(&whole.parts, 1, &objects, &no_sketch);
            let rest = boxes.iter().copied().filter(|&o| o != gone).collect();
            let all = sketches.iter().copied().collect();
            let without = TileMesh::from_parts(&doc, &rest, &all).unwrap();
            assert_eq!(drawn(&whole, &skip), drawn(&without, &Skip::default()));
            let mut hidden = doc.clone();
            hidden.set_node_user_hidden(kernel::NodeId::Object(gone), true);
            let without = TileMesh::from_document(&hidden).unwrap();
            assert_eq!(drawn(&whole, &skip), drawn(&without, &Skip::default()));
        }
        for &gone in &sketches {
            let skip = Skip::new(&whole.parts, 1, &none, &BTreeSet::from([gone]));
            let alone = TileMesh::from_parts(&doc, &none, &BTreeSet::from([gone])).unwrap();
            let rest = sketches.iter().copied().filter(|&s| s != gone).collect();
            let all = boxes.iter().copied().collect();
            let without = TileMesh::from_parts(&doc, &all, &rest).unwrap();
            assert_eq!(drawn(&whole, &skip), drawn(&without, &Skip::default()));
            assert_eq!(drawn(&alone, &Skip::default()).1.len(), 4);
        }
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn a_run_around_holes_keeps_only_what_is_between_them() {
        let pieces = |run, holes: &[Range<u32>]| around(run, holes).collect::<Vec<_>>();
        assert_eq!(pieces(0..10, &[]), [0..10]);
        assert_eq!(pieces(0..0, &[]), []);
        assert_eq!(pieces(0..10, &[0..3, 3..5, 8..10]), [5..8]);
        assert_eq!(pieces(4..10, &[0..2, 3..5, 12..15]), [5..10]);
        assert_eq!(pieces(0..10, &[0..10]), []);
    }
}
