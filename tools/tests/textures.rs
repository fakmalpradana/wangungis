//! Textures (#50) through `Scene`.

use std::io::Cursor;
use std::num::NonZeroU32;

use inference::{ElementRef, SnapSource};
use kernel::{AttrValue, Document, FaceId, ObjectId, Point3, Rgba8, Transform, UvFrame, Vec3};
use wangungis_lod::Surface;
use wangungis_scene::ProjectOrigin;
use wangungis_scene::project::{Project, TileKey};
use wangungis_tools::{
    EditError, Movable, OpeningKind, OpeningRef, OpeningSpec, Paint, Prism, Scene, TexturePosition,
};

fn png(w: u32, h: u32, shade: u8) -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(w, h, image::Rgba([shade, 10, 10, 255]));
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn brick() -> Paint {
    Paint::texture("brick", png(4, 2, 200), [2.0, 1.0]).unwrap()
}

fn red() -> Paint {
    Paint {
        name: "red".into(),
        color: Rgba8::rgb(200, 0, 0),
        texture: None,
    }
}

/// A 10 x 8 x 3 house with its low corner at (10, 10, 0).
fn house() -> (Scene, TileKey, ObjectId) {
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [430_000.123, 9_150_000.456, 12.5],
    };
    let mut s = Scene::new(Project::new(Some(origin)).unwrap());
    s.add_footprints(&[Prism {
        outer: vec![[10.0, 10.0], [20.0, 10.0], [20.0, 18.0], [10.0, 18.0]],
        holes: vec![],
        height: 3.0,
        attrs: vec![("class".into(), AttrValue::Text("Building".into()))],
    }])
    .unwrap();
    let (key, o) = solid(&s);
    (s, key, o)
}

fn solid(s: &Scene) -> (TileKey, ObjectId) {
    let (key, doc) = s.project().tiles.iter().next().unwrap();
    (*key, doc.visible_object_ids()[0])
}

fn doc(s: &Scene) -> &Document {
    s.project().tiles.values().next().unwrap()
}

const FRONT: Vec3 = Vec3 {
    x: 0.0,
    y: -1.0,
    z: 0.0,
};

/// The outermost face looking along `dir`.
fn facing(s: &Scene, o: ObjectId, dir: Vec3) -> FaceId {
    let object = doc(s).object(o).unwrap();
    let out = |p: Point3| (p - Point3::ORIGIN).dot(dir);
    object
        .faces()
        .iter()
        .filter(|(_, f)| f.plane.normal().dot(dir) > 0.999)
        .max_by(|a, b| out(a.1.plane.point()).total_cmp(&out(b.1.plane.point())))
        .unwrap()
        .0
}

fn on(object: ObjectId, face: FaceId) -> SnapSource {
    SnapSource {
        object,
        element: ElementRef::Face(face),
        instance: None,
    }
}

/// Every textured face of `doc`: its material's name and image size, and its frame.
fn textured(doc: &Document, o: ObjectId) -> Vec<(FaceId, String, [f64; 2], Option<UvFrame>)> {
    let object = doc.object(o).unwrap();
    object
        .faces()
        .iter()
        .filter_map(|(id, f)| {
            let m = doc.material(f.material?)?;
            let t = m.texture.as_ref()?;
            Some((id, m.name.clone(), t.world_size, f.uv_frame))
        })
        .collect()
}

/// Image position of the tile-local point `p` on `face`.
fn uv(doc: &Document, o: ObjectId, face: FaceId, p: [f64; 3]) -> [f64; 2] {
    let frame = doc.face_uv_frame(o, face).unwrap().unwrap();
    frame.apply(Point3::new(p[0], p[1], p[2]))
}

