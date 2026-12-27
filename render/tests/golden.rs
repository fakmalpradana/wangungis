//! Golden-image precision test (closes the render half of spike S2, ADR-003):
//! the same box must render identically whether its tile sits at the origin,
//! 40 km out, or at full UTM coordinates, as long as the camera moves with it.
//! Negative control: the same scene WITHOUT RTC (geometry baked at UTM in
//! f32) must render visibly wrong, which proves the test can fail.
//!
//! Needs a GPU adapter (CI: Metal, lavapipe, WARP). Without one the tests
//! skip, unless WANGUNGIS_REQUIRE_GPU is set, in which case they fail.

use std::collections::BTreeSet;

use kernel::{
    Document, ImageFormat, Material, ObjectId, Plane, Point3, Rgba8, Texture, UvFrame, Vec3,
};
use wangungis_pointcloud::{ChangedChunk, CloudPoint, ColorMode, DrawChunk, Slice, class_color};
use wangungis_render::{
    Camera, FaceStyle, LayerMesh, LayerPolygon, OverlayLines, Projection, Renderer, Section,
    TileMesh, ViewColors,
};
use wangungis_scene::project::Project;

const W: u32 = 256;
const H: u32 = 256;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// GPU tests run one at a time: Windows WARP crashed (0xc0000005) once with
/// three devices created in parallel (PR #7 CI, release). Assumed driver race.
static GPU_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    // Hardware first, then the software fallback; a device must come up too.
    let found = [false, true].into_iter().find_map(|fallback| {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            force_fallback_adapter: fallback,
            ..Default::default()
        }))
        .ok()?;
        let info = adapter.get_info();
        // As the app asks: with it, cut solids are filled.
        let dq = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: adapter.features() & wgpu::Features::DEPTH32FLOAT_STENCIL8,
            ..Default::default()
        }))
        .ok()?;
        eprintln!("adapter: {} ({:?})", info.name, info.backend);
        Some(dq)
    });
    if found.is_none() {
        assert!(
            std::env::var_os("WANGUNGIS_REQUIRE_GPU").is_none(),
            "no usable GPU device but WANGUNGIS_REQUIRE_GPU is set"
        );
        eprintln!("SKIP: no usable GPU device");
    }
    found
}

/// Axis-aligned 5 x 4.244 x 3 m box with its corner at (x, y, 0). Axis-aligned
/// boxes are accepted by the kernel even at UTM (spike S2), which the
/// negative control needs.
fn box_doc(x: f64, y: f64) -> Document {
    let mut doc = Document::new();
    add_box(&mut doc, x, y);
    doc
}

fn add_box(doc: &mut Document, x: f64, y: f64) -> ObjectId {
    let p = |a: f64, b: f64| Point3::new(x + a, y + b, 0.0);
    let ring = [p(0.0, 0.0), p(5.0, 0.0), p(5.0, 4.244), p(0.0, 4.244)];
    let sk = doc.add_sketch(Plane::from_polygon(&ring).unwrap());
    let s = doc.sketch_mut(sk).unwrap();
    for k in 0..4 {
        s.add_segment(ring[k], ring[(k + 1) % 4]).unwrap();
    }
    let r = doc.extrudable_regions(sk).unwrap();
    doc.extrude_region(sk, r[0], 3.0).unwrap().0
}

fn face_with_normal(doc: &Document, object: ObjectId, normal: Vec3) -> kernel::FaceId {
    doc.object(object)
        .unwrap()
        .faces()
        .iter()
        .find(|(_, face)| {
            let n = face.plane.normal();
            (n.x - normal.x).abs() < 1e-9
                && (n.y - normal.y).abs() < 1e-9
                && (n.z - normal.z).abs() < 1e-9
        })
        .map(|(id, _)| id)
        .unwrap()
}

/// Camera looking at the box whose corner is at `at` (project-local).
fn camera(at: [f64; 3]) -> Camera {
    let o = |d: [f64; 3]| [at[0] + d[0], at[1] + d[1], at[2] + d[2]];
    Camera {
        eye: o([-6.0, -9.0, 7.0]),
        target: o([2.5, 2.122, 1.5]),
        up: [0.0, 0.0, 1.0],
        projection: Projection::Perspective { fovy: 0.8 },
        aspect: W as f32 / H as f32,
        near: 0.5,
        far: 200.0,
    }
}

/// Renders `tiles` (frame origin, kernel document) and returns RGBA8 pixels
/// plus the draw-call count.
fn render(
    dq: &(wgpu::Device, wgpu::Queue),
    tiles: &[([f64; 3], &Document)],
    cam: &Camera,
) -> (Vec<u8>, usize) {
    let mut r = Renderer::new(&dq.0, FORMAT);
    for (origin, doc) in tiles {
        r.add_tile(
            &dq.0,
            &dq.1,
            *origin,
            &TileMesh::from_document(doc).unwrap(),
        );
    }
    shoot(dq, &mut r, cam)
}

/// Draws `r` from `cam` into a fresh target.
fn shoot(dq: &(wgpu::Device, wgpu::Queue), r: &mut Renderer, cam: &Camera) -> (Vec<u8>, usize) {
    shoot_on(dq, r, cam, wgpu::Color::WHITE)
}

fn shoot_on(
    dq: &(wgpu::Device, wgpu::Queue),
    r: &mut Renderer,
    cam: &Camera,
    clear: wgpu::Color,
) -> (Vec<u8>, usize) {
    let (device, queue) = dq;
    let tex = |format, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let color = tex(
        FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let depth = tex(r.depth_format(), wgpu::TextureUsages::RENDER_ATTACHMENT);
    let (cv, dv) = (
        color.create_view(&Default::default()),
        depth.create_view(&Default::default()),
    );
    let row = (W * 4).div_ceil(256) * 256;
    let out = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (row * H) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    r.prepare(queue, cam);
    let mut enc = device.create_command_encoder(&Default::default());
    let draws = {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &cv,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(r.depth_attachment(&dv)),
            ..Default::default()
        });
        r.draw(&mut pass)
    };
    enc.copy_texture_to_buffer(
        color.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &out,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(H),
            },
        },
        wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([enc.finish()]);
    out.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = out.slice(..).get_mapped_range().expect("mapped");
    let px = (0..H as usize)
        .flat_map(|y| data[y * row as usize..y * row as usize + (W * 4) as usize].to_vec())
        .collect();
    (px, draws)
}

/// Fraction of pixels whose largest channel difference exceeds 16/255.
fn diff(a: &[u8], b: &[u8]) -> f64 {
    let bad = a
        .chunks(4)
        .zip(b.chunks(4))
        .filter(|(p, q)| p.iter().zip(*q).any(|(x, y)| x.abs_diff(*y) > 16))
        .count();
    bad as f64 / (W * H) as f64
}

/// Fraction of non-background pixels: guards against a blank render passing.
fn coverage(px: &[u8]) -> f64 {
    px.chunks(4).filter(|p| p[..3] != [255, 255, 255]).count() as f64 / (W * H) as f64
}

#[test]
fn painted_face_uses_its_material_and_unpainted_face_stays_gray() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let mut doc = Document::new();
    let object = add_box(&mut doc, 0.0, 0.0);
    let red = doc.add_material(Material::solid("Red", Rgba8::rgb(240, 20, 20)));
    let face = face_with_normal(&doc, object, Vec3::new(-1.0, 0.0, 0.0));
    doc.paint_face(object, face, Some(red)).unwrap();

    let (px, _) = render(&dq, &[([0.0; 3], &doc)], &camera([0.0; 3]));
    let red = px
        .chunks(4)
        .filter(|p| p[0] > p[1].saturating_mul(3) && p[0] > p[2].saturating_mul(3))
        .count();
    let gray = px
        .chunks(4)
        .filter(|p| p[0] > 40 && p[0] < 240 && p[0] == p[1] && p[1] == p[2])
        .count();
    assert!(red > 100, "painted side has only {red} strongly red pixels");
    assert!(gray > 100, "unpainted side has only {gray} gray pixels");
}

#[test]
fn unpainted_faces_render_neutral_gray() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let (px, _) = render(&dq, &[([0.0; 3], &box_doc(0.0, 0.0))], &camera([0.0; 3]));
    let faces: Vec<_> = px.chunks(4).filter(|p| p[0] < 240 && p[0] > 40).collect();
    assert!(
        faces.len() > 100,
        "box has only {} face pixels",
        faces.len()
    );
    assert!(
        faces.iter().all(|p| p[0] == p[1] && p[1] == p[2]),
        "an unpainted face is not neutral gray"
    );
}

/// With a group open, what is outside it fades, and closing brings it back.
#[test]
fn outside_an_open_group_fades() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let mut doc = Document::new();
    // The box in view stays outside; the group is out of frame.
    add_box(&mut doc, 0.0, 0.0);
    let far = add_box(&mut doc, 500.0, 0.0);
    let (group, _) = doc.group_nodes(&[kernel::NodeId::Object(far)]).unwrap();
    let dark = |px: &[u8]| px.chunks(4).filter(|p| p[0] < 150).count();
    let (closed, _) = render(&dq, &[([0.0; 3], &doc)], &camera([0.0; 3]));
    doc.open_group_session(group).unwrap();
    let (open, _) = render(&dq, &[([0.0; 3], &doc)], &camera([0.0; 3]));
    assert!(
        dark(&open) < dark(&closed),
        "open {} closed {}",
        dark(&open),
        dark(&closed)
    );
    doc.close_group_session().unwrap();
    let (again, _) = render(&dq, &[([0.0; 3], &doc)], &camera([0.0; 3]));
    assert_eq!(again, closed);
}

#[test]
fn far_tiles_render_like_the_origin() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let doc = box_doc(0.0, 0.0);
    let (reference, draws) = render(&dq, &[([0.0; 3], &doc)], &camera([0.0; 3]));
    assert_eq!(draws, 2);
    let cov = coverage(&reference);
    assert!(cov > 0.05, "box barely visible: coverage {cov}");
    // The box near the tile frame and, for the worst case inside a kernel
    // tile, ~1.6 km from it (f32 positions there resolve 0.12 mm).
    let edge_of_tile = (1200.0, -1100.0);
    let far_doc = box_doc(edge_of_tile.0, edge_of_tile.1);
    for origin in [
        [40_000.0, -40_000.0, 0.0],
        [430_000.123, 9_150_000.456, 12.0],
    ] {
        for (in_tile, d) in [((0.0, 0.0), &doc), (edge_of_tile, &far_doc)] {
            let at = [origin[0] + in_tile.0, origin[1] + in_tile.1, origin[2]];
            let (img, _) = render(&dq, &[(origin, d)], &camera(at));
            let diff = diff(&reference, &img);
            eprintln!(
                "DIFF tile at {origin:?}, box at {in_tile:?} in tile: {:.4}%",
                diff * 100.0
            );
            assert!(
                diff <= 0.001,
                "tile {origin:?}, box {in_tile:?}: {:.2}% pixels differ",
                diff * 100.0
            );
        }
    }
}

#[test]
fn without_rtc_utm_renders_wrong() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let (reference, _) = render(&dq, &[([0.0; 3], &box_doc(0.0, 0.0))], &camera([0.0; 3]));
    // Geometry baked at UTM in the tile's f32 buffer, tile frame at 0: no RTC.
    let (x, y) = (430_000.123, 9_150_000.456);
    let (img, _) = render(&dq, &[([0.0; 3], &box_doc(x, y))], &camera([x, y, 0.0]));
    // Not blank: the box is drawn, just wrongly.
    assert!(coverage(&img) > 0.05, "no-RTC render is blank");
    let d = diff(&reference, &img);
    eprintln!("DIFF without RTC: {:.4}%", d * 100.0);
    // Measured 1.1–1.2% on Apple M4 (the 4.244 m depth snaps to the 1 m f32 grid
    // at Y = 9.15e6); RTC renders differ by 0.00%. 0.5% separates the two.
    assert!(
        d > 0.005,
        "no-RTC render should be visibly wrong, only {:.2}% differs",
        d * 100.0
    );
}

/// Two tiles, both in view: 2 draws each, and the second tile's own uniform
/// puts its box beside the first (more pixels covered than one tile alone).
#[test]
fn two_tiles_two_draws_each() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let doc = box_doc(0.0, 0.0);
    let (one, _) = render(&dq, &[([0.0; 3], &doc)], &camera([0.0; 3]));
    let (two, draws) = render(
        &dq,
        &[([0.0; 3], &doc), ([7.0, 0.0, 0.0], &doc)],
        &camera([0.0; 3]),
    );
    assert_eq!(draws, 4);
    let (c1, c2) = (coverage(&one), coverage(&two));
    assert!(
        c2 > c1 * 1.3,
        "second tile not drawn where expected: {c1:.3} -> {c2:.3}"
    );
}

