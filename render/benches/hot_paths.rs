//! Timings of the hot paths (issue #54): `cargo bench -p wangungis-render`.
//! What is measured and how to compare runs: SPEC.md, "Benchmark".

#[path = "hot_paths/compare.rs"]
mod compare;

use std::path::{Path, PathBuf};
use std::time::Instant;

use compare::{Row, compare, parse, table};
use inference::{ApertureMode, PickRay, SnapQuery, SnapWeights};
use kernel::{Document, ImportNode, ImportScene, MeshExtra, MeshRecipe, NO_MATERIAL, Point3, Vec3};
use wangungis_lod::{Polyhedron, RoofKind, roof_solid};
use wangungis_pointcloud::{Progress, import_las};
use wangungis_render::{Camera, DEPTH_FORMAT, OverlayLines, Projection, Renderer, TileMesh};
use wangungis_scene::project::{Project, TileKey, node_points};
use wangungis_tools::Scene;

// What the app uses (ui/src/main.rs and camera.rs): one sample, these formats.
const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const FOVY: f32 = 0.8;
const SNAP_REACH: f64 = 8.0;
const AXIS_LEN: f64 = 500.0;
const W: u32 = 1920;
const H: u32 = 1080;

const FACES: usize = 1_000_000;
/// Change it whenever the fixture changes: it names the cached file.
const FIXTURE_VERSION: u32 = 1;
const FRAMES: usize = 240;
const WARM_UP: usize = 30;
const RAYS: usize = 1000;
const LAS_POINTS: usize = 5_000_000;

fn main() {
    // `cargo test --all-targets` runs this binary without `--bench`, with the
    // test harness's own arguments.
    if !std::env::args().any(|a| a == "--bench") {
        return;
    }
    let mut args = std::env::args().skip(1);
    let (mut save, mut against, mut limit) = (None, None, 15.0);
    while let Some(a) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| panic!("{a} needs a value"));
        match a.as_str() {
            "--bench" => {}
            "--save" => save = Some(path_from_root(&value())),
            "--against" => against = Some(path_from_root(&value())),
            "--limit" => limit = value().parse().expect("--limit takes a percentage"),
            _ => panic!("unknown argument {a}"),
        }
    }
    // Read first: a wrong path must not cost a whole run.
    let base = against.map(|p| std::fs::read_to_string(p).expect("read baseline"));

    let wanted = std::env::var("WANGUNGIS_BENCH_FACES").map_or(FACES, |v| {
        v.parse().expect("WANGUNGIS_BENCH_FACES is a number")
    });
    let gpu = Gpu::new();
    let mut rows = Vec::new();

    let bytes = fixture(wanted);
    let (project, faces) = view("", &bytes, &gpu, &mut rows);
    assert!(
        faces.abs_diff(wanted) * 100 <= wanted,
        "fixture has {faces} faces, wanted {wanted}"
    );
    rows.push(timed("save", 5, || {
        std::hint::black_box(project.save());
    }));
    las_import(&mut rows);
    snap("", project, &mut rows);

    if let Some(path) = std::env::var_os("WANGUNGIS_BENCH_PROJECT") {
        let path = path_from_root(path.to_str().expect("UTF-8 path"));
        let bytes = std::fs::read(path).expect("read WANGUNGIS_BENCH_PROJECT");
        let (project, faces) = view("project_", &bytes, &gpu, &mut rows);
        eprintln!("project: {faces} faces");
        snap("project_", project, &mut rows);
    }

    let out = format!(
        "# adapter: {}\n# faces: {faces}\n{}",
        gpu.name,
        table(&rows)
    );
    print!("{out}");
    if let Some(path) = save {
        std::fs::write(path, &out).expect("write --save file");
    }
    if let Some(base) = base {
        assert!(
            base.contains(&format!("# faces: {faces}\n")),
            "the baseline is of another fixture size"
        );
        let base = parse(&base);
        let (report, ok) = compare(&base, &rows, limit);
        print!("\nchange against the baseline (limit {limit} %)\n{report}");
        if !ok {
            std::process::exit(1);
        }
    }
}

/// Cargo runs a bench in its package folder; paths are meant from the workspace.
fn path_from_root(p: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(p)
}

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1e3
}

/// Median and 95th percentile (nearest rank) of `times`, in ms.
fn row(name: &str, mut times: Vec<f64>) -> Row {
    times.sort_by(f64::total_cmp);
    let at = |q: f64| times[((q * times.len() as f64).ceil() as usize).max(1) - 1];
    let r = Row {
        name: name.to_string(),
        median: at(0.5),
        p95: at(0.95),
    };
    eprintln!("{name}: {:.3} ms (n = {})", r.median, times.len());
    r
}