fn near(a: [f64; 2], b: [f64; 2]) {
    assert!(
        (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9,
        "{a:?} != {b:?}"
    );
}

#[test]
fn a_bad_image_or_size_is_refused() {
    let key = |r: Result<Paint, EditError>| match r {
        Err(EditError::Refused(k)) => k,
        other => panic!("{other:?}"),
    };
    let good = png(2, 2, 1);
    assert_eq!(
        key(Paint::texture("a.png", b"GIF89a....".to_vec(), [1.0, 1.0])),
        "error.texture_format"
    );
    assert_eq!(
        key(Paint::texture("a", good[..30].to_vec(), [1.0, 1.0])),
        "error.texture_broken"
    );
    assert_eq!(
        key(Paint::texture("a", png(8193, 1, 1), [1.0, 1.0])),
        "error.texture_too_big"
    );
    assert_eq!(
        key(Paint::texture("a", vec![0; (64 << 20) + 1], [1.0, 1.0])),
        "error.texture_file_too_big"
    );
    for size in [
        [0.0, 1.0],
        [1.0, -1.0],
        [f64::NAN, 1.0],
        [1.0, f64::INFINITY],
        [1e-9, 1.0],
        [1.0, 1e9],
    ] {
        assert_eq!(
            key(Paint::texture("a", good.clone(), size)),
            "error.texture_size",
            "{size:?}"
        );
    }
    // A file name cannot turn a face into a window.
    let paint = Paint::texture("wangungis:window", good, [1.0, 1.0]).unwrap();
    assert_eq!(Surface::from_label(&paint.name), None);
}

#[test]
fn painting_a_texture_is_one_upright_undo_step() {
    let (mut s, key, o) = house();
    let front = facing(&s, o, FRONT);
    let right = facing(&s, o, Vec3::new(1.0, 0.0, 0.0));
    let top = facing(&s, o, Vec3::new(0.0, 0.0, 1.0));
    let brick = brick();
    s.paint(key, on(o, front), Some(&brick)).unwrap();
    let one = textured(doc(&s), o);
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].2, [2.0, 1.0]);
    // Right along the wall and down it, one image per 2 x 1 m.
    let c = key.center();
    let corner = [-c[0], -c[1], 0.0];
    let at = |x: f64, z: f64| uv(doc(&s), o, front, [corner[0] + x, corner[1] + 10.0, z]);
    let start = at(10.0, 3.0);
    near(at(12.0, 3.0), [start[0] + 1.0, start[1]]);
    near(at(10.0, 2.0), [start[0], start[1] + 1.0]);

    // The same again is no step; a second face shares the material.
    s.paint(key, on(o, front), Some(&brick)).unwrap();
    s.paint(key, on(o, right), Some(&brick)).unwrap();
    s.paint(key, on(o, top), Some(&brick)).unwrap();
    assert_eq!(doc(&s).material_ids().len(), 1);
    // The same image at another size is another material.
    let wide = Paint::texture("brick", png(4, 2, 200), [4.0, 1.0]).unwrap();
    s.paint(key, on(o, top), Some(&wide)).unwrap();
    assert_eq!(doc(&s).material_ids().len(), 2);

    for _ in 0..4 {
        s.undo().unwrap();
    }
    assert!(textured(doc(&s), o).is_empty());
    assert!(
        doc(&s)
            .object(o)
            .unwrap()
            .faces()
            .values()
            .all(|f| f.uv_frame.is_none())
    );
    assert!(doc(&s).object(o).is_some());
    s.undo().unwrap();
    assert!(
        s.project()
            .tiles
            .values()
            .all(|d| d.visible_object_ids().is_empty())
    );
    s.redo().unwrap();
    s.redo().unwrap();
    assert_eq!(textured(doc(&s), o), one);
}

#[test]
fn a_color_over_a_texture_and_taking_paint_off() {
    let (mut s, key, o) = house();
    let front = facing(&s, o, FRONT);
    s.paint(key, on(o, front), Some(&brick())).unwrap();
    s.paint(key, on(o, front), Some(&red())).unwrap();
    assert!(textured(doc(&s), o).is_empty());
    assert_eq!(s.texture_position(key, on(o, front)), None);
    s.undo().unwrap();
    assert_eq!(textured(doc(&s), o).len(), 1);
    s.paint(key, on(o, front), None).unwrap();
    assert_eq!(doc(&s).face_material(o, front), None);
}

fn at(shift: [f64; 2], rotation_deg: f64, scale: f64) -> TexturePosition {
    TexturePosition {
        shift,
        rotation_deg,
        scale,
    }
}