/// End to end with `scene`: a document split into kernel tiles renders like
/// the unsplit source, looking at the tile corner (500, 500) where four
/// neighbouring boxes land in four different tiles.
#[test]
fn split_project_renders_like_the_source() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let mut doc = Document::new();
    // Box anchors (x + 2.5, y + 2.122): one per tile (0,0), (1,0), (0,1), (1,1).
    for (x, y) in [
        (490.0, 490.0),
        (504.0, 490.0),
        (490.0, 504.0),
        (504.0, 504.0),
    ] {
        add_box(&mut doc, x, y);
    }
    // Pushes the reach past the kernel frame bound, so the document splits.
    add_box(&mut doc, 3_000.0, 0.0);
    let cam = Camera {
        eye: [480.0, 470.0, 30.0],
        target: [500.0, 500.0, 1.5],
        up: [0.0, 0.0, 1.0],
        projection: Projection::Perspective { fovy: 0.8 },
        aspect: W as f32 / H as f32,
        near: 0.5,
        far: 200.0,
    };
    let (source, _) = render(&dq, &[([0.0; 3], &doc)], &cam);
    assert!(coverage(&source) > 0.05, "boxes barely visible");
    let project = Project::from_document(doc).unwrap();
    // Exactly one box per tile: a box copied but not removed would show here.
    let per_tile: Vec<_> = project
        .tiles
        .iter()
        .map(|(k, d)| ((k.i, k.j), d.top_level_nodes().len()))
        .collect();
    assert_eq!(
        per_tile,
        [
            ((0, 0), 1),
            ((0, 1), 1),
            ((1, 0), 1),
            ((1, 1), 1),
            ((3, 0), 1)
        ]
    );
    let tiles: Vec<_> = project.tiles.iter().map(|(k, d)| (k.center(), d)).collect();
    // Faces and edges of the four tiles in view; tile (3, 0) is past the far plane.
    let (img, draws) = render(&dq, &tiles, &cam);
    assert_eq!(draws, 8);
    let d = diff(&source, &img);
    eprintln!("DIFF split vs source: {:.4}%", d * 100.0);
    assert!(
        d <= 0.001,
        "split project renders {:.2}% differently",
        d * 100.0
    );
    // The other tiles really contribute: tile (0, 0) alone looks different.
    let (alone, _) = render(&dq, &tiles[..1], &cam);
    assert!(
        diff(&source, &alone) > 0.005,
        "tiles beyond (0, 0) add nothing"
    );
}

/// A tile uploaded again at the same origin replaces the old one.
#[test]
fn add_tile_replaces_the_tile_at_that_origin() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let cam = camera([0.0; 3]);
    let (a, b) = (box_doc(0.0, 0.0), box_doc(3.0, 0.0));
    let (want, _) = render(&dq, &[([0.0; 3], &b)], &cam);
    let mut r = Renderer::new(&dq.0, FORMAT);
    r.add_tile(
        &dq.0,
        &dq.1,
        [0.0; 3],
        &TileMesh::from_document(&a).unwrap(),
    );
    r.add_tile(
        &dq.0,
        &dq.1,
        [0.0; 3],
        &TileMesh::from_document(&b).unwrap(),
    );
    let (got, draws) = shoot(&dq, &mut r, &cam);
    assert_eq!(draws, 2, "the old tile is gone");
    assert!(diff(&want, &got) <= 0.001);
}

/// Overlay lines appear in their color, on top of the model, at UTM too.
#[test]
fn overlay_draws_on_top_in_its_color() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let red = [1.0, 0.0, 0.0];
    let reds = |px: &[u8]| {
        px.chunks(4)
            .filter(|p| p[0] > 200 && p[1] < 60 && p[2] < 60)
            .count()
    };
    for at in [[0.0; 3], [430_000.123, 9_150_000.456, 12.0]] {
        let cam = camera(at);
        let doc = box_doc(0.0, 0.0);
        let mut r = Renderer::new(&dq.0, FORMAT);
        r.add_tile(&dq.0, &dq.1, at, &TileMesh::from_document(&doc).unwrap());
        let (plain, draws) = shoot(&dq, &mut r, &cam);
        assert_eq!((reds(&plain), draws), (0, 2));
        // Through the middle of the box: the depth test would hide it.
        let p = |x: f64, y: f64, z: f64| [at[0] + x, at[1] + y, at[2] + z];
        r.set_overlay(
            &dq.0,
            &[OverlayLines {
                color: red,
                lines: vec![(p(0.5, 2.0, 1.5), p(4.5, 2.0, 1.5))],
            }],
        );
        let (with, draws) = shoot(&dq, &mut r, &cam);
        assert_eq!(draws, 3);
        assert!(
            reds(&with) > 20,
            "line barely visible: {} red px",
            reds(&with)
        );
        r.set_overlay(&dq.0, &[]);
        let (off, draws) = shoot(&dq, &mut r, &cam);
        assert_eq!((reds(&off), draws), (0, 2));
    }
}

/// A long line, one end behind the eye: what reaches the screen is still drawn.
#[test]
fn overlay_line_past_the_eye_is_clipped_not_lost() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let at = [0.0; 3];
    let cam = camera(at);
    let mut r = Renderer::new(&dq.0, FORMAT);
    let dir = [8.5, 11.122, -5.5];
    let along = |t: f64| std::array::from_fn(|k| cam.target[k] + [2.0, -1.5, 0.0][k] + dir[k] * t);
    r.set_overlay(
        &dq.0,
        &[OverlayLines {
            color: [1.0, 0.0, 0.0],
            lines: vec![(along(-5.0), along(5.0))],
        }],
    );
    let (px, _) = shoot(&dq, &mut r, &cam);
    let reds = px
        .chunks(4)
        .filter(|p| p[0] > 200 && p[1] < 60 && p[2] < 60)
        .count();
    assert!(reds > 20, "line lost: {reds} red px");
}

/// Lines of every reach, under a camera like the app's. Reports all cases at once.
#[test]
fn overlay_lines_of_any_reach_draw() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let base = camera([0.0; 3]);
    let wide = Camera {
        near: 0.15,
        far: 1500.0,
        ..camera([0.0; 3])
    };
    let t = base.target;
    let on_x = |r: f64| ([t[0] - r, t[1], t[2]], [t[0] + r, t[1], t[2]]);
    let mut lost = Vec::new();
    for (name, cam, line) in [
        ("short", &base, on_x(1.0)),
        ("off both sides", &base, on_x(40.0)),
        ("far past the near plane", &base, on_x(150.0)),
        ("app camera short", &wide, on_x(1.0)),
        ("app camera 40", &wide, on_x(40.0)),
        ("app camera 200", &wide, on_x(200.0)),
        ("app camera 500", &wide, on_x(500.0)),
    ] {
        let mut r = Renderer::new(&dq.0, FORMAT);
        r.set_overlay(
            &dq.0,
            &[OverlayLines {
                color: [1.0, 0.0, 0.0],
                lines: vec![line],
            }],
        );
        let (px, _) = shoot(&dq, &mut r, cam);
        let reds = px
            .chunks(4)
            .filter(|p| p[0] > 200 && p[1] < 60 && p[2] < 60)
            .count();
        if reds < 20 {
            lost.push((name, reds));
        }
    }
    assert!(lost.is_empty(), "lost: {lost:?}");
}

fn user_hidden_box() -> Document {
    let mut doc = box_doc(0.0, 0.0);
    let node = doc.top_level_nodes()[0];
    doc.set_node_user_hidden(node, true);
    doc
}

/// CPU only: what a tile's mesh holds.
#[test]
fn mesh_holds_instances_and_sketches_but_not_hidden_nodes() {
    let solid = TileMesh::from_document(&box_doc(0.0, 0.0)).unwrap();
    assert_eq!(solid.triangle_count(), 12);
    assert_eq!(
        TileMesh::from_document(&user_hidden_box())
            .unwrap()
            .triangle_count(),
        0
    );

    // An instance renders the same box.
    let mut doc = box_doc(40.0, 0.0);
    let node = doc.top_level_nodes()[0];
    doc.make_component(&[node]).unwrap();
    let inst = TileMesh::from_document(&doc).unwrap();
    assert_eq!(inst.triangle_count(), 12);
    let (lo, _) = inst.bounds().unwrap();
    assert!((lo[0] - 40.0).abs() < 1e-3, "instance at {lo:?}");
    // A hidden instance renders nothing.
    let node = doc.top_level_nodes()[0];
    doc.set_node_user_hidden(node, true);
    assert_eq!(TileMesh::from_document(&doc).unwrap().triangle_count(), 0);
    doc.set_node_user_hidden(node, false);
    let kernel::NodeId::Instance(i) = node else {
        panic!("the box became an instance")
    };
    let group = doc.group_nodes(&[kernel::NodeId::Instance(i)]).unwrap().0;
    assert_eq!(doc.top_level_nodes(), [kernel::NodeId::Group(group)]);
    doc.set_node_user_hidden(kernel::NodeId::Instance(i), true);
    assert_eq!(
        TileMesh::from_document(&doc).unwrap().triangle_count(),
        0,
        "hidden inside a group"
    );

    // Hidden through a tag: the object itself, and a whole group around it.
    let mut doc = box_doc(0.0, 0.0);
    let node = doc.top_level_nodes()[0];
    let tag = vec!["Lantai".to_string()];
    doc.add_node_tag(node, tag.clone()).unwrap();
    doc.set_tag_hidden(tag.clone(), true);
    assert_eq!(TileMesh::from_document(&doc).unwrap().triangle_count(), 0);
    doc.set_tag_hidden(tag.clone(), false);
    assert_eq!(TileMesh::from_document(&doc).unwrap().triangle_count(), 12);
    doc.remove_node_tag(node, &tag).unwrap();
    let group = doc.group_nodes(&[node]).unwrap().0;
    doc.add_node_tag(kernel::NodeId::Group(group), tag.clone())
        .unwrap();
    doc.set_tag_hidden(tag, true);
    assert_eq!(TileMesh::from_document(&doc).unwrap().triangle_count(), 0);

    // A drawing with no solid has bounds, so zoom extents can find it.
    let mut doc = Document::new();
    let ring = [
        Point3::new(7.0, 0.0, 0.0),
        Point3::new(9.0, 0.0, 0.0),
        Point3::new(9.0, 2.0, 0.0),
    ];
    let sk = doc.add_sketch(Plane::from_polygon(&ring).unwrap());
    doc.sketch_mut(sk)
        .unwrap()
        .add_segment(ring[0], ring[1])
        .unwrap();
    let drawn = TileMesh::from_document(&doc).unwrap();
    assert_eq!(drawn.triangle_count(), 0);
    let (lo, hi) = drawn.bounds().expect("sketch bounds");
    assert_eq!((lo[0], hi[0]), (7.0, 9.0));
}

/// A closed sketch region is filled from either side, and a hole stays open.
#[test]
fn sketch_regions_fill_from_both_sides_around_holes() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let plane = kernel::Plane::from_point_normal(
        Point3::new(0.0, 0.0, 0.0),
        kernel::Vec3::new(0.0, 0.0, 1.0),
    )
    .unwrap();
    let ring = |x: f64, y: f64, w: f64, d: f64| {
        let p = |a: f64, b: f64| Point3::new(x + a, y + b, 0.0);
        let r = [p(0.0, 0.0), p(w, 0.0), p(w, d), p(0.0, d)];
        (0..4)
            .map(move |k| (r[k], r[(k + 1) % 4]))
            .collect::<Vec<_>>()
    };
    let mut doc = Document::new();
    let id = doc.add_sketch(plane);
    let sk = doc.sketch_mut(id).unwrap();
    for (a, b) in ring(-5.0, -5.0, 10.0, 10.0) {
        sk.add_segment(a, b).unwrap();
    }
    let mesh = TileMesh::from_document(&doc).unwrap();
    assert_eq!(mesh.triangle_count(), 4, "two triangles per side");

    let eye = |z: f64| Camera {
        eye: [0.0, -1.0, z],
        target: [0.0; 3],
        up: [0.0, 0.0, 1.0],
        projection: Projection::Perspective { fovy: 0.8 },
        aspect: 1.0,
        near: 0.1,
        far: 200.0,
    };
    let mut r = Renderer::new(&dq.0, FORMAT);
    r.add_tile(&dq.0, &dq.1, [0.0; 3], &mesh);
    let (above, _) = shoot(&dq, &mut r, &eye(20.0));
    let (below, _) = shoot(&dq, &mut r, &eye(-20.0));
    let solid = |px: &[u8]| coverage(px);
    assert!(solid(&above) > 0.1, "above: {}", solid(&above));
    assert!(solid(&below) > 0.1, "below: {}", solid(&below));

    // A hole: the inner loop becomes its own region, unless it is faceless.
    let sk = doc.sketch_mut(id).unwrap();
    for (a, b) in ring(-2.0, -2.0, 4.0, 4.0) {
        sk.add_segment(a, b).unwrap();
    }
    let inner = sk
        .regions()
        .iter()
        .find(|(_, r)| r.holes.is_empty())
        .map(|(id, _)| id)
        .unwrap();
    sk.set_region_faceless(inner, true).unwrap();
    let mesh = TileMesh::from_document(&doc).unwrap();
    let mut r = Renderer::new(&dq.0, FORMAT);
    r.add_tile(&dq.0, &dq.1, [0.0; 3], &mesh);
    let (holed, _) = shoot(&dq, &mut r, &eye(20.0));
    let (a, b) = (solid(&above), solid(&holed));
    // The hole takes 16 of the 100 square meters, give or take perspective.
    assert!(b < a * 0.9 && b > a * 0.7, "filled {a}, with hole {b}");
}