fn timed(name: &str, runs: usize, mut f: impl FnMut()) -> Row {
    let times = (0..runs)
        .map(|_| {
            let t = Instant::now();
            f();
            ms(t)
        })
        .collect();
    row(name, times)
}

// ---- open, meshes, frame ----

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    name: String,
}

impl Gpu {
    fn new() -> Gpu {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .expect("a GPU adapter");
        let info = adapter.get_info();
        assert!(
            info.device_type != wgpu::DeviceType::Cpu,
            "{} is a software adapter",
            info.name
        );
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).expect("a GPU device");
        let name = format!("{} ({:?})", info.name, info.backend);
        eprintln!("adapter: {name}");
        Gpu {
            device,
            queue,
            name,
        }
    }
}

/// `open`, `meshes` and `frame` of the project in `bytes`. Returns it with its
/// face count.
fn view(prefix: &str, bytes: &[u8], gpu: &Gpu, rows: &mut Vec<Row>) -> (Project, usize) {
    let mut times = Vec::new();
    let mut project = None;
    for _ in 0..3 {
        // Dropped outside the clock, and never two copies in memory.
        drop(project.take());
        let t = Instant::now();
        project = Some(Project::open(bytes).expect("open the project"));
        times.push(ms(t));
    }
    rows.push(row(&format!("{prefix}open"), times));
    let project = project.expect("opened");

    let (mut times, mut meshes) = (Vec::new(), Vec::new());
    for _ in 0..3 {
        meshes.clear();
        let t = Instant::now();
        meshes.extend(
            project
                .tiles
                .iter()
                .map(|(k, d)| (k.center(), TileMesh::from_document(d).expect("mesh"))),
        );
        times.push(ms(t));
    }
    rows.push(row(&format!("{prefix}meshes"), times));
    let faces = project
        .tiles
        .values()
        .flat_map(|d| {
            d.visible_object_ids()
                .into_iter()
                .map(|id| d.object(id).expect("visible object").faces().len())
        })
        .sum();
    rows.push(frame(&format!("{prefix}frame"), gpu, &meshes));
    (project, faces)
}