#[test]
fn position_reads_back_moves_the_image_and_undoes() {
    let (mut s, key, o) = house();
    let front = facing(&s, o, FRONT);
    s.paint(key, on(o, front), Some(&brick())).unwrap();
    let source = on(o, front);
    let read = |s: &Scene| s.texture_position(key, source).unwrap();
    let same = |a: TexturePosition, b: TexturePosition| {
        near(a.shift, b.shift);
        near([a.rotation_deg, a.scale], [b.rotation_deg, b.scale]);
    };
    same(read(&s), at([0.0, 0.0], 0.0, 1.0));

    let c = key.center();
    let p = |x: f64, z: f64| [x - c[0], 10.0 - c[1], z];
    let before = uv(doc(&s), o, front, p(13.0, 1.0));
    // Half a metre right and 0.25 m down: the image goes with it.
    s.set_texture_position(key, source, at([0.5, 0.25], 0.0, 1.0))
        .unwrap();
    near(uv(doc(&s), o, front, p(13.5, 0.75)), before);
    same(read(&s), at([0.5, 0.25], 0.0, 1.0));

    // Turned a quarter clockwise at twice the size (4 x 2 m): the image's right
    // points down the wall, and its bottom to the left.
    s.set_texture_position(key, source, at([0.0, 0.0], 90.0, 2.0))
        .unwrap();
    same(read(&s), at([0.0, 0.0], 90.0, 2.0));
    let start = uv(doc(&s), o, front, p(12.0, 2.0));
    near(
        uv(doc(&s), o, front, p(12.0, 0.0)),
        [start[0] + 0.5, start[1]],
    );
    near(
        uv(doc(&s), o, front, p(14.0, 2.0)),
        [start[0], start[1] - 1.0],
    );
    s.set_texture_position(key, source, at([-1.0, 2.0], -135.0, 0.5))
        .unwrap();
    same(read(&s), at([-1.0, 2.0], -135.0, 0.5));

    // Where it already is: no step.
    s.set_texture_position(key, source, read(&s)).unwrap();
    s.undo().unwrap();
    same(read(&s), at([0.0, 0.0], 90.0, 2.0));
    s.undo().unwrap();
    same(read(&s), at([0.5, 0.25], 0.0, 1.0));
    s.undo().unwrap();
    same(read(&s), at([0.0, 0.0], 0.0, 1.0));
    s.redo().unwrap();
    same(read(&s), at([0.5, 0.25], 0.0, 1.0));
}

#[test]
fn a_refused_position_changes_nothing() {
    let (mut s, key, o) = house();
    let front = facing(&s, o, FRONT);
    let other = facing(&s, o, Vec3::new(1.0, 0.0, 0.0));
    s.paint(key, on(o, front), Some(&brick())).unwrap();
    s.paint(key, on(o, other), Some(&red())).unwrap();
    s.undo().unwrap();
    let saved = s.project().save();
    for bad in [
        at([f64::NAN, 0.0], 0.0, 1.0),
        at([0.0, 1e9], 0.0, 1.0),
        at([0.0, 0.0], f64::INFINITY, 1.0),
        at([0.0, 0.0], 0.0, 0.0),
        at([0.0, 0.0], 0.0, -1.0),
        at([0.0, 0.0], 0.0, 1e-9),
        at([0.0, 0.0], 0.0, 1e9),
    ] {
        let got = s.set_texture_position(key, on(o, front), bad);
        assert_eq!(
            got,
            Err(EditError::Refused("error.texture_position")),
            "{bad:?}"
        );
    }
    assert_eq!(
        s.set_texture_position(key, on(o, other), at([0.0, 0.0], 0.0, 1.0)),
        Err(EditError::Refused("error.texture_none"))
    );
    assert_eq!(s.project().save(), saved);
    assert!(s.can_redo());
}

#[test]
fn texture_and_position_survive_save_and_open() {
    let (mut s, key, o) = house();
    let front = facing(&s, o, FRONT);
    s.paint(key, on(o, front), Some(&brick())).unwrap();
    s.set_texture_position(key, on(o, front), at([0.5, 0.25], 30.0, 1.5))
        .unwrap();
    let want = (textured(doc(&s), o), s.texture_position(key, on(o, front)));
    let saved = s.project().save();
    let again = Scene::new(Project::open(&saved).unwrap());
    let (key, o) = solid(&again);
    let front = facing(&again, o, FRONT);
    let got = textured(doc(&again), o);
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].1.as_str(), got[0].2), ("brick", [2.0, 1.0]));
    assert_eq!(got[0].3, want.0[0].3);
    assert_eq!(again.texture_position(key, on(o, front)), want.1);
    let (_, material) = doc(&again).materials().iter().next().unwrap();
    assert_eq!(material.texture, brick().texture);
}