/// A flat grid of points on z = 0: `n` x `n` across 10 x 10 m, its corner at `at`.
/// The left half is LAS class 2, the right half class 200.
fn add_cloud_grid(r: &mut Renderer, device: &wgpu::Device, at: [f64; 3], n: u16) {
    let step = 65535 / (n - 1);
    let points: Vec<CloudPoint> = (0..n)
        .flat_map(|y| {
            (0..n).map(move |x| CloudPoint {
                pos: [x * step, y * step, 0, if x < n / 2 { 2 } else { 200 }],
                color: [200, 40, 40, 255],
            })
        })
        .collect();
    r.set_cloud_chunk(
        device,
        ChangedChunk {
            id: 7,
            chunk: 0,
            min: at,
            size: [10.0, 10.0, 0.0],
            points: &points,
        },
    );
}

fn cloud_pixels(
    dq: &(wgpu::Device, wgpu::Queue),
    at: [f64; 3],
    count: u32,
    point_px: f32,
    slice: Option<Slice>,
) -> (Vec<u8>, usize) {
    cloud_pixels_hiding(dq, at, count, point_px, slice, [0; 8])
}

fn cloud_pixels_hiding(
    dq: &(wgpu::Device, wgpu::Queue),
    at: [f64; 3],
    count: u32,
    point_px: f32,
    slice: Option<Slice>,
    hidden_classes: [u32; 8],
) -> (Vec<u8>, usize) {
    let mut r = Renderer::new(&dq.0, FORMAT);
    add_cloud_grid(&mut r, &dq.0, at, 64);
    let cam = camera(at);
    let draws = [DrawChunk {
        id: 7,
        chunk: 0,
        count,
        point_size: point_px,
        offset: [0.0; 3],
        hidden_classes,
        color_mode: ColorMode::File,
        height: [0.0; 2],
    }];
    r.prepare_clouds(&dq.1, &cam, &draws, [W, H], 1.0, slice);
    shoot(dq, &mut r, &cam)
}

/// Pixels of the points' color.
fn red(px: &[u8]) -> usize {
    px.chunks(4)
        .filter(|p| p[0] > 150 && p[1] < 90 && p[2] < 90)
        .count()
}

/// Points hold their place at UTM as well as at home, by the same RTC as tiles.
#[test]
fn points_render_the_same_at_utm() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(dq) = gpu() else { return };
    let (home, calls) = cloud_pixels(&dq, [0.0; 3], 4096, 2.0, None);
    assert_eq!(calls, 1);
    assert!(red(&home) > 500, "{}", red(&home));
    let (far, _) = cloud_pixels(&dq, [710_386.5, 9_316_096.9, 0.0], 4096, 2.0, None);
    let d = diff(&home, &far);
    assert!(d <= 0.001, "{:.3}% differ", d * 100.0);
}

/// A bigger point covers more of the view, a smaller count less.
#[test]
fn point_size_and_count_change_what_shows() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(dq) = gpu() else { return };
    let (small, _) = cloud_pixels(&dq, [0.0; 3], 4096, 1.0, None);
    let (big, _) = cloud_pixels(&dq, [0.0; 3], 4096, 6.0, None);
    assert!(red(&big) > 2 * red(&small), "{} {}", red(&big), red(&small));
    let (few, _) = cloud_pixels(&dq, [0.0; 3], 100, 6.0, None);
    assert!(red(&few) * 2 < red(&big), "{} {}", red(&few), red(&big));
}

/// Outside the box nothing shows. Taking the box away gives the same picture back.
#[test]
fn a_slice_hides_what_is_outside_it() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(dq) = gpu() else { return };
    let at = [710_386.5, 9_316_096.9, 0.0];
    let (all, _) = cloud_pixels(&dq, at, 4096, 3.0, None);
    let half = Slice {
        min: [at[0], at[1], -1.0],
        max: [at[0] + 5.0, at[1] + 10.0, 1.0],
    };
    let (cut, _) = cloud_pixels(&dq, at, 4096, 3.0, Some(half));
    assert!(red(&cut) > 100, "{}", red(&cut));
    assert!(red(&cut) < red(&all) * 3 / 4, "{} {}", red(&cut), red(&all));
    let (back, _) = cloud_pixels(&dq, at, 4096, 3.0, None);
    assert_eq!(back, all, "identical once it is off");

    let away = Slice {
        min: [at[0], at[1], 5.0],
        max: [at[0] + 10.0, at[1] + 10.0, 6.0],
    };
    let (none, _) = cloud_pixels(&dq, at, 4096, 3.0, Some(away));
    assert_eq!(red(&none), 0, "the whole grid is below the box");
}

/// A hidden class drops its points and keeps the others; showing it again gives the
/// same picture back. Class 200 sits in the second `vec4` of the mask.
#[test]
fn a_hidden_class_does_not_show() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(dq) = gpu() else { return };
    let at = [710_386.5, 9_316_096.9, 0.0];
    let mask = |classes: &[u8]| {
        let mut m = [0_u32; 8];
        for &k in classes {
            m[usize::from(k / 32)] |= 1 << (k % 32);
        }
        m
    };
    let (all, _) = cloud_pixels(&dq, at, 4096, 3.0, None);
    let (no_200, _) = cloud_pixels_hiding(&dq, at, 4096, 3.0, None, mask(&[200]));
    let (no_2, _) = cloud_pixels_hiding(&dq, at, 4096, 3.0, None, mask(&[2]));
    for half in [&no_200, &no_2] {
        assert!(red(half) > 100, "{}", red(half));
        assert!(red(half) < red(&all) * 3 / 4, "{} {}", red(half), red(&all));
    }
    assert_ne!(no_200, no_2, "each hides its own half");
    let (none, _) = cloud_pixels_hiding(&dq, at, 4096, 3.0, None, mask(&[2, 200]));
    assert_eq!(red(&none), 0);
    let (absent, _) = cloud_pixels_hiding(&dq, at, 4096, 3.0, None, mask(&[6, 255]));
    assert_eq!(
        absent, all,
        "hiding a class that is not there changes nothing"
    );
}

/// A solid in front hides points behind it, and points in front of it stay.
#[test]
fn points_and_solids_share_the_depth_buffer() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(dq) = gpu() else { return };
    let at = [0.0; 3];
    let mut r = Renderer::new(&dq.0, FORMAT);
    add_cloud_grid(&mut r, &dq.0, at, 64);
    let cam = camera(at);
    let draws = [DrawChunk {
        id: 7,
        chunk: 0,
        count: 4096,
        point_size: 3.0,
        offset: [0.0; 3],
        hidden_classes: [0; 8],
        color_mode: ColorMode::File,
        height: [0.0; 2],
    }];
    r.prepare_clouds(&dq.1, &cam, &draws, [W, H], 1.0, None);
    let (open, _) = shoot(&dq, &mut r, &cam);
    let doc = box_doc(1.0, 1.0);
    r.add_tile(
        &dq.0,
        &dq.1,
        [0.0; 3],
        &TileMesh::from_document(&doc).unwrap(),
    );
    let (hidden, calls) = shoot(&dq, &mut r, &cam);
    assert_eq!(calls, 3, "faces, edges, one chunk");
    assert!(red(&hidden) < red(&open), "{} {}", red(&hidden), red(&open));
    assert!(red(&hidden) > 100, "the rest stays");

    // In X-ray they are seen through the faces: tinted, not on top of them.
    r.set_face_style(FaceStyle::XRay);
    let (through, calls) = shoot(&dq, &mut r, &cam);
    assert_eq!(calls, 3);
    assert!(through != hidden);
    let bare = |px: &[u8]| px.chunks(4).filter(|p| p[..3] == [200, 40, 40]).count();
    let (clear, solid) = (bare(&through), bare(&hidden));
    assert!(clear.abs_diff(solid) < solid / 50, "{clear} {solid}");
    r.set_face_style(FaceStyle::Textured);

    r.clear_clouds();
    let (none, calls) = shoot(&dq, &mut r, &cam);
    assert_eq!(calls, 2);
    assert_eq!(red(&none), 0);
}

/// Replacing a chunk's points and dropping a cloud leave nothing behind.
#[test]
fn cloud_chunks_replace_and_go() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(dq) = gpu() else { return };
    let at = [0.0; 3];
    let mut r = Renderer::new(&dq.0, FORMAT);
    add_cloud_grid(&mut r, &dq.0, at, 64);
    add_cloud_grid(&mut r, &dq.0, at, 8);
    let cam = camera(at);
    // Asking beyond what it holds draws what it holds.
    let draws = [DrawChunk {
        id: 7,
        chunk: 0,
        count: 4096,
        point_size: 3.0,
        offset: [0.0; 3],
        hidden_classes: [0; 8],
        color_mode: ColorMode::File,
        height: [0.0; 2],
    }];
    r.prepare_clouds(&dq.1, &cam, &draws, [W, H], 1.0, None);
    let (few, calls) = shoot(&dq, &mut r, &cam);
    assert_eq!(calls, 1);
    assert!(red(&few) > 0);
    r.remove_cloud(7);
    let (none, calls) = shoot(&dq, &mut r, &cam);
    assert_eq!(calls, 0);
    assert_eq!(red(&none), 0);
}

/// Two chunks at two sizes: each covers what its own size says, and the screen's
/// scale multiplies both.
#[test]
fn each_chunk_draws_at_its_own_size() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(dq) = gpu() else { return };
    let at = [0.0; 3];
    let mut r = Renderer::new(&dq.0, FORMAT);
    add_cloud_grid(&mut r, &dq.0, at, 64);
    let cam = camera(at);
    let shot = |r: &mut Renderer, size: f32, scale: f32| {
        let draws = [DrawChunk {
            id: 7,
            chunk: 0,
            count: 4096,
            point_size: size,
            offset: [0.0; 3],
            hidden_classes: [0; 8],
            color_mode: ColorMode::File,
            height: [0.0; 2],
        }];
        r.prepare_clouds(&dq.1, &cam, &draws, [W, H], scale, None);
        red(&shoot(&dq, r, &cam).0)
    };
    let small = shot(&mut r, 1.0, 1.0);
    let big = shot(&mut r, 5.0, 1.0);
    assert!(big > 2 * small, "{big} {small}");
    assert_eq!(shot(&mut r, 2.5, 2.0), big, "same pixels either way");
}

/// A chunk uploaded at home and offset to UTM looks as it does uploaded there, and
/// the offset takes no upload.
#[test]
fn an_offset_is_the_same_as_being_there() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(dq) = gpu() else { return };
    let far = [710_386.5, 9_316_096.9, 3.0];
    let (there, _) = cloud_pixels(&dq, far, 4096, 2.0, None);
    let mut r = Renderer::new(&dq.0, FORMAT);
    add_cloud_grid(&mut r, &dq.0, [0.0; 3], 64);
    let cam = camera(far);
    let draws = [DrawChunk {
        id: 7,
        chunk: 0,
        count: 4096,
        point_size: 2.0,
        offset: far,
        hidden_classes: [0; 8],
        color_mode: ColorMode::File,
        height: [0.0; 2],
    }];
    r.prepare_clouds(&dq.1, &cam, &draws, [W, H], 1.0, None);
    let (moved, _) = shoot(&dq, &mut r, &cam);
    assert!(red(&moved) > 500);
    let d = diff(&there, &moved);
    assert!(d <= 0.001, "{:.3}% differ", d * 100.0);
}

// ---- textures ---------------------------------------------------------------