/// One orbit frame from the camera to the GPU being done, as `App::render`
/// draws it. The camera circles the whole model at the app's default pitch.
fn frame(name: &str, gpu: &Gpu, meshes: &[([f64; 3], TileMesh)]) -> Row {
    let Gpu { device, queue, .. } = gpu;
    let mut renderer = Renderer::new(device, COLOR_FORMAT);
    let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
    for (origin, mesh) in meshes {
        renderer.add_tile(device, queue, *origin, mesh);
        if let Some((a, b)) = mesh.bounds() {
            for k in 0..3 {
                lo[k] = lo[k].min(origin[k] + f64::from(a[k]));
                hi[k] = hi[k].max(origin[k] + f64::from(b[k]));
            }
        }
    }
    assert!(lo[0] <= hi[0], "nothing to draw");
    let axes: Vec<OverlayLines> = (0..3)
        .map(|k| {
            let (mut color, mut a, mut b) = ([0.0f32; 3], [0.0; 3], [0.0; 3]);
            (color[k], a[k], b[k]) = (0.8, -AXIS_LEN, AXIS_LEN);
            OverlayLines {
                color,
                lines: vec![(a, b)],
            }
        })
        .collect();
    renderer.set_overlay(device, &axes);

    let target = |format| {
        device
            .create_texture(&wgpu::TextureDescriptor {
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
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&Default::default())
    };
    let (color, depth) = (target(COLOR_FORMAT), target(DEPTH_FORMAT));

    // "Zoom extents", as `Orbit::fit` does for a wide view.
    let center: [f64; 3] = std::array::from_fn(|k| (lo[k] + hi[k]) / 2.0);
    let radius = (0..3).map(|k| (hi[k] - lo[k]).powi(2)).sum::<f64>().sqrt() / 2.0;
    let distance = radius.max(1.0) / (f64::from(FOVY) / 2.0).sin() * 1.1;
    let times = (0..WARM_UP + FRAMES)
        .map(|i| {
            let yaw = i as f64 / FRAMES as f64 * std::f64::consts::TAU;
            let t = Instant::now();
            let eye = orbit_eye(center, distance, yaw, 0.6);
            let cam = Camera {
                eye,
                target: center,
                up: [0.0, 0.0, 1.0],
                projection: Projection::Perspective { fovy: FOVY },
                aspect: W as f32 / H as f32,
                near: (distance * 0.01) as f32,
                far: (distance * 100.0) as f32,
            };
            renderer.prepare(queue, &cam);
            let mut enc = device.create_command_encoder(&Default::default());
            {
                let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("viewport"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &color,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 0.93,
                                g: 0.94,
                                b: 0.95,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                renderer.draw(&mut pass);
            }
            queue.submit([enc.finish()]);
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("GPU done");
            ms(t)
        })
        .skip(WARM_UP)
        .collect();
    row(name, times)
}

fn orbit_eye(target: [f64; 3], distance: f64, yaw: f64, pitch: f64) -> [f64; 3] {
    let (sp, cp) = pitch.sin_cos();
    let (sy, cy) = yaw.sin_cos();
    let back = [cp * cy, cp * sy, sp];
    std::array::from_fn(|k| target[k] + distance * back[k])
}

// ---- LAS import ----

fn las_import(rows: &mut Vec<Row>) {
    let dir = std::env::temp_dir().join(format!("wangungis-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp folder");
    let (source, cache) = (dir.join("points.las"), dir.join("points.wpc"));
    let header = las::Builder::from((1, 2)).into_header().expect("header");
    let mut writer = las::Writer::from_path(&source, header).expect("LAS writer");
    let mut rng = Rng(5);
    for _ in 0..LAS_POINTS {
        let point = las::Point {
            x: rng.next() * 2000.0 - 1000.0,
            y: rng.next() * 2000.0 - 1000.0,
            z: rng.next() * 30.0,
            ..Default::default()
        };
        writer.write_point(point).expect("write a point");
    }
    writer.close().expect("close the LAS");
    drop(writer);
    let times = (0..3)
        .map(|_| {
            let t = Instant::now();
            import_las(&source, &cache, None, &Progress::default()).expect("import");
            let took = ms(t);
            std::fs::remove_file(&cache).expect("remove the cache");
            took
        })
        .collect();
    rows.push(row("las_import", times));
    std::fs::remove_dir_all(&dir).expect("remove the temp folder");
}

// ---- snap ----

/// Snaps from eyes 60 to 260 m away, each aimed within half a metre of a
/// corner of some building, as a user drawing against the model aims.
fn snap(prefix: &str, project: Project, rows: &mut Vec<Row>) {
    let mut rng = Rng(1);
    // One corner of each top-level node.
    let mut corners = Vec::new();
    for (key, doc) in &project.tiles {
        let c = key.center();
        for node in doc.top_level_nodes() {
            let points = node_points(doc, node);
            if let Some(p) = points.get((rng.next() * points.len() as f64) as usize) {
                corners.push([c[0] + p.x, c[1] + p.y, c[2] + p.z]);
            }
        }
    }
    assert!(!corners.is_empty(), "nothing to snap to");
    let aperture = (2.0 * (f64::from(FOVY) / 2.0).tan() * SNAP_REACH / f64::from(H)).atan();
    let queries: Vec<SnapQuery> = (0..RAYS)
        .map(|_| {
            let corner = corners[(rng.next() * corners.len() as f64) as usize];
            let target: [f64; 3] = std::array::from_fn(|k| corner[k] + rng.next() - 0.5);
            let distance = 60.0 + rng.next() * 200.0;
            let yaw = rng.next() * std::f64::consts::TAU;
            let e = orbit_eye(target, distance, yaw, 0.3 + rng.next() * 0.8);
            SnapQuery {
                ray: PickRay {
                    origin: Point3::new(e[0], e[1], e[2]),
                    direction: Vec3::new(target[0] - e[0], target[1] - e[1], target[2] - e[2]),
                },
                anchor: None,
                lock: None,
                aperture,
                aperture_mode: ApertureMode::Cone,
                constraint_plane: None,
                weights: SnapWeights::default(),
                soft_axis_aperture_scale: None,
                off_plane_points: false,
                see_through_points: false,
            }
        })
        .collect();

    let mut scene = Scene::new(project);
    rows.push(timed(&format!("{prefix}snap_first"), 1, || {
        std::hint::black_box(scene.snap(&queries[0]));
    }));
    // Indices are built per cell when a ray first comes near: build them all.
    let hits = queries.iter().filter(|q| scene.snap(q).is_some()).count();
    assert!(hits * 2 > RAYS, "only {hits} of {RAYS} rays hit");
    let times = queries
        .iter()
        .map(|q| {
            let t = Instant::now();
            std::hint::black_box(scene.snap(q));
            ms(t)
        })
        .collect();
    rows.push(row(&format!("{prefix}snap"), times));
}

// ---- fixture ----

/// splitmix64 as 0..1: the same sequence on every machine.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Saved bytes of a city of about `faces` faces on 3 x 3 tiles, cached under
/// `target/bench-fixtures/`.
fn fixture(faces: usize) -> Vec<u8> {
    let dir = path_from_root("target/bench-fixtures");
    let path = dir.join(format!("city-v{FIXTURE_VERSION}-{faces}.hew"));
    if let Ok(bytes) = std::fs::read(&path) {
        eprintln!("fixture: {} ({} MB)", path.display(), bytes.len() >> 20);
        return bytes;
    }
    let t = Instant::now();
    let bytes = city(faces).save();
    std::fs::create_dir_all(&dir).expect("fixture folder");
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, &bytes).expect("write fixture");
    std::fs::rename(&temp, &path).expect("name fixture");
    eprintln!(
        "fixture: built in {:.1} s, {} MB",
        t.elapsed().as_secs_f64(),
        bytes.len() >> 20
    );
    bytes
}

fn city(faces: usize) -> Project {
    let mut project = Project::new(None).expect("empty project");
    let mut rng = Rng(2);
    let mut made = 0;
    for n in 0..9 {
        let key = TileKey {
            i: n as i32 % 3 - 1,
            j: n as i32 / 3 - 1,
        };
        // Buildings until this tile's share is reached, so the total is off by
        // less than one building.
        let quota = faces * (n + 1) / 9;
        // A building has about 13 faces.
        let side = ((faces as f64 / 9.0 / 13.0).sqrt().ceil() as usize).max(1) + 1;
        let step = 1000.0 / side as f64;
        let mut roots = Vec::new();
        while made < quota {
            let k = roots.len();
            let at = [
                (k % side) as f64 * step - 500.0 + step / 2.0,
                (k / side) as f64 * step - 500.0 + step / 2.0,
            ];
            assert!(at[1] < 500.0, "the tile grid is too small");
            let poly = building(k, at, (step * 0.6).min(9.0), &mut rng);
            made += poly.faces.len();
            roots.push(ImportNode::Mesh(recipe(k, poly)));
        }
        let asked = roots.len();
        let doc: &mut Document = project.tile_mut(key).expect("tile in bounds");
        let scene = ImportScene {
            materials: Vec::new(),
            defs: Vec::new(),
            roots,
            guides: Vec::new(),
            tags: Vec::new(),
            camera: None,
            scenes: Vec::new(),
            section: None,
            view_style: None,
            extra: Default::default(),
        };
        let (report, _) = doc.ingest(scene, Vec::new()).expect("ingest");
        assert_eq!(report.watertight, asked, "every building is a solid");
    }
    project
}

/// Gable and hip houses, and prisms of 8 to 24 sides, about `size` m wide.
fn building(k: usize, [x, y]: [f64; 2], size: f64, rng: &mut Rng) -> Polyhedron {
    let (a, b) = (size * (0.35 + 0.15 * rng.next()), size * 0.3);
    let eave = 3.0 + rng.next() * 6.0;
    let kind = match k % 6 {
        0 => RoofKind::Gable,
        1 => RoofKind::Hip,
        n => return prism([x, y], size / 2.0, eave, [8, 12, 16, 24][n - 2]),
    };
    let rect = [
        [x - a, y - b],
        [x + a, y - b],
        [x + a, y + b],
        [x - a, y + b],
    ];
    roof_solid(rect, 0.0, eave, kind, 1.5 + rng.next(), 0.0).expect("a house")
}

fn prism([x, y]: [f64; 2], r: f64, height: f64, n: usize) -> Polyhedron {
    let positions = [0.0, height]
        .into_iter()
        .flat_map(|z| {
            (0..n).map(move |i| {
                let (s, c) = (i as f64 / n as f64 * std::f64::consts::TAU).sin_cos();
                [x + r * c, y + r * s, z]
            })
        })
        .collect();
    let mut faces = vec![(0..n).rev().collect(), (n..2 * n).collect::<Vec<_>>()];
    faces.extend((0..n).map(|i| {
        let j = (i + 1) % n;
        vec![i, j, j + n, i + n]
    }));
    let face_holes = vec![Vec::new(); faces.len()];
    Polyhedron {
        positions,
        faces,
        face_holes,
    }
}

fn recipe(k: usize, poly: Polyhedron) -> MeshRecipe {
    let n = poly.faces.len();
    MeshRecipe {
        name: format!("Building {k}"),
        positions: poly
            .positions
            .iter()
            .map(|p| Point3::new(p[0], p[1], p[2]))
            .collect(),
        faces: poly.faces,
        face_materials: vec![NO_MATERIAL; n],
        face_uv_frames: vec![None; n],
        face_holes: poly.face_holes,
        base_material: NO_MATERIAL,
        tags: Vec::new(),
        extra: MeshExtra::default(),
    }
}