#[test]
fn a_copy_and_an_instance_keep_the_frame() {
    let (mut s, key, o) = house();
    let front = facing(&s, o, FRONT);
    s.paint(key, on(o, front), Some(&brick())).unwrap();
    let frame = textured(doc(&s), o)[0].3.unwrap();
    let node = kernel::NodeId::Object(o);
    let by = Transform::translation(Vec3::new(0.0, 20.0, 0.0));
    s.copy(
        &Movable::Node { tile: key, node },
        &by,
        NonZeroU32::new(1).unwrap(),
    )
    .unwrap();
    let copy = *doc(&s)
        .visible_object_ids()
        .iter()
        .find(|&&id| id != o)
        .unwrap();
    let copied = textured(doc(&s), copy);
    assert_eq!(copied.len(), 1);
    // The image goes with the copy: the same place on it, 20 m on.
    let p = Point3::new(3.0, 4.0, 1.0);
    let moved = p + Vec3::new(0.0, 20.0, 0.0);
    near(copied[0].3.unwrap().apply(moved), frame.apply(p));

    let instance = s.make_component(key, &[node]).unwrap();
    s.copy(
        &Movable::Node {
            tile: key,
            node: instance,
        },
        &by,
        NonZeroU32::new(1).unwrap(),
    )
    .unwrap();
    // An instance shares the definition, so its texture and frame.
    let d = doc(&s);
    let kernel::NodeId::Instance(i) = instance else {
        panic!("no instance")
    };
    let member = d.expanded_def_placements(d.instance_def(i).unwrap())[0].0;
    assert_eq!(d.instance_ids().len(), 2);
    assert!(
        d.object(member)
            .unwrap()
            .faces()
            .values()
            .any(|f| f.uv_frame.is_some())
    );
    // Faces inside a component are not painted or placed.
    let face = d.object(member).unwrap().faces().keys().next().unwrap();
    let inside = SnapSource {
        object: member,
        element: ElementRef::Face(face),
        instance: Some(i),
    };
    assert!(s.paint(key, inside, Some(&brick())).is_err());
    assert_eq!(s.texture_position(key, inside), None);
    s.undo().unwrap();
    s.undo().unwrap();
    s.undo().unwrap();
    assert_eq!(textured(doc(&s), o)[0].3, Some(frame));
}

#[test]
fn push_pull_keeps_the_texture_and_does_not_lose_frames() {
    let (mut s, key, o) = house();
    let front = facing(&s, o, FRONT);
    s.paint(key, on(o, front), Some(&brick())).unwrap();
    let frame = textured(doc(&s), o)[0].3;
    s.push_pull(key, on(o, front), 1.0).unwrap();
    let (key2, o2) = solid(&s);
    let front = facing(&s, o2, FRONT);
    let now = textured(doc(&s), o2);
    assert!(now.iter().any(|t| t.0 == front && t.3 == frame), "{now:?}");
    assert!(s.texture_position(key2, on(o2, front)).is_some());
    s.undo().unwrap();
    s.undo().unwrap();
    assert!(textured(doc(&s), o).is_empty());
}

fn window_on(s: &mut Scene, x: f64) -> OpeningRef {
    let (key, o) = solid(s);
    let wall = facing(s, o, FRONT);
    let c = key.center();
    let at = Point3::new(x - c[0], 10.0 - c[1], -c[2]);
    s.add_opening(key, o, wall, at, OpeningSpec::new(OpeningKind::Window))
        .unwrap()
}

/// (name, textured) of every face's material.
fn looks(s: &Scene) -> Vec<(String, bool)> {
    let (_, o) = solid(s);
    let d = doc(s);
    d.object(o)
        .unwrap()
        .faces()
        .keys()
        .filter_map(|f| d.material(d.face_material(o, f)?))
        .map(|m| (m.name.clone(), m.texture.is_some()))
        .collect()
}

fn count(s: &Scene, name: &str, image: bool) -> usize {
    looks(s)
        .iter()
        .filter(|l| l.0 == name && l.1 == image)
        .count()
}