fn png(img: &image::RgbaImage) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// Red and green over blue and white.
fn quadrants() -> Vec<u8> {
    png(&image::RgbaImage::from_fn(64, 64, |x, y| {
        image::Rgba(match (x < 32, y < 32) {
            (true, true) => [220, 20, 20, 255],
            (false, true) => [20, 200, 20, 255],
            (true, false) => [20, 20, 220, 255],
            (false, false) => [230, 230, 230, 255],
        })
    }))
}

fn textured_material(image: Vec<u8>, color: Rgba8) -> Material {
    let texture = Texture {
        image,
        format: ImageFormat::Png,
        world_size: [2.0, 2.0],
    };
    Material::textured("image", color, texture)
}

/// The box with `material` on its south wall, mapped by `frame`.
fn box_with(material: Material, frame: Option<UvFrame>) -> Document {
    let mut doc = Document::new();
    let object = add_box(&mut doc, 0.0, 0.0);
    let material = doc.add_material(material);
    let face = face_with_normal(&doc, object, Vec3::new(0.0, -1.0, 0.0));
    doc.paint_face(object, face, Some(material)).unwrap();
    doc.set_face_uv_frame(object, face, frame).unwrap();
    doc
}

/// Which quadrant of the image shows at `p`, seen from `camera([0.0; 3])`.
fn shown(px: &[u8], p: [f64; 3]) -> char {
    let cam = camera([0.0; 3]);
    let m = cam.view_proj_at_eye();
    let rel: [f32; 3] = std::array::from_fn(|k| (p[k] - cam.eye[k]) as f32);
    let c: [f32; 4] =
        std::array::from_fn(|r| (0..3).map(|k| m[k][r] * rel[k]).sum::<f32>() + m[3][r]);
    let x = ((c[0] / c[3] + 1.0) / 2.0 * W as f32) as usize;
    let y = ((1.0 - c[1] / c[3]) / 2.0 * H as f32) as usize;
    let [r, g, b] = std::array::from_fn(|k| i32::from(px[(y * W as usize + x) * 4 + k]));
    match () {
        _ if r > 2 * g && r > 2 * b => 'r',
        _ if g > 2 * r && g > 2 * b => 'g',
        _ if b > 2 * r && b > 2 * g => 'b',
        _ if (r - g).abs() < 8 && (r - b).abs() < 8 => 'w',
        _ => '?',
    }
}

/// The quadrants at the middles of four 1 m squares of the south wall, with
/// their lower left corner at x: top pair then bottom pair.
fn wall_squares(px: &[u8], x: f64) -> String {
    [(0.5, 2.5), (1.5, 2.5), (0.5, 1.5), (1.5, 1.5)]
        .map(|(dx, z)| shown(px, [x + dx, 0.0, z]))
        .iter()
        .collect()
}

#[test]
fn a_texture_repeats_and_follows_its_frame() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let white = Rgba8::rgb(255, 255, 255);
    // Upright: one image per 2 x 2 m, its top at z = 2.
    let upright = UvFrame::new(
        Vec3::new(0.5, 0.0, 0.0),
        Vec3::new(0.0, 0.0, -0.5),
        0.0,
        0.0,
    );
    let doc = box_with(textured_material(quadrants(), white), Some(upright));
    let (px, draws) = render(&dq, &[([0.0; 3], &doc)], &camera([0.0; 3]));
    assert_eq!(draws, 3, "plain faces, one image, edges");
    // The top row of squares (z 2..3) shows the image's lower half.
    assert_eq!(wall_squares(&px, 0.0), "bwrg");
    // Two metres on: the same again.
    assert_eq!(wall_squares(&px, 2.0), "bwrg");

    // Turned a quarter.
    let turned = UvFrame::new(
        Vec3::new(0.0, 0.0, -0.5),
        Vec3::new(-0.5, 0.0, 0.0),
        0.0,
        0.0,
    );
    let doc = box_with(textured_material(quadrants(), white), Some(turned));
    let (px, _) = render(&dq, &[([0.0; 3], &doc)], &camera([0.0; 3]));
    assert_eq!(wall_squares(&px, 0.0), "wgbr");
    assert_eq!(wall_squares(&px, 2.0), "wgbr");
}

/// A one-color image looks exactly like that color; one that cannot be read
/// shows the material's color, is read only once, and both are let go of.
#[test]
fn an_image_is_read_once_and_a_bad_one_shows_the_color() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let color = Rgba8::rgb(200, 90, 40);
    let flat = box_with(Material::solid("flat", color), None);
    let cam = camera([0.0; 3]);
    let (want, _) = render(&dq, &[([0.0; 3], &flat)], &cam);

    let one = png(&image::RgbaImage::from_pixel(
        4,
        4,
        image::Rgba([200, 90, 40, 255]),
    ));
    let plain = box_with(textured_material(one, Rgba8::rgb(255, 255, 255)), None);
    let (got, _) = render(&dq, &[([0.0; 3], &plain)], &cam);
    assert_eq!(diff(&want, &got), 0.0);

    let huge = png(&image::RgbaImage::new(8193, 1));
    for bad in [b"not an image".to_vec(), huge] {
        let doc = box_with(textured_material(bad, color), None);
        let mesh = TileMesh::from_document(&doc).unwrap();
        assert_eq!(mesh.triangle_count(), 12);
        let mut r = Renderer::new(&dq.0, FORMAT);
        for _ in 0..3 {
            r.add_tile(&dq.0, &dq.1, [0.0; 3], &mesh);
        }
        // A second tile with the same image shares it.
        r.add_tile(&dq.0, &dq.1, [5000.0, 0.0, 0.0], &mesh);
        assert_eq!((r.images_decoded(), r.image_count()), (1, 1));
        let (got, _) = shoot(&dq, &mut r, &cam);
        assert_eq!(diff(&want, &got), 0.0);
        r.add_tile(
            &dq.0,
            &dq.1,
            [0.0; 3],
            &TileMesh::from_document(&flat).unwrap(),
        );
        assert_eq!(r.image_count(), 1, "still used by the other tile");
        r.clear_tiles();
        assert_eq!(r.image_count(), 0);
    }
}

/// An image larger than the GPU takes is shrunk to fit.
#[test]
fn an_image_over_the_gpu_limit_is_shrunk() {
    let _serial = gpu_lock();
    let Some((_, _)) = gpu() else { return };
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let small = [false, true].into_iter().find_map(|fallback| {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            force_fallback_adapter: fallback,
            ..Default::default()
        }))
        .ok()?;
        let mut limits = wgpu::Limits::downlevel_defaults();
        limits.max_texture_dimension_2d = 512;
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: limits,
            ..Default::default()
        }))
        .ok()
    });
    let dq = small.expect("a device with small limits");
    let wide = png(&image::RgbaImage::from_pixel(
        2000,
        3,
        image::Rgba([220, 20, 20, 255]),
    ));
    let doc = box_with(textured_material(wide, Rgba8::rgb(255, 255, 255)), None);
    let (px, _) = render(&dq, &[([0.0; 3], &doc)], &camera([0.0; 3]));
    assert_eq!(wall_squares(&px, 0.0), "rrrr");
}

/// One row of points along x, 2 m apart: the LAS class and the height step (0..=2) of each.
const MODE_POINTS: [(u16, u16); 5] = [(0, 0), (2, 1), (6, 2), (200, 1), (9, 0)];

/// The colour drawn at each of [`MODE_POINTS`]. Class 9 is hidden throughout.
/// `rise`: metres the points span in z; `lift`: the cloud's offset in z.
fn mode_colors(
    dq: &(wgpu::Device, wgpu::Queue),
    mode: ColorMode,
    rise: f64,
    lift: f64,
) -> [[u8; 3]; 5] {
    let at = [710_386.5, 9_316_096.9, 0.0];
    let points: Vec<CloudPoint> = MODE_POINTS
        .iter()
        .enumerate()
        .map(|(i, &(class, z))| CloudPoint {
            pos: [6553 + 13107 * i as u16, 32768, z * 32767, class],
            color: [10, 20, 30, 255],
        })
        .collect();
    // The chunk starts a quarter of its height above the cloud's lowest point: the ramp is the cloud's.
    let (low, size_z) = (5.0, rise);
    let mut r = Renderer::new(&dq.0, FORMAT);
    r.set_cloud_chunk(
        &dq.0,
        ChangedChunk {
            id: 7,
            chunk: 0,
            min: [at[0], at[1], low],
            size: [10.0, 10.0, size_z],
            points: &points,
        },
    );
    let mut cam = camera([at[0], at[1], low + lift]);
    cam.target = [at[0] + 5.0, at[1] + 5.0, low + lift];
    cam.eye = [cam.target[0], cam.target[1] - 0.01, cam.target[2] + 20.0];
    let height = if rise > 0.0 {
        [low - rise / 4.0, low + rise]
    } else {
        [low, low]
    };
    let mut hidden_classes = [0; 8];
    hidden_classes[0] = 1 << 9;
    let draws = [DrawChunk {
        id: 7,
        chunk: 0,
        count: 5,
        point_size: 8.0,
        offset: [0.0, 0.0, lift],
        hidden_classes,
        color_mode: mode,
        height,
    }];
    r.prepare_clouds(&dq.1, &cam, &draws, [W, H], 1.0, None);
    let (px, _) = shoot(dq, &mut r, &cam);
    let vp = cam.view_proj_at_eye();
    std::array::from_fn(|i| {
        let z = low + lift + f64::from(MODE_POINTS[i].1) * size_z / 2.0;
        let world = [at[0] + 1.0 + 2.0 * i as f64, at[1] + 5.0, z];
        let v: [f32; 3] = std::array::from_fn(|k| (world[k] - cam.eye[k]) as f32);
        let clip: [f32; 4] = std::array::from_fn(|row| {
            vp[0][row] * v[0] + vp[1][row] * v[1] + vp[2][row] * v[2] + vp[3][row]
        });
        let x = ((clip[0] / clip[3] + 1.0) / 2.0 * W as f32) as usize;
        let y = ((1.0 - clip[1] / clip[3]) / 2.0 * H as f32) as usize;
        let p = (y * W as usize + x) * 4;
        [px[p], px[p + 1], px[p + 2]]
    })
}

fn near(got: [u8; 3], want: [u8; 3]) -> bool {
    (0..3).all(|k| got[k].abs_diff(want[k]) <= 1)
}

/// Class and height colours come from the position, and the Rust and WGSL uniform
/// layouts agree: class 0, a class past the table, and a hidden class.
#[test]
fn class_and_height_colour_modes() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(dq) = gpu() else { return };
    let file = mode_colors(&dq, ColorMode::File, 10.0, 0.0);
    let class = mode_colors(&dq, ColorMode::Class, 10.0, 0.0);
    let background = file[4];
    assert!(background[0] > 200, "class 9 is hidden: {background:?}");
    assert_eq!(class[4], background);
    for i in 0..4 {
        assert!(near(file[i], [10, 20, 30]), "{i}: {file:?}");
        let want = class_color(MODE_POINTS[i].0 as u8);
        assert!(near(class[i], want), "{i}: {:?} is not {want:?}", class[i]);
    }
    // The ramp spans 2.5..15 m. Points at 5, 10, 15 and 10 m: t = 0.2, 0.6, 1, 0.6.
    let ramp = [[0, 102, 153], [51, 204, 0], [255, 0, 0], [51, 204, 0]];
    for lift in [0.0, 3.0] {
        let got = mode_colors(&dq, ColorMode::Height, 10.0, lift);
        for i in 0..4 {
            assert!(near(got[i], ramp[i]), "lift {lift}, {i}: {got:?}");
        }
        assert_eq!(got[4], background);
    }
    // A flat cloud: the middle of the ramp, and no division by zero.
    let flat = mode_colors(&dq, ColorMode::Height, 0.0, 0.0);
    for got in &flat[..4] {
        assert!(near(*got, [0, 255, 0]), "{flat:?}");
    }
}

#[test]
fn a_layer_fills_around_holes_and_looks_the_same_at_utm() {
    let _gpu = gpu_lock();
    let Some(dq) = gpu() else { return };
    let shot = |at: [f64; 2]| {
        let square = |x: f64, y: f64, s: f64| {
            [[x, y], [x + s, y], [x + s, y + s], [x, y + s]]
                .map(|[a, b]| [at[0] + a, at[1] + b])
                .to_vec()
        };
        let mesh = LayerMesh::new(&[LayerPolygon {
            outer: square(0.0, 0.0, 6.0),
            holes: vec![square(2.0, 2.0, 2.0)],
            z: 0.0,
        }]);
        assert_eq!(mesh.triangle_count(), 8);
        let (lo, hi) = mesh.bounds().unwrap();
        assert!((hi[0] - lo[0] - 6.0).abs() < 1e-3);
        let mut r = Renderer::new(&dq.0, FORMAT);
        r.set_layer(&dq.0, 7, &mesh);
        let cam = camera([at[0], at[1], 0.0]);
        let (px, draws) = shoot(&dq, &mut r, &cam);
        assert_eq!(draws, 2);
        r.remove_layer(7);
        assert_eq!(shoot(&dq, &mut r, &cam).1, 0);
        px
    };
    let near = shot([0.0, 0.0]);
    assert!(diff(&near, &shot([430_000.0, 9_150_000.0])) <= 0.001);
    // A tint on white, not on the dark outlines alone.
    let blue = near
        .chunks(4)
        .filter(|p| p[2] > p[0].saturating_add(20))
        .count();
    assert!(blue > 500, "{blue}");
}

/// Three tiles, 100 m apart, and a footprint layer beyond them.
fn spread(dq: &(wgpu::Device, wgpu::Queue)) -> Renderer {
    let mut r = Renderer::new(&dq.0, FORMAT);
    // Two boxes with a gap: the eye can stand inside the tile's content box.
    let mut near = box_doc(0.0, 0.0);
    add_box(&mut near, 20.0, 20.0);
    for (origin, doc) in [
        ([0.0; 3], &near),
        ([100.0, 0.0, 0.0], &box_doc(0.0, 0.0)),
        ([0.0, 100.0, 0.0], &box_doc(0.0, 0.0)),
    ] {
        r.add_tile(&dq.0, &dq.1, origin, &TileMesh::from_document(doc).unwrap());
    }
    let layer = LayerMesh::new(&[LayerPolygon {
        outer: vec![[95.0, 95.0], [105.0, 95.0], [105.0, 105.0], [95.0, 105.0]],
        holes: Vec::new(),
        z: 0.0,
    }]);
    r.set_layer(&dq.0, 1, &layer);
    r
}

/// The pixels of `cam` with culling, after checking that they are those of
/// everything drawn, and the draw calls with and without.
fn culled(
    dq: &(wgpu::Device, wgpu::Queue),
    r: &mut Renderer,
    cam: &Camera,
) -> (Vec<u8>, usize, usize) {
    r.set_culling(false);
    let (all, all_calls) = shoot(dq, r, cam);
    r.set_culling(true);
    let (some, calls) = shoot(dq, r, cam);
    assert!(all == some, "culling changed the picture from {cam:?}");
    (some, calls, all_calls)
}

#[test]
fn culling_drops_only_what_is_off_screen() {
    let _gpu = gpu_lock();
    let Some(dq) = gpu() else { return };
    let mut r = spread(&dq);
    let cam = |eye, target| Camera {
        eye,
        target,
        up: [0.0, 0.0, 1.0],
        projection: Projection::Perspective { fovy: 0.8 },
        aspect: 1.0,
        near: 0.5,
        far: 1000.0,
    };
    // Faces and edges of three tiles, fill and outline of the layer.
    let wide = cam([-150.0, -150.0, 200.0], [50.0, 50.0, 0.0]);
    let (px, calls, all) = culled(&dq, &mut r, &wide);
    assert_eq!((calls, all), (8, 8));
    assert!(coverage(&px) > 0.0);

    let (px, calls, _) = culled(&dq, &mut r, &camera([100.0, 0.0, 0.0]));
    assert!(calls < all, "zoomed in on one tile: {calls} of {all}");
    assert!(coverage(&px) > 0.01);

    let inside = cam([12.0, 12.0, 1.5], [22.0, 22.0, 1.5]);
    let (px, calls, _) = culled(&dq, &mut r, &inside);
    assert!(calls >= 2, "the tile around the eye stays");
    assert!(coverage(&px) > 0.0);

    let away = cam([-6.0, -9.0, 7.0], [-20.0, -30.0, 7.0]);
    assert_eq!(culled(&dq, &mut r, &away).1, 0);
}

#[test]
fn culling_keeps_a_tile_that_only_touches_the_screen_edge() {
    let _gpu = gpu_lock();
    let Some(dq) = gpu() else { return };
    let mut r = Renderer::new(&dq.0, FORMAT);
    let mesh = TileMesh::from_document(&box_doc(0.0, 0.0)).unwrap();
    r.add_tile(&dq.0, &dq.1, [0.0; 3], &mesh);
    let base = camera([0.0; 3]);
    let forward: [f64; 3] = std::array::from_fn(|k| base.target[k] - base.eye[k]);
    // Turns the view, up and down then sideways, until the box has left it.
    for axis in [0, 2] {
        let (mut slivers, mut dropped) = (0, 0);
        for step in 0..240 {
            let turn = f64::from(step) * 0.005;
            let mut f = forward;
            if axis == 0 {
                let (s, c) = turn.sin_cos();
                f = [f[0] * c - f[1] * s, f[0] * s + f[1] * c, f[2]];
            } else {
                f[2] += turn * 15.0;
            }
            let cam = Camera {
                target: std::array::from_fn(|k| base.eye[k] + f[k]),
                ..base
            };
            let (px, calls, _) = culled(&dq, &mut r, &cam);
            let shown = coverage(&px);
            slivers += u32::from(shown > 0.0 && shown < 0.005);
            dropped += u32::from(calls == 0);
        }
        assert!(
            slivers > 0 && dropped > 0,
            "axis {axis}: {slivers} {dropped}"
        );
    }
}

proptest::proptest! {
    /// A box that holds a point on screen is never culled, however large it is
    /// and wherever the eye and the project stand.
    #[test]
    fn a_box_with_a_visible_point_is_never_culled(
        at in proptest::array::uniform3(-1e6f64..1e6),
        eye in proptest::array::uniform3(-100.0f64..100.0),
        point in proptest::array::uniform3(-100.0f64..100.0),
        below in proptest::array::uniform3(0.0f64..500.0),
        above in proptest::array::uniform3(0.0f64..500.0),
    ) {
        let shift = |p: [f64; 3]| -> [f64; 3] { std::array::from_fn(|k| at[k] + p[k]) };
        let cam = Camera {
            eye: shift(eye),
            target: shift([0.0; 3]),
            up: [0.0, 0.0, 1.0],
            projection: Projection::Perspective { fovy: 0.8 },
            aspect: 1.6,
            near: 0.1,
            far: 1000.0,
        };
        let m = cam.view_proj_at_eye();
        let p = shift(point);
        let clip: [f64; 4] = std::array::from_fn(|r| {
            (0..3).map(|c| f64::from(m[c][r]) * (p[c] - cam.eye[c])).sum::<f64>()
                + f64::from(m[3][r])
        });
        let [x, y, z, w] = clip;
        if x.abs() <= w && y.abs() <= w && (0.0..=w).contains(&z) {
            let min = std::array::from_fn(|k| p[k] - below[k]);
            let size = std::array::from_fn(|k| below[k] + above[k]);
            proptest::prop_assert!(wangungis_pointcloud::box_in_view(&m, cam.eye, min, size));
        }
    }
}

/// The background and the free lines follow the view's colors; solid edges and
/// the light look do not change.
#[test]
fn both_backgrounds_keep_free_lines_and_solid_edges() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let mut doc = box_doc(0.0, 0.0);
    let ring = [
        Point3::new(-2.0, -1.0, 0.0),
        Point3::new(4.0, -3.0, 0.0),
        Point3::new(4.0, -1.0, 0.0),
    ];
    let sk = doc.add_sketch(Plane::from_polygon(&ring).unwrap());
    doc.sketch_mut(sk)
        .unwrap()
        .add_segment(ring[0], ring[1])
        .unwrap();
    let mut r = Renderer::new(&dq.0, FORMAT);
    r.add_tile(
        &dq.0,
        &dq.1,
        [0.0; 3],
        &TileMesh::from_document(&doc).unwrap(),
    );
    let cam = camera([0.0; 3]);
    let count = |px: &[u8], rgb: [u8; 3]| px.chunks(4).filter(|p| p[..3] == rgb).count();

    let clear = r.clear_color();
    let (light, draws) = shoot_on(&dq, &mut r, &cam, clear);
    assert_eq!(draws, 2, "light: faces, then all edges at once");
    assert_eq!(light[..3], [237, 240, 242]);
    let dark_lines = count(&light, [26, 26, 26]);

    r.set_colors(ViewColors {
        background: [0.12, 0.13, 0.15],
        line: [0.45, 0.46, 0.48],
    });
    let clear = r.clear_color();
    let (dark, draws) = shoot_on(&dq, &mut r, &cam, clear);
    assert_eq!(draws, 3, "dark: the sketch line has its own color");
    assert_eq!(dark[..3], [31, 33, 38]);
    let free = count(&dark, [115, 117, 122]);
    assert!(free > 20, "free line: {free} px");
    let solid = count(&dark, [26, 26, 26]);
    assert!(solid > 20, "solid edges stay dark: {solid} px");
    assert!(
        (dark_lines as i64 - (solid + free) as i64).abs() <= 2,
        "the same pixels are lines: {dark_lines} = {solid} + {free}"
    );
}

/// Straight down in parallel, walls run along the view: they are lines, and the
/// box is its roof, as wide as it is. Perspective shows walls from the same spot.
#[test]
fn from_the_top_in_parallel_walls_are_only_lines() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let doc = box_doc(0.0, 0.0);
    // Off to one side, where perspective looks past the middle at two walls.
    let top = |projection| Camera {
        eye: [8.0, 6.0, 20.0],
        target: [8.0, 6.0, 0.0],
        up: [0.0, 1.0, 0.0],
        projection,
        aspect: 1.0,
        near: -50.0,
        far: 100.0,
    };
    // The colours the box shows, lines apart, and the columns and rows it covers.
    let shown = |px: &[u8]| {
        let at = |x: u32, y: u32| &px[((y * W + x) * 4) as usize..][..3];
        let (mut cols, mut rows) = (std::collections::BTreeSet::new(), BTreeSet::new());
        let mut colours = BTreeSet::new();
        for y in 0..H {
            for x in 0..W {
                if at(x, y) != [255, 255, 255] {
                    cols.insert(x);
                    rows.insert(y);
                    if at(x, y)[0] > 40 {
                        colours.insert(at(x, y).to_vec());
                    }
                }
            }
        }
        (colours.len(), cols.len(), rows.len())
    };
    let mut parallel = top(Projection::Parallel { height: 24.0 });
    let (colours, cols, rows) = shown(&render(&dq, &[([0.0; 3], &doc)], &parallel).0);
    assert_eq!(colours, 1, "only the roof");
    let want = |m: f64| (m / 24.0 * f64::from(W)) as i64;
    assert!((cols as i64 - want(5.0)).abs() <= 2, "{cols} columns");
    assert!((rows as i64 - want(4.244)).abs() <= 2, "{rows} rows");
    parallel.projection = Projection::Perspective { fovy: 1.2 };
    parallel.near = 0.5;
    let (colours, ..) = shown(&render(&dq, &[([0.0; 3], &doc)], &parallel).0);
    assert!(colours > 1, "perspective shows walls: {colours}");
}

/// A box with an image on its south wall, and behind it a red one.
fn styled_boxes(textured: bool) -> Document {
    let mut material = textured_material(quadrants(), Rgba8::rgb(255, 255, 255));
    if !textured {
        material.texture = None;
    }
    let upright = UvFrame::new(
        Vec3::new(0.5, 0.0, 0.0),
        Vec3::new(0.0, 0.0, -0.5),
        0.0,
        0.0,
    );
    let mut doc = box_with(material, Some(upright));
    let behind = add_box(&mut doc, 1.0, 7.0);
    let red = doc.add_material(Material::solid("Red", Rgba8::rgb(200, 0, 0)));
    for face in doc
        .object(behind)
        .unwrap()
        .faces()
        .keys()
        .collect::<Vec<_>>()
    {
        doc.paint_face(behind, face, Some(red)).unwrap();
    }
    doc
}

fn pixels_where(px: &[u8], test: impl Fn(&[u8]) -> bool) -> usize {
    px.chunks(4).filter(|p| test(p)).count()
}