#[test]
fn a_textured_window_stays_a_window_and_keeps_its_image_on_a_move() {
    let (mut s, key, _) = house();
    let window = window_on(&mut s, 15.0);
    let back = on(window.object, window.back);
    s.paint(key, back, Some(&brick())).unwrap();
    assert_eq!(count(&s, "wangungis:window", true), 1);
    let now = s.opening_now(&window).expect("still a window");
    assert_eq!(now.spec.color, None);
    s.set_texture_position(key, back, at([0.3, 0.1], 10.0, 1.0))
        .unwrap();
    let frame = textured(doc(&s), window.object)[0].3;
    let moved = s
        .move_opening(&now, now.at + Vec3::new(1.0, 0.0, 0.0))
        .unwrap();
    assert_eq!(count(&s, "wangungis:window", true), 1);
    let kept = textured(doc(&s), moved.object);
    assert_eq!(kept.len(), 1);
    assert_eq!((kept[0].0, kept[0].3), (moved.back, frame));
    s.undo().unwrap();
    assert_eq!(textured(doc(&s), window.object)[0].3, frame);

    // Taking the paint off a labelled face leaves the label and its color.
    s.paint(key, back, None).unwrap();
    assert_eq!(count(&s, "wangungis:window", false), 1);
}

#[test]
fn an_opening_in_a_textured_wall_has_textured_sides() {
    let (mut s, key, o) = house();
    let front = facing(&s, o, FRONT);
    s.paint(key, on(o, front), Some(&brick())).unwrap();
    window_on(&mut s, 15.0);
    let wall = Surface::Wall.label().unwrap();
    assert_eq!(count(&s, wall, true), 4);
    assert_eq!(count(&s, "brick", true), 1);
    let (_, o) = solid(&s);
    let all = textured(doc(&s), o);
    assert!(all.iter().all(|t| t.3.is_some()), "{all:?}");
}

/// `s` with its document changed behind the scene's back, as a file from elsewhere is.
fn reopened(s: &Scene, change: impl FnOnce(&mut Document)) -> Scene {
    let mut p = Project::open(&s.project().save()).unwrap();
    let key = *p.tiles.keys().next().unwrap();
    change(p.tile_mut(key).unwrap());
    Scene::new(p)
}

#[test]
fn painting_the_same_image_again_puts_an_unplaced_one_upright() {
    let (mut s, key, o) = house();
    let face = facing(&s, o, FRONT);
    s.paint(key, on(o, face), Some(&brick())).unwrap();
    let upright = textured(doc(&s), o)[0].3;
    assert!(upright.is_some());
    let mut s = reopened(&s, |doc| {
        let o = doc.visible_object_ids()[0];
        let face = textured(doc, o)[0].0;
        doc.set_face_uv_frame(o, face, None).unwrap();
    });
    let (key, o) = solid(&s);
    let face = textured(doc(&s), o)[0].0;
    s.paint(key, on(o, face), Some(&brick())).unwrap();
    assert_eq!(textured(doc(&s), o)[0].3, upright);
    s.undo().unwrap();
    assert_eq!(textured(doc(&s), o)[0].3, None, "one step");
    s.redo().unwrap();
    // A placed image stays where the user put it.
    let moved = at([0.5, 0.25], 30.0, 2.0);
    s.set_texture_position(key, on(o, face), moved).unwrap();
    let placed = textured(doc(&s), o)[0].3;
    s.paint(key, on(o, face), Some(&brick())).unwrap();
    assert_eq!(textured(doc(&s), o)[0].3, placed);
}

#[test]
fn an_opening_in_a_wall_with_a_damaged_image_size_works() {
    let (s, _, _) = house();
    let mut s = reopened(&s, |doc| {
        let o = doc.visible_object_ids()[0];
        let mut texture = brick().texture.unwrap();
        texture.world_size = [0.0, 1.0];
        let m = doc.add_material(kernel::Material {
            pbr: None,
            name: "bad".into(),
            color: Rgba8::rgb(1, 2, 3),
            texture: Some(texture),
        });
        doc.set_object_material(o, Some(m)).unwrap();
    });
    window_on(&mut s, 15.0);
    let (_, o) = solid(&s);
    for (_, _, _, frame) in textured(doc(&s), o) {
        assert!(frame.is_none_or(|f| f.u0.is_finite() && f.s.length().is_finite()));
    }
    assert_eq!(count(&s, "wangungis:window", false), 1);
}

#[test]
fn a_refused_image_reads_as_its_own_sentence() {
    let e = Paint::texture("a", b"GIF89a".to_vec(), [1.0, 1.0]).unwrap_err();
    assert_eq!(e.to_string(), wangungis_i18n::t("error.texture_format"));
}