/// One renderer through the four styles and back: nothing is uploaded again.
#[test]
fn every_face_style_draws_its_own_way() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let cam = camera([0.0; 3]);
    let upload = |doc: &Document| {
        let mut r = Renderer::new(&dq.0, FORMAT);
        r.add_tile(
            &dq.0,
            &dq.1,
            [0.0; 3],
            &TileMesh::from_document(doc).unwrap(),
        );
        r
    };
    let mut r = upload(&styled_boxes(true));
    let mut styled = |style| {
        r.set_face_style(style);
        let shot = shoot(&dq, &mut r, &cam);
        assert_eq!(r.images_decoded(), 1, "{style:?}");
        shot
    };
    let (textured, draws) = styled(FaceStyle::Textured);
    let (shaded, shaded_draws) = styled(FaceStyle::Shaded);
    let (xray, xray_draws) = styled(FaceStyle::XRay);
    let (wire, wire_draws) = styled(FaceStyle::Wireframe);
    let (again, _) = styled(FaceStyle::Textured);
    assert!(textured == again);
    assert_eq!((draws, shaded_draws, xray_draws, wire_draws), (3, 3, 3, 1));

    // The image shows textured only; shaded is the box that never had one.
    assert_eq!(wall_squares(&textured, 0.0), "bwrg");
    assert_eq!(wall_squares(&shaded, 0.0), "wwww");
    let (bare, _) = shoot(&dq, &mut upload(&styled_boxes(false)), &cam);
    assert!(shaded == bare, "exactly as a face without an image");

    // X-ray: the red box shows through the near one, and hidden edges with it.
    let dark = |p: &[u8]| p[0] < 100 && p[1] < 100 && p[2] < 100;
    let reddish = |p: &[u8]| p[0] > p[1].saturating_add(20) && p[0] > p[2].saturating_add(20);
    assert!(pixels_where(&xray, reddish) > pixels_where(&shaded, reddish) + 300);
    assert!(pixels_where(&xray, dark) > pixels_where(&shaded, dark) + 100);
    assert!(coverage(&xray) > coverage(&wire) + 0.1);

    // Wireframe: lines and nothing else, hidden ones too.
    let line = |p: &[u8]| p[..3] == [26, 26, 26];
    let blank = |p: &[u8]| p[..3] == [255, 255, 255];
    assert_eq!(pixels_where(&wire, |p| !line(p) && !blank(p)), 0);
    assert!(pixels_where(&wire, line) > pixels_where(&shaded, line) + 100);

    // On a dark theme the wireframe takes the light line color.
    r.set_colors(ViewColors {
        background: [0.12, 0.13, 0.15],
        line: [0.45, 0.46, 0.48],
    });
    r.set_face_style(FaceStyle::Wireframe);
    let clear = r.clear_color();
    let (night, draws) = shoot_on(&dq, &mut r, &cam, clear);
    assert_eq!(draws, 1);
    assert_eq!(pixels_where(&night, line), 0);
    assert!(pixels_where(&night, |p| p[..3] == [115, 117, 122]) > 100);
}

// ---- Section plane ----

fn plane(point: [f64; 3], normal: [f64; 3]) -> Option<Section> {
    Some(Section {
        point,
        normal,
        active: true,
    })
}

/// A plane at height `z` that removes what is above it.
fn level(z: f64) -> Option<Section> {
    plane([0.0, 0.0, z], [0.0, 0.0, 1.0])
}

/// A solid over `lo`..`hi`, `h` high, as its own object.
fn add_prism(doc: &mut Document, lo: [f64; 2], hi: [f64; 2], h: f64) -> ObjectId {
    let p = |x: f64, y: f64| Point3::new(x, y, 0.0);
    let ring = [
        p(lo[0], lo[1]),
        p(hi[0], lo[1]),
        p(hi[0], hi[1]),
        p(lo[0], hi[1]),
    ];
    let sk = doc.add_sketch(Plane::from_polygon(&ring).unwrap());
    let s = doc.sketch_mut(sk).unwrap();
    for k in 0..4 {
        s.add_segment(ring[k], ring[(k + 1) % 4]).unwrap();
    }
    let r = doc.extrudable_regions(sk).unwrap();
    doc.extrude_region(sk, r[0], h).unwrap().0
}

/// Metres the square view shows from the top, at [`CUT_Z`] in perspective.
const SPAN: f64 = 16.0;
const CUT_Z: f64 = 1.5;

/// Straight down onto `at`, in parallel or in perspective, [`SPAN`] wide at
/// height [`CUT_Z`].
fn top(at: [f64; 2], parallel: bool) -> Camera {
    let height = 30.0;
    Camera {
        eye: [at[0], at[1], height],
        target: [at[0], at[1], 0.0],
        up: [0.0, 1.0, 0.0],
        projection: if parallel {
            Projection::Parallel {
                height: SPAN as f32,
            }
        } else {
            Projection::Perspective {
                fovy: (2.0 * (SPAN / 2.0 / (height - CUT_Z)).atan()) as f32,
            }
        },
        aspect: 1.0,
        near: 0.5,
        far: 200.0,
    }
}

/// Pixels of the cut fill.
fn filled(px: &[u8]) -> Vec<bool> {
    px.chunks(4)
        .map(|p| {
            p[..3]
                .iter()
                .zip([158u8, 92, 77])
                .all(|(a, b)| a.abs_diff(b) <= 2)
        })
        .collect()
}

fn count(px: &[u8]) -> usize {
    filled(px).iter().filter(|f| **f).count()
}

fn renderer(
    dq: &(wgpu::Device, wgpu::Queue),
    tiles: &[([f64; 3], &Document)],
    section: Option<Section>,
) -> Renderer {
    let mut r = Renderer::new(&dq.0, FORMAT);
    for (origin, doc) in tiles {
        let mesh = TileMesh::from_document(doc).unwrap();
        r.add_tile(&dq.0, &dq.1, *origin, &mesh);
    }
    r.set_section(section);
    r
}

/// The GPU, if it can fill cuts.
fn gpu_with_fill() -> Option<(wgpu::Device, wgpu::Queue)> {
    let dq = gpu()?;
    if !Renderer::new(&dq.0, FORMAT).can_fill() {
        eprintln!("SKIP: no stencil with 32-bit depth");
        return None;
    }
    Some(dq)
}

/// Asserts the fill covers `area` square metres within 1 %, seen from the top
/// in `views` (parallel?).
fn assert_area(
    dq: &(wgpu::Device, wgpu::Queue),
    tiles: &[([f64; 3], &Document)],
    section: Option<Section>,
    at: [f64; 2],
    area: f64,
    views: &[bool],
) {
    let mut r = renderer(dq, tiles, section);
    for &parallel in views {
        let got = count(&shoot(dq, &mut r, &top(at, parallel)).0) as f64;
        let want = area * (f64::from(W) / SPAN).powi(2);
        assert!(
            (got - want).abs() <= want / 100.0,
            "parallel {parallel}: {got} px filled, {want} wanted"
        );
    }
}

#[test]
fn a_cut_solid_is_filled_to_its_area() {
    let _serial = gpu_lock();
    let Some(dq) = gpu_with_fill() else { return };
    let at = [2.5, 2.0];
    let both = [true, false];

    let doc = box_doc(0.0, 0.0);
    assert_area(
        &dq,
        &[([0.0; 3], &doc)],
        level(CUT_Z),
        at,
        5.0 * 4.244,
        &both,
    );

    // A courtyard: the ring between an 8 x 7 outline and a 4 x 3 hole.
    let mut doc = Document::new();
    let p = |x: f64, y: f64| Point3::new(x, y, 0.0);
    let outer = [p(-1.5, -1.5), p(6.5, -1.5), p(6.5, 5.5), p(-1.5, 5.5)];
    let inner = [p(0.5, 0.5), p(4.5, 0.5), p(4.5, 3.5), p(0.5, 3.5)];
    let sk = doc.add_sketch(Plane::from_polygon(&outer).unwrap());
    let s = doc.sketch_mut(sk).unwrap();
    for ring in [outer, inner] {
        for k in 0..4 {
            s.add_segment(ring[k], ring[(k + 1) % 4]).unwrap();
        }
    }
    let ring = doc
        .extrudable_regions(sk)
        .unwrap()
        .into_iter()
        .find(|r| !doc.sketch(sk).unwrap().regions()[*r].holes.is_empty())
        .unwrap();
    doc.extrude_region(sk, ring, 3.0).unwrap();
    assert_area(
        &dq,
        &[([0.0; 3], &doc)],
        level(CUT_Z),
        at,
        56.0 - 12.0,
        &both,
    );

    // A window frame inside a wall: the union, not the sum, and no hole.
    let mut doc = Document::new();
    add_prism(&mut doc, [0.0, 0.0], [5.0, 4.0], 3.0);
    add_prism(&mut doc, [4.0, 1.0], [6.0, 3.0], 2.0);
    assert_area(&dq, &[([0.0; 3], &doc)], level(CUT_Z), at, 22.0, &both);

    // Two tiles, their solids overlapping across the boundary.
    let mut west = Document::new();
    add_prism(&mut west, [496.0, 0.0], [501.0, 4.0], 3.0);
    let mut east = Document::new();
    add_prism(&mut east, [-501.0, 0.0], [-496.0, 4.0], 3.0);
    let tiles = [([0.0; 3], &west), ([1000.0, 0.0, 0.0], &east)];
    assert_area(&dq, &tiles, level(CUT_Z), [500.0, 2.0], 8.0 * 4.0, &both);

    // A textured solid takes part.
    let white = Rgba8::rgb(255, 255, 255);
    let doc = box_with(textured_material(quadrants(), white), None);
    assert_area(
        &dq,
        &[([0.0; 3], &doc)],
        level(CUT_Z),
        at,
        5.0 * 4.244,
        &both,
    );

    // A mirrored instance keeps its count the right way round.
    let mut doc = box_doc(0.0, 0.0);
    let node = doc.top_level_nodes()[0];
    let (_, inst, _) = doc.make_component(&[node]).unwrap();
    doc.transform_selection(
        &[kernel::NodeId::Instance(inst)],
        &[],
        &kernel::Transform::scale(Vec3::new(-1.0, 1.0, 1.0)),
    )
    .unwrap();
    let mesh = TileMesh::from_document(&doc).unwrap();
    let (lo, hi) = mesh.bounds().unwrap();
    let mid = [
        f64::from(lo[0] + hi[0]) / 2.0,
        f64::from(lo[1] + hi[1]) / 2.0,
    ];
    assert_area(
        &dq,
        &[([0.0; 3], &doc)],
        level(CUT_Z),
        mid,
        5.0 * 4.244,
        &both,
    );
}

/// A tilted cut, seen from the top (its shadow) and head on (its true shape).
#[test]
fn a_tilted_cut_is_filled_to_its_area() {
    let _serial = gpu_lock();
    let Some(dq) = gpu_with_fill() else { return };
    let doc = box_doc(0.0, 0.0);
    let tiles = [([0.0; 3], &doc)];
    let (sin, cos) = 20f64.to_radians().sin_cos();
    let mid = [2.5, 2.122, CUT_Z];
    let section = plane(mid, [sin, 0.0, cos]);
    assert_area(&dq, &tiles, section, [mid[0], mid[1]], 5.0 * 4.244, &[true]);

    let head_on = Camera {
        eye: [mid[0] + 20.0 * sin, mid[1], mid[2] + 20.0 * cos],
        target: mid,
        up: [0.0, 1.0, 0.0],
        // Twice as close: at [`SPAN`] one pixel row of the edge is over 1 %.
        projection: Projection::Parallel { height: 8.0 },
        ..top([0.0; 2], true)
    };
    let got = count(&shoot(&dq, &mut renderer(&dq, &tiles, section), &head_on).0) as f64;
    let want = 5.0 * 4.244 / cos * (f64::from(W) / 8.0).powi(2);
    assert!(
        (got - want).abs() <= want / 100.0,
        "{got} px, {want} wanted"
    );
}

/// Sketch regions and open shapes are cut, never filled.
#[test]
fn only_closed_solids_are_filled() {
    let _serial = gpu_lock();
    let Some(dq) = gpu_with_fill() else { return };
    // A box without its lid.
    let p = |x: f64, y: f64, z: f64| Point3::new(x, y, z);
    let positions = vec![
        p(0.0, 0.0, 0.0),
        p(5.0, 0.0, 0.0),
        p(5.0, 4.0, 0.0),
        p(0.0, 4.0, 0.0),
        p(0.0, 0.0, 3.0),
        p(5.0, 0.0, 3.0),
        p(5.0, 4.0, 3.0),
        p(0.0, 4.0, 3.0),
    ];
    let open = kernel::MeshRecipe {
        name: "open".into(),
        positions,
        faces: vec![
            vec![0, 3, 2, 1],
            vec![0, 1, 5, 4],
            vec![1, 2, 6, 5],
            vec![2, 3, 7, 6],
            vec![3, 0, 4, 7],
        ],
        face_materials: Vec::new(),
        face_uv_frames: Vec::new(),
        face_holes: Vec::new(),
        base_material: u32::MAX,
        tags: Vec::new(),
        extra: Default::default(),
    };
    let mut doc = Document::new();
    let scene = kernel::ImportScene {
        geo: None,
        roots: vec![kernel::ImportNode::Mesh(open)],
        materials: Vec::new(),
        defs: Vec::new(),
        guides: Vec::new(),
        tags: Vec::new(),
        camera: None,
        scenes: Vec::new(),
        section: None,
        view_style: None,
        extra: Default::default(),
    };
    doc.ingest(scene, Vec::new()).unwrap();
    let object = doc.visible_object_ids()[0];
    assert_eq!(
        doc.object(object).unwrap().watertight(),
        kernel::WatertightState::Open
    );
    // A tilted sketch region, which the plane crosses.
    let ring = [p(-4.0, 0.0, 0.0), p(-1.0, 0.0, 3.0), p(-1.0, 4.0, 3.0)];
    let sk = doc.add_sketch(Plane::from_polygon(&ring).unwrap());
    let s = doc.sketch_mut(sk).unwrap();
    for k in 0..3 {
        s.add_segment(ring[k], ring[(k + 1) % 3]).unwrap();
    }
    let mut r = renderer(&dq, &[([0.0; 3], &doc)], level(CUT_Z));
    let whole = Camera {
        projection: Projection::Parallel { height: 16.0 },
        ..camera([0.0; 3])
    };
    for cam in [top([0.0, 2.0], true), top([0.0, 2.0], false), whole] {
        assert_eq!(count(&shoot(&dq, &mut r, &cam).0), 0);
    }
}

/// The near plane cuts away what is in front of it, not the count.
#[test]
fn the_near_plane_does_not_break_the_fill() {
    let _serial = gpu_lock();
    let Some(dq) = gpu_with_fill() else { return };
    let doc = box_doc(0.0, 0.0);
    let mut r = renderer(&dq, &[([0.0; 3], &doc)], level(CUT_Z));
    let eye = |near| Camera {
        eye: [2.5, -6.0, 8.0],
        target: [2.5, 2.0, 1.0],
        near,
        ..camera([0.0; 3])
    };
    let whole = filled(&shoot(&dq, &mut r, &eye(0.5)).0);
    // Through the middle of the box: the front wall and part of the cap are gone.
    let part = filled(&shoot(&dq, &mut r, &eye(10.5)).0);
    let n = |f: &[bool]| f.iter().filter(|p| **p).count();
    assert!(n(&part) > 100 && n(&part) < n(&whole), "{}", n(&part));
    let stray = part.iter().zip(&whole).filter(|(p, w)| **p && !**w).count();
    assert!(stray <= 4, "{stray} px filled outside the cap");
}

/// A plane lying in a face takes nothing away, and no fill covers the face;
/// from the side that is kept there is no fill at all.
#[test]
fn a_plane_on_a_face_keeps_the_face() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    for at in [[0.0; 3], [430_000.0, 9_150_000.0, 0.0]] {
        let doc = box_doc(0.0, 0.0);
        let mut r = renderer(&dq, &[(at, &doc)], None);
        let cam = camera(at);
        let (plain, draws) = shoot(&dq, &mut r, &cam);
        r.set_section(plane([at[0], at[1], 3.0], [0.0, 0.0, 1.0]));
        let (cut, _) = shoot(&dq, &mut r, &cam);
        let d = diff(&plain, &cut);
        assert!(d <= 0.001, "{:.3}% differ at {at:?}", d * 100.0);

        // Off, or taken away: the same bytes and the same draws.
        for off in [None, level(1.0).map(|s| Section { active: false, ..s })] {
            r.set_section(off);
            let (px, calls) = shoot(&dq, &mut r, &cam);
            assert_eq!((px == plain, calls), (true, draws));
        }
    }
}

/// Moving the plane needs no new tiles, and UTM coordinates cut the same.
#[test]
fn a_moved_plane_cuts_anew() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let doc = box_doc(0.0, 0.0);
    let images = |at: [f64; 3]| {
        let mut r = renderer(&dq, &[(at, &doc)], None);
        [10.0, 2.0, 1.0, -1.0].map(|z| {
            r.set_section(plane([at[0], at[1], z], [0.0, 0.0, 1.0]));
            shoot(&dq, &mut r, &camera(at))
        })
    };
    let home = images([0.0; 3]);
    let plain = render(&dq, &[([0.0; 3], &doc)], &camera([0.0; 3])).0;
    assert!(home[0].0 == plain, "above the model: nothing is cut");
    assert!(diff(&home[1].0, &plain) > 0.02);
    assert!(diff(&home[1].0, &home[2].0) > 0.02);
    assert!(home[3].0.iter().all(|c| *c == 255), "all of it is cut away");
    assert_eq!(home[3].1, 0, "a tile wholly cut away is not drawn");
    let far = images([430_000.0, 9_150_000.0, 0.0]);
    for (a, b) in home.iter().zip(&far) {
        let d = diff(&a.0, &b.0);
        assert!(d <= 0.001, "{:.3}% differ at UTM", d * 100.0);
    }
}

/// Without a stencil beside 32-bit depth the model is cut, not filled.
#[test]
fn a_gpu_without_the_stencil_format_still_cuts() {
    let _serial = gpu_lock();
    if gpu().is_none() {
        return;
    }
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let dq = [false, true]
        .into_iter()
        .find_map(|fallback| {
            let options = wgpu::RequestAdapterOptions {
                force_fallback_adapter: fallback,
                ..Default::default()
            };
            let adapter = pollster::block_on(instance.request_adapter(&options)).ok()?;
            pollster::block_on(adapter.request_device(&Default::default())).ok()
        })
        .expect("a plain device");
    let doc = box_doc(0.0, 0.0);
    let mut r = renderer(&dq, &[([0.0; 3], &doc)], None);
    assert!(!r.can_fill());
    assert_eq!(r.depth_format(), wgpu::TextureFormat::Depth32Float);
    let cam = top([2.5, 2.0], true);
    let plain = shoot(&dq, &mut r, &cam).0;
    r.set_section(level(CUT_Z));
    let cut = shoot(&dq, &mut r, &cam).0;
    assert_eq!(count(&cut), 0);
    assert!(diff(&plain, &cut) > 0.02, "the roof is gone");
}

/// Sketch lines, layers and cloud points are cut; tool overlays are not.
#[test]
fn a_cut_takes_lines_layers_and_points_not_overlays() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let mut doc = Document::new();
    let ring = [
        Point3::new(1.0, 1.0, 2.0),
        Point3::new(8.0, 1.0, 2.0),
        Point3::new(8.0, 3.0, 2.0),
    ];
    let sk = doc.add_sketch(Plane::from_polygon(&ring).unwrap());
    doc.sketch_mut(sk)
        .unwrap()
        .add_segment(ring[0], ring[1])
        .unwrap();
    let mut r = renderer(&dq, &[([0.0; 3], &doc)], None);
    r.set_layer(
        &dq.0,
        1,
        &LayerMesh::new(&[LayerPolygon {
            outer: vec![[1.0, 4.0], [8.0, 4.0], [8.0, 8.0], [1.0, 8.0]],
            holes: Vec::new(),
            z: 2.0,
        }]),
    );
    add_cloud_grid(&mut r, &dq.0, [-6.0, -6.0, 2.0], 16);
    r.set_overlay(
        &dq.0,
        &[OverlayLines {
            color: [0.0, 1.0, 0.0],
            lines: vec![([-6.0, -7.0, 2.0], [8.0, -7.0, 2.0])],
        }],
    );
    let cam = top([0.0; 2], true);
    let draws = [DrawChunk {
        id: 7,
        chunk: 0,
        count: 256,
        point_size: 3.0,
        offset: [0.0; 3],
        hidden_classes: [0; 8],
        color_mode: ColorMode::File,
        height: [0.0; 2],
    }];
    let mut drawn = |section| {
        r.set_section(section);
        r.prepare_clouds(&dq.1, &cam, &draws, [W, H], 1.0, None);
        let px = shoot(&dq, &mut r, &cam).0;
        let green = px.chunks(4).filter(|p| p[..3] == [0, 255, 0]).count();
        let other = px
            .chunks(4)
            .filter(|p| p[..3] != [255, 255, 255] && p[..3] != [0, 255, 0])
            .count();
        (green, other, red(&px))
    };
    // Everything here lies at z = 2: above the first plane, below the second.
    let (green, other, points) = drawn(level(1.0));
    assert!(green > 100, "the overlay stays: {green}");
    assert_eq!((other, points), (0, 0));
    let (_, other, points) = drawn(level(3.0));
    assert!(other > 1000 && points > 100, "{other} {points}");
    // A vertical plane cuts through the layer and the cloud alike.
    let (_, half, fewer) = drawn(plane([0.0; 3], [1.0, 0.0, 0.0]));
    assert!(
        half < other / 2 && fewer > 0 && fewer < points,
        "{half} {fewer}"
    );
}

/// X-ray shows the fill through, from both sides; wireframe has none.
#[test]
fn the_fill_follows_the_face_style() {
    let _serial = gpu_lock();
    let Some(dq) = gpu_with_fill() else { return };
    let at = [2.5, 2.0];
    let doc = box_doc(0.0, 0.0);
    let mut r = renderer(&dq, &[([0.0; 3], &doc)], level(CUT_Z));
    let mut below = top(at, true);
    below.eye[2] = -30.0;
    let middle = |px: &[u8]| {
        let side = (px.len() as f64 / 4.0).sqrt() as usize;
        let at = (side / 2 * side + side / 2) * 4;
        [px[at], px[at + 1], px[at + 2]]
    };
    // 0.4 of the fill over white, as nothing under it faces up.
    r.set_face_style(FaceStyle::XRay);
    let seen = middle(&shoot(&dq, &mut r, &top(at, true)).0);
    for (a, b) in seen.iter().zip([216u8, 190, 184]) {
        assert!(a.abs_diff(b) <= 3, "{seen:?}");
    }
    let through = middle(&shoot(&dq, &mut r, &below).0);
    r.set_section(None);
    let uncut = middle(&shoot(&dq, &mut r, &below).0);
    assert_ne!(through, uncut, "the cut shows through from the kept side");

    r.set_section(level(CUT_Z));
    r.set_face_style(FaceStyle::Wireframe);
    let wire = middle(&shoot(&dq, &mut r, &top(at, true)).0);
    assert_eq!(wire, [255; 3], "nothing between the lines");
}

/// A solid that only touches the plane from the removed side is not cut.
#[test]
fn a_solid_resting_on_the_plane_is_not_filled() {
    let _serial = gpu_lock();
    let Some(dq) = gpu_with_fill() else { return };
    let doc = box_doc(0.0, 0.0);
    for style in [FaceStyle::Textured, FaceStyle::XRay] {
        let mut r = renderer(&dq, &[([0.0; 3], &doc)], level(0.0));
        r.set_face_style(style);
        let (px, _) = shoot(&dq, &mut r, &top([2.5, 2.0], true));
        let inside = (px.len() / 4).isqrt() / 2;
        let at = (inside * inside * 2 + inside) * 4;
        assert_eq!(px[at..at + 3], [255; 3], "{style:?}");
    }
}

/// In X-ray the eye may stand inside a kept solid: the cut ahead is still filled.
#[test]
fn xray_fills_ahead_of_an_eye_inside_the_solid() {
    let _serial = gpu_lock();
    let Some(dq) = gpu_with_fill() else { return };
    let mut doc = Document::new();
    add_prism(&mut doc, [-20.0, -20.0], [20.0, 20.0], 10.0);
    let cam = Camera {
        eye: [0.0, 0.0, 1.0],
        target: [0.0, 0.0, 5.0],
        up: [0.0, 1.0, 0.0],
        projection: Projection::Perspective { fovy: 0.8 },
        aspect: 1.0,
        near: 0.1,
        far: 100.0,
    };
    let mut r = renderer(&dq, &[([0.0; 3], &doc)], level(5.0));
    r.set_face_style(FaceStyle::XRay);
    let (px, _) = shoot(&dq, &mut r, &cam);
    assert!(px.chunks(4).all(|p| p[..3] != [255; 3]), "filled all over");
}

/// Two boxes, the near one with an image on the walls when `textured`, its roof
/// split by a drawing to push into or through.
fn pull_scene(textured: bool) -> wangungis_tools::Scene {
    let mut s = wangungis_tools::Scene::new(Project::new(None).unwrap());
    let ring = |z: f64, [x, y, w, d]: [f64; 4]| {
        let p = |a: f64, b: f64| Point3::new(x + a, y + b, z);
        let r = [p(0.0, 0.0), p(w, 0.0), p(w, d), p(0.0, d)];
        (0..4).map(|k| (r[k], r[(k + 1) % 4])).collect::<Vec<_>>()
    };
    let flat =
        |z| Plane::from_point_normal(Point3::new(0.0, 0.0, z), Vec3::new(0.0, 0.0, 1.0)).unwrap();
    for at in [[0.0, 0.0, 5.0, 4.0], [1.0, 7.0, 5.0, 4.0]] {
        s.draw(None, flat(0.0), &ring(0.0, at)).unwrap();
        let tile = *s.project().tiles.keys().next().unwrap();
        let doc = &s.project().tiles[&tile];
        let sketch = doc.visible_sketch_ids()[0];
        let region = doc.extrudable_regions(sketch).unwrap()[0];
        s.extrude(tile, sketch, region, 3.0).unwrap();
    }
    s.draw(None, flat(3.0), &ring(3.0, [1.0, 1.0, 2.0, 1.5]))
        .unwrap();
    if textured {
        let tile = *s.project().tiles.keys().next().unwrap();
        let object = s.project().tiles[&tile].visible_object_ids()[0];
        let paint = wangungis_tools::Paint {
            name: "image".into(),
            color: Rgba8::rgb(255, 255, 255),
            texture: Some(Texture {
                image: quadrants(),
                format: ImageFormat::Png,
                world_size: [1.0, 1.0],
            }),
        };
        let wall = face_with_normal(&s.project().tiles[&tile], object, Vec3::new(0.0, -1.0, 0.0));
        let source = inference::SnapSource {
            object,
            element: inference::ElementRef::Face(wall),
            instance: None,
        };
        s.paint(tile, source, Some(&paint)).unwrap();
    }
    s
}

/// The face of the near box looking along `normal`; of the two on its roof, the
/// smaller when `small`.
fn pulled(s: &wangungis_tools::Scene, normal: Vec3, small: bool) -> wangungis_tools::tool::Target {
    let (&tile, doc) = s.project().tiles.iter().next().unwrap();
    let object = doc.visible_object_ids()[0];
    let o = doc.object(object).unwrap();
    let mut faces: Vec<_> = o
        .faces()
        .iter()
        .filter(|(_, f)| f.plane.normal().dot(normal) > 0.9)
        .map(|(id, f)| {
            (
                o.loop_positions(f.outer_loop).map(|p| p.x).sum::<f64>(),
                f,
                id,
            )
        })
        .collect();
    faces.sort_by_key(|(_, f, _)| f.inner_loops.len());
    let face = if small {
        faces[0].2
    } else {
        faces.last().unwrap().2
    };
    wangungis_tools::tool::Target::Solid {
        tile,
        source: inference::SnapSource {
            object,
            element: inference::ElementRef::Face(face),
            instance: None,
        },
    }
}

/// The preview of a pull, drawn over the tile as it was, is the picture the click
/// gives: pulled out, pushed in and cut through, in every face style.
#[test]
fn a_pull_preview_looks_like_the_click() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let cam = camera([0.0; 3]);
    let styles = [
        FaceStyle::Shaded,
        FaceStyle::Textured,
        FaceStyle::XRay,
        FaceStyle::Wireframe,
    ];
    let up = Vec3::new(0.0, 0.0, 1.0);
    let cases = [
        ("pull out", Vec3::new(1.0, 0.0, 0.0), false, 2.0),
        ("pull up", up, true, 1.5),
        ("push in", up, true, -1.5),
        ("cut through", up, true, -3.0),
    ];
    for textured in [false, true] {
        for (name, normal, small, distance) in cases {
            let before = pull_scene(textured);
            let tile = *before.project().tiles.keys().next().unwrap();
            let pull = wangungis_tools::Pull {
                targets: vec![pulled(&before, normal, small)],
                distance,
                keep: false,
            };
            let mesh = |doc: &Document| TileMesh::from_document(doc).unwrap();
            let mut shown = Renderer::new(&dq.0, FORMAT);
            shown.add_tile(
                &dq.0,
                &dq.1,
                tile.center(),
                &mesh(&before.project().tiles[&tile]),
            );
            let mut preview = wangungis_tools::PullPreview::new(&before, tile).unwrap();
            preview.limit = std::time::Duration::MAX;
            preview
                .run(&pull, |doc, c| {
                    let part = TileMesh::from_parts(doc, &c.objects, &c.sketches).unwrap();
                    shown.set_preview(&dq.0, &dq.1, tile.center(), &part, &c.objects, &c.sketches);
                })
                .unwrap_or_else(|| panic!("{name}: refused"));
            assert!(shown.has_preview());
            let mut after = pull_scene(textured);
            after
                .push_pull_many(&pull.targets, distance, false)
                .unwrap();
            let mut real = Renderer::new(&dq.0, FORMAT);
            real.add_tile(
                &dq.0,
                &dq.1,
                tile.center(),
                &mesh(&after.project().tiles[&tile]),
            );
            let mut old = Renderer::new(&dq.0, FORMAT);
            old.add_tile(
                &dq.0,
                &dq.1,
                tile.center(),
                &mesh(&before.project().tiles[&tile]),
            );
            for style in styles {
                for r in [&mut shown, &mut real, &mut old] {
                    r.set_face_style(style);
                }
                let ((got, _), (want, _)) =
                    (shoot(&dq, &mut shown, &cam), shoot(&dq, &mut real, &cam));
                let d = diff(&got, &want);
                assert!(coverage(&want) > 0.02);
                assert!(d <= 0.001, "{name} {style:?} textured {textured}: {d}");
                // Without it the old shape comes back, in as many draws as ever.
                let (was, draws) = shoot(&dq, &mut old, &cam);
                assert!(
                    diff(&was, &want) > 0.001,
                    "{name} {style:?}: nothing to see"
                );
                // A section plane cuts the preview too. Seen from the kept side,
                // so no fill, which waits for the click.
                for r in [&mut shown, &mut real] {
                    r.set_section(Some(Section {
                        point: [0.0, 2.0, 0.0],
                        normal: [0.0, 1.0, 0.0],
                        active: true,
                    }));
                }
                let ((cut, _), (want_cut, _)) =
                    (shoot(&dq, &mut shown, &cam), shoot(&dq, &mut real, &cam));
                if style == FaceStyle::Shaded {
                    let d = diff(&cut, &want_cut);
                    assert!(d <= 0.001, "{name} cut, textured {textured}: {d}");
                }
                for r in [&mut shown, &mut real] {
                    r.set_section(None);
                }
                if style == FaceStyle::Wireframe {
                    shown.clear_preview();
                    assert!(!shown.has_preview());
                    let (back, back_draws) = shoot(&dq, &mut shown, &cam);
                    assert!(back == was && back_draws == draws);
                }
            }
        }
    }
}

const TAG_RED: [u8; 3] = [240, 20, 20];
const TAG_BLUE: [u8; 3] = [20, 40, 220];

fn tag(path: &str) -> Vec<String> {
    vec![path.into()]
}

fn by_tag(colors: &[(&str, [u8; 3])]) -> wangungis_render::TagColors {
    colors.iter().map(|(t, c)| (tag(t), *c)).collect()
}

/// Every face of `object` painted `[r, g, b]`: what colour by tag must look like.
fn paint_all(doc: &mut Document, object: ObjectId, [r, g, b]: [u8; 3]) {
    let paint = doc.add_material(Material::solid("Tag", Rgba8::rgb(r, g, b)));
    let faces: Vec<_> = doc.object(object).unwrap().faces().keys().collect();
    for face in faces {
        doc.paint_face(object, face, Some(paint)).unwrap();
    }
}

fn shoot_mesh(dq: &(wgpu::Device, wgpu::Queue), mesh: &TileMesh) -> Vec<u8> {
    let mut r = Renderer::new(&dq.0, FORMAT);
    r.add_tile(&dq.0, &dq.1, [0.0; 3], mesh);
    shoot(dq, &mut r, &camera([0.0; 3])).0
}

/// `doc` coloured by tag, against `doc` with `want` painted on the box instead.
fn assert_tinted(
    dq: &(wgpu::Device, wgpu::Queue),
    doc: &Document,
    colors: &wangungis_render::TagColors,
    object: ObjectId,
    want: Option<[u8; 3]>,
    case: &str,
) {
    let tinted = TileMesh::from_document_by_tag(doc, Some(colors)).unwrap();
    let mut painted = doc.clone();
    if let Some(want) = want {
        paint_all(&mut painted, object, want);
    }
    let painted = TileMesh::from_document(&painted).unwrap();
    let (a, b) = (shoot_mesh(dq, &tinted), shoot_mesh(dq, &painted));
    assert!(a == b, "{case}: {} of the pixels differ", diff(&a, &b));
}

#[test]
fn colour_by_tag_looks_like_that_paint() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let colors = by_tag(&[("a", TAG_RED), ("b", TAG_BLUE)]);
    let mut doc = Document::new();
    let object = add_box(&mut doc, 0.0, 0.0);
    let node = kernel::NodeId::Object(object);
    assert_tinted(&dq, &doc, &colors, object, None, "untagged");

    doc.add_node_tag(node, tag("0")).unwrap();
    assert_tinted(&dq, &doc, &colors, object, None, "tag without a colour");

    doc.add_node_tag(node, tag("b")).unwrap();
    assert_tinted(&dq, &doc, &colors, object, Some(TAG_BLUE), "tagged");

    doc.add_node_tag(node, tag("a")).unwrap();
    assert_tinted(&dq, &doc, &colors, object, Some(TAG_RED), "several tags");

    // Through a group, whose own colour loses to the object's.
    let mut doc = Document::new();
    let object = add_box(&mut doc, 0.0, 0.0);
    let node = kernel::NodeId::Object(object);
    let (inner, _) = doc.group_nodes(&[node]).unwrap();
    let (outer, _) = doc.group_nodes(&[kernel::NodeId::Group(inner)]).unwrap();
    doc.add_node_tag(kernel::NodeId::Group(outer), tag("a"))
        .unwrap();
    assert_tinted(&dq, &doc, &colors, object, Some(TAG_RED), "outer group");
    doc.add_node_tag(kernel::NodeId::Group(inner), tag("b"))
        .unwrap();
    assert_tinted(&dq, &doc, &colors, object, Some(TAG_BLUE), "nearest group");

    // While the group is open Hew lifts the box out of it.
    let far = add_box(&mut doc, 500.0, 0.0);
    doc.add_node_tag(kernel::NodeId::Object(far), tag("a"))
        .unwrap();
    doc.open_group_session(outer).unwrap();
    doc.open_group_session(inner).unwrap();
    assert_tinted(&dq, &doc, &colors, object, Some(TAG_BLUE), "open group");
}

#[test]
fn colour_by_tag_in_a_component_goes_from_the_definition_outward() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let colors = by_tag(&[("a", TAG_RED), ("b", TAG_BLUE)]);
    let make = |inside: Option<&str>, instance: &str, painted: Option<[u8; 3]>| {
        let mut doc = Document::new();
        let object = add_box(&mut doc, 0.0, 0.0);
        if let Some(inside) = inside {
            doc.add_node_tag(kernel::NodeId::Object(object), tag(inside))
                .unwrap();
        }
        if let Some(color) = painted {
            paint_all(&mut doc, object, color);
        }
        let (_, placed, _) = doc
            .make_component(&[kernel::NodeId::Object(object)])
            .unwrap();
        doc.add_node_tag(kernel::NodeId::Instance(placed), tag(instance))
            .unwrap();
        doc
    };
    for (inside, instance, want) in [(None, "a", TAG_RED), (Some("b"), "a", TAG_BLUE)] {
        let tinted = make(inside, instance, None);
        let tinted = TileMesh::from_document_by_tag(&tinted, Some(&colors)).unwrap();
        let painted = TileMesh::from_document(&make(inside, instance, Some(want))).unwrap();
        let (a, b) = (shoot_mesh(&dq, &tinted), shoot_mesh(&dq, &painted));
        assert!(a == b, "{inside:?} in {instance}: {}", diff(&a, &b));
    }
}

#[test]
fn colour_by_tag_replaces_an_image_also_when_faded() {
    let _serial = gpu_lock();
    let Some(dq) = gpu() else { return };
    let colors = by_tag(&[("a", TAG_RED)]);
    let white = Rgba8::rgb(255, 255, 255);
    let mut doc = box_with(textured_material(quadrants(), white), None);
    let object = doc.live_object_ids()[0];
    let textured = TileMesh::from_document(&doc).unwrap();
    doc.add_node_tag(kernel::NodeId::Object(object), tag("a"))
        .unwrap();
    assert_tinted(&dq, &doc, &colors, object, Some(TAG_RED), "textured");
    let tinted = TileMesh::from_document_by_tag(&doc, Some(&colors)).unwrap();
    assert!(shoot_mesh(&dq, &tinted) != shoot_mesh(&dq, &textured));

    let far = add_box(&mut doc, 500.0, 0.0);
    let (group, _) = doc.group_nodes(&[kernel::NodeId::Object(far)]).unwrap();
    doc.open_group_session(group).unwrap();
    assert_tinted(&dq, &doc, &colors, object, Some(TAG_RED), "faded");
}
