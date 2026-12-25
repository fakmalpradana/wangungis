//! Orbit camera controls (#31 orbit/pan/zoom, #32 zoom extents), pure `f64`.

use eframe::egui;
use kernel::{Point3, Vec3};
use wangungis_render::{Camera, Projection};
use wangungis_tools::HalfSpace;

pub const FOVY: f32 = 0.8;
/// Standard views: label key, yaw, pitch (rad).
pub const VIEWS: [(&str, f64, f64); 6] = [
    ("view.top", -std::f64::consts::FRAC_PI_2, PITCH_LIMIT),
    ("view.front", -std::f64::consts::FRAC_PI_2, 0.0),
    ("view.back", std::f64::consts::FRAC_PI_2, 0.0),
    ("view.left", std::f64::consts::PI, 0.0),
    ("view.right", 0.0, 0.0),
    ("view.iso", -2.356194490192345, 0.6154797086703873),
];

/// Camera orbiting `target` at `distance`, z up. Angles in radians.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Orbit {
    pub target: [f64; 3],
    pub distance: f64,
    pub yaw: f64,
    pub pitch: f64,
    /// Bounding sphere (center, radius) of the model, set by `fit`; keeps the
    /// far plane behind the whole model when zoomed in close.
    pub scene: Option<([f64; 3], f64)>,
    /// Parallel projection: the view is as tall as perspective shows at the
    /// target's depth, so switching keeps the size of what is there.
    pub parallel: bool,
}

impl Default for Orbit {
    fn default() -> Self {
        Orbit {
            target: [0.0; 3],
            distance: 50.0,
            yaw: -2.2,
            pitch: 0.6,
            scene: None,
            parallel: false,
        }
    }
}

/// Straight down or up. The screen's axes come from the yaw, so nothing flips
/// there.
const PITCH_LIMIT: f64 = std::f64::consts::FRAC_PI_2;
const RAD_PER_PX: f64 = 0.008;

impl Orbit {
    /// Unit vector from the target towards the eye.
    fn back(&self) -> [f64; 3] {
        let (sp, cp) = self.pitch.sin_cos();
        let (sy, cy) = self.yaw.sin_cos();
        [cp * cy, cp * sy, sp]
    }

    /// The screen's right and up, unit, also when looking straight down or up.
    fn screen(&self) -> ([f64; 3], [f64; 3]) {
        let (sy, cy) = self.yaw.sin_cos();
        let right = [-sy, cy, 0.0];
        let b = self.back();
        // up = back × right, perpendicular to both.
        let up = [
            b[1] * right[2] - b[2] * right[1],
            b[2] * right[0] - b[0] * right[2],
            b[0] * right[1] - b[1] * right[0],
        ];
        (right, up)
    }

    /// How far behind the target, along the view, parallel rays start: behind the
    /// whole model, and behind what is drawn around the target beyond it.
    // ponytail: ten view distances past the model; the empty ground farther than
    // that (a view under about 3° from it) cannot be clicked.
    fn depth_back(&self) -> f64 {
        let reach = self.scene.map_or(0.0, |(c, r)| {
            (0..3)
                .map(|k| (self.target[k] - c[k]).powi(2))
                .sum::<f64>()
                .sqrt()
                + r
        });
        reach + 10.0 * self.distance
    }

    pub fn eye(&self) -> [f64; 3] {
        let b = self.back();
        std::array::from_fn(|k| self.target[k] + self.distance * b[k])
    }

    /// Drag by (dx, dy) pixels rotates around the target.
    pub fn orbit(&mut self, dx: f32, dy: f32) {
        self.yaw -= dx as f64 * RAD_PER_PX;
        self.pitch = (self.pitch + dy as f64 * RAD_PER_PX).clamp(-PITCH_LIMIT, PITCH_LIMIT);
    }

    /// Drag by (dx, dy) pixels moves the target in the view plane so the point
    /// under the cursor follows it at the target's depth.
    pub fn pan(&mut self, dx: f32, dy: f32, viewport_height_px: f32) {
        let m_per_px =
            2.0 * self.distance * (FOVY as f64 / 2.0).tan() / viewport_height_px.max(1.0) as f64;
        let (right, up) = self.screen();
        for k in 0..3 {
            self.target[k] += (-right[k] * dx as f64 + up[k] * dy as f64) * m_per_px;
        }
    }

    /// Positive `steps` (scroll up) moves closer.
    pub fn zoom(&mut self, steps: f32) {
        self.distance = (self.distance * 0.9f64.powf(steps as f64)).clamp(0.1, 1e6);
    }

    /// Zoom by `steps` toward the point seen at view depth `depth` on a ray from
    /// [`Orbit::ray`] (the forward part of its direction is 1): that point keeps
    /// its pixel. Without a `depth`, the point on the view plane through the target.
    /// The target moves to that point's depth, so `distance` stays the distance to
    /// what is under the cursor. At a limit the eye does not move.
    pub fn zoom_toward(
        &mut self,
        steps: f32,
        (origin, dir): ([f64; 3], [f64; 3]),
        depth: Option<f64>,
    ) {
        if self.parallel {
            // The ray's place in the view plane, from the target; it shrinks or
            // grows with the view. Moving along the view changes nothing on
            // screen, and puts the orbit's centre at what is under the cursor.
            let back = self.depth_back();
            let aside: [f64; 3] =
                std::array::from_fn(|k| origin[k] - self.target[k] + dir[k] * back);
            let ahead = depth.map_or(0.0, |d| d - back);
            let from = self.distance;
            self.zoom(steps);
            if self.distance == from {
                return;
            }
            let k = self.distance / from;
            for i in 0..3 {
                self.target[i] += aside[i] * (1.0 - k) + dir[i] * ahead;
            }
            return;
        }
        let eye = self.eye();
        let from = depth.unwrap_or(self.distance).clamp(0.1, 1e6);
        self.distance = from;
        self.zoom(steps);
        let (b, to) = (self.back(), self.distance);
        self.target = std::array::from_fn(|k| eye[k] + dir[k] * (from - to) - b[k] * to);
    }

    /// Keeps the far plane behind the box `lo..hi`, the whole model.
    pub fn cover(&mut self, lo: [f64; 3], hi: [f64; 3]) {
        let center = std::array::from_fn(|k| (lo[k] + hi[k]) / 2.0);
        let r = (0..3).map(|k| (hi[k] - lo[k]).powi(2)).sum::<f64>().sqrt() / 2.0;
        self.scene = Some((center, r));
    }

    /// Zoom extents: the bounding sphere of `lo..hi` fits the narrower of the
    /// vertical and horizontal fields of view.
    pub fn fit(&mut self, lo: [f64; 3], hi: [f64; 3], aspect: f32) {
        self.cover(lo, hi);
        let (center, r) = self.scene.unwrap_or_default();
        self.target = center;
        let half = ((FOVY as f64 / 2.0).tan() * (aspect as f64).min(1.0)).atan();
        self.distance = (r.max(1.0) / half.sin() * 1.1).clamp(0.1, 1e6);
    }

    /// The ray through a viewport point: `(x, y)` in `w` x `h` units, origin
    /// top-left. Same basis as `Camera::view_proj_at_eye`. Returns where it
    /// starts and its direction, whose forward part is 1: the eye and through
    /// the point, or in parallel a point behind the whole model and straight
    /// ahead.
    pub fn ray(&self, x: f32, y: f32, w: f32, h: f32) -> ([f64; 3], [f64; 3]) {
        let (w, h) = (w.max(1.0) as f64, h.max(1.0) as f64);
        let b = self.back();
        let f = b.map(|v| -v);
        let (right, up) = self.screen();
        let t = (FOVY as f64 / 2.0).tan();
        let sx = (2.0 * x as f64 / w - 1.0) * t * w / h;
        let sy = (1.0 - 2.0 * y as f64 / h) * t;
        if self.parallel {
            let (d, back) = (self.distance, self.depth_back());
            let origin = std::array::from_fn(|k| {
                self.target[k] + b[k] * back + (right[k] * sx + up[k] * sy) * d
            });
            return (origin, f);
        }
        (
            self.eye(),
            std::array::from_fn(|k| f[k] + right[k] * sx + up[k] * sy),
        )
    }

    /// What the eye sees through the box with corners `a` and `b` of a viewport
    /// of `size`: its four sides and the plane of the eye, normals inward. In
    /// parallel that plane is behind the whole model, so it cuts nothing off. A box
    /// without width or height gives no volume: do not ask for one.
    pub fn box_volume(&self, a: egui::Pos2, b: egui::Pos2, size: egui::Vec2) -> [HalfSpace; 5] {
        let toward = |x, y| {
            let (o, d) = self.ray(x, y, size.x, size.y);
            (Point3::new(o[0], o[1], o[2]), Vec3::new(d[0], d[1], d[2]))
        };
        let (lo, hi) = (a.min(b), a.max(b));
        // Clockwise on screen, so that each cross product points inward.
        let corners = [
            toward(lo.x, lo.y),
            toward(hi.x, lo.y),
            toward(hi.x, hi.y),
            toward(lo.x, hi.y),
        ];
        // The plane of one corner ray and a point on the next: from one eye this
        // is the cross of the two directions, in parallel of the way between.
        let side = |i: usize| {
            let ((o, d), (p, e)) = (corners[i], corners[(i + 1) % 4]);
            (o, d.cross(p - o + e))
        };
        let ahead = toward(size.x / 2.0, size.y / 2.0);
        [side(0), side(1), side(2), side(3), ahead]
    }

    /// Meters per viewport unit at distance `d` from the eye, for a viewport
    /// `h` units tall. In parallel it is the same at any distance.
    pub fn m_per_unit(&self, d: f64, h: f32) -> f64 {
        let d = if self.parallel { self.distance } else { d };
        2.0 * d * (FOVY as f64 / 2.0).tan() / h.max(1.0) as f64
    }

    pub fn camera(&self, aspect: f32) -> Camera {
        let eye = self.eye();
        let (near, far, projection) = if self.parallel {
            // The eye stays by the target, for the precision of what is drawn
            // relative to it; the near plane is behind the eye.
            let back = self.depth_back();
            let height = 2.0 * self.distance * (FOVY as f64 / 2.0).tan();
            (
                self.distance - back,
                self.distance + back,
                Projection::Parallel {
                    height: height as f32,
                },
            )
        } else {
            // ponytail: plain Depth32Float; far/near can reach 1e5 when zoomed in
            // on a big tile. Switch to reversed-Z if distant faces z-fight.
            let far = self.scene.map_or(0.0, |(c, r)| {
                (0..3).map(|k| (eye[k] - c[k]).powi(2)).sum::<f64>().sqrt() + r
            });
            (
                self.distance * 0.01,
                (self.distance * 100.0).max(far),
                Projection::Perspective { fovy: FOVY },
            )
        };
        Camera {
            eye,
            target: self.target,
            up: self.screen().1,
            projection,
            aspect,
            near: near as f32,
            far: far as f32,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inference::{PickRay, SnapQuery, SnapWeights};
    use kernel::Plane;
    use wangungis_scene::ProjectOrigin;
    use wangungis_scene::project::Project;
    use wangungis_tools::Scene;

    /// Each view looks from where its name says, at the target.
    #[test]
    fn standard_views_look_from_their_side() {
        let eye = |name: &str| {
            let (_, yaw, pitch) = VIEWS.iter().copied().find(|v| v.0 == name).unwrap();
            let o = Orbit {
                target: [0.0; 3],
                distance: 10.0,
                yaw,
                pitch,
                scene: None,
                parallel: false,
            };
            o.eye()
        };
        assert!(eye("view.top")[2] > 9.9, "{:?}", eye("view.top"));
        assert!(eye("view.front")[1] < -9.9, "{:?}", eye("view.front"));
        assert!(eye("view.back")[1] > 9.9, "{:?}", eye("view.back"));
        assert!(eye("view.left")[0] < -9.9, "{:?}", eye("view.left"));
        assert!(eye("view.right")[0] > 9.9, "{:?}", eye("view.right"));
        let iso = eye("view.iso");
        assert!(iso[0] < -5.0 && iso[1] < -5.0 && iso[2] > 5.0, "{iso:?}");
    }

    fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
        (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f64>().sqrt()
    }

    /// World point to normalized device coordinates (x right, y up, z depth).
    fn ndc(cam: &Camera, p: [f64; 3]) -> [f64; 3] {
        let m = cam.view_proj_at_eye();
        let v = [p[0] - cam.eye[0], p[1] - cam.eye[1], p[2] - cam.eye[2], 1.0];
        let c: [f64; 4] = std::array::from_fn(|r| (0..4).map(|k| m[k][r] as f64 * v[k]).sum());
        [c[0] / c[3], c[1] / c[3], c[2] / c[3]]
    }

    /// A point on the ray projects back to the pixel it came from, at any view
    /// and far from the origin.
    #[test]
    fn ray_goes_through_its_pixel() {
        for parallel in [false, true] {
            let (w, h) = (800.0f32, 600.0f32);
            for (yaw, pitch) in [(-2.2, 0.6), (0.7, PITCH_LIMIT), (2.0, -1.0), (0.0, 0.0)] {
                let o = Orbit {
                    target: [430_000.0, 9_150_000.0, 5.0],
                    distance: 80.0,
                    yaw,
                    pitch,
                    scene: None,
                    parallel,
                };
                for (x, y) in [
                    (400.0f32, 300.0f32),
                    (0.0, 0.0),
                    (790.0, 20.0),
                    (123.0, 555.0),
                ] {
                    let (eye, dir) = o.ray(x, y, w, h);
                    assert_eq!(eye == o.eye(), !parallel);
                    let p: [f64; 3] = std::array::from_fn(|k| eye[k] + dir[k] * 50.0);
                    let c = ndc(&o.camera(w / h), p);
                    let (sx, sy) = ((c[0] + 1.0) / 2.0 * w as f64, (1.0 - c[1]) / 2.0 * h as f64);
                    assert!(
                        (sx - x as f64).abs() < 1e-3 && (sy - y as f64).abs() < 1e-3,
                        "yaw {yaw} pitch {pitch}: ({x}, {y}) came back as ({sx}, {sy})"
                    );
                }
            }
        }
    }

    /// What a ray through the box meets is inside; what the eye sees outside it,
    /// and what is behind the eye, is not. Any view, either corner order.
    #[test]
    fn box_volume_holds_the_rays_inside_it() {
        for parallel in [false, true] {
            let size = egui::vec2(800.0, 600.0);
            let (lo, hi) = (egui::pos2(100.0, 150.0), egui::pos2(500.0, 400.0));
            for (yaw, pitch) in [(-2.2, 0.6), (0.7, PITCH_LIMIT), (2.0, -1.0), (0.0, 0.0)] {
                let o = Orbit {
                    target: [430.0, 915.0, 5.0],
                    distance: 80.0,
                    yaw,
                    pitch,
                    scene: None,
                    parallel,
                };
                let volume = o.box_volume(lo, hi, size);
                // The fifth is the plane the rays start from: ahead of it in, behind it out.
                let (eye, ahead) = o.ray(400.0, 300.0, size.x, size.y);
                for (d, inside) in [(10.0, true), (-10.0, false)] {
                    let p = Point3::new(
                        eye[0] + ahead[0] * d,
                        eye[1] + ahead[1] * d,
                        eye[2] + ahead[2] * d,
                    );
                    let (q, n) = volume[4];
                    assert_eq!((p - q).dot(n) > 0.0, inside, "{yaw} {pitch}: {d}");
                }
                let (other_lo, other_hi) = (egui::pos2(lo.x, hi.y), egui::pos2(hi.x, lo.y));
                for (a, b) in [(hi, lo), (other_lo, other_hi), (other_hi, other_lo)] {
                    assert_eq!(o.box_volume(a, b, size), volume, "{a} {b}");
                }
                let holds = |p: Point3| volume.iter().all(|(q, n)| (p - *q).dot(*n) >= 0.0);
                let at = |x: f32, y: f32, d: f64| {
                    let (e, dir) = o.ray(x, y, size.x, size.y);
                    Point3::new(e[0] + dir[0] * d, e[1] + dir[1] * d, e[2] + dir[2] * d)
                };
                for d in [0.5, 80.0, 5000.0] {
                    for (x, y) in [
                        (101.0, 151.0),
                        (499.0, 399.0),
                        (300.0, 275.0),
                        (101.0, 399.0),
                    ] {
                        assert!(holds(at(x, y, d)), "{yaw} {pitch}: in ({x}, {y}) at {d}");
                        assert!(!holds(at(x, y, -d)), "{yaw} {pitch}: behind ({x}, {y})");
                    }
                    for (x, y) in [
                        (99.0, 275.0),
                        (501.0, 275.0),
                        (300.0, 149.0),
                        (300.0, 401.0),
                    ] {
                        assert!(!holds(at(x, y, d)), "{yaw} {pitch}: out ({x}, {y}) at {d}");
                    }
                }
            }
        }
    }

    #[test]
    fn eye_sits_at_distance_from_target() {
        let o = Orbit {
            target: [430_000.0, 9_150_000.0, 10.0],
            distance: 37.5,
            yaw: 1.0,
            pitch: 0.3,
            scene: None,
            parallel: false,
        };
        assert!((dist(o.eye(), o.target) - 37.5).abs() < 1e-6);
        // Positive pitch looks down on the target; the target is centered.
        assert!(o.eye()[2] > o.target[2]);
        let c = ndc(&o.camera(1.5), o.target);
        assert!(c[0].abs() < 1e-6 && c[1].abs() < 1e-6, "{c:?}");
    }

    #[test]
    fn orbit_turns_yaw_and_clamps_pitch() {
        let mut o = Orbit::default();
        let yaw0 = o.yaw;
        o.orbit(10.0, 10_000.0);
        assert!(o.yaw != yaw0);
        assert_eq!(o.pitch, PITCH_LIMIT);
        o.orbit(0.0, -100_000.0);
        assert_eq!(o.pitch, -PITCH_LIMIT);
        assert!((dist(o.eye(), o.target) - o.distance).abs() < 1e-9);
    }

    /// The point under the cursor follows the drag on screen, including at the
    /// pitch limit (top-down view).
    #[test]
    fn pan_follows_the_cursor() {
        for parallel in [false, true] {
            let (w, h) = (800.0f32, 600.0f32);
            for (yaw, pitch) in [
                (-2.2, 0.6),
                (0.7, PITCH_LIMIT),
                (2.0, -PITCH_LIMIT),
                (0.0, 0.0),
            ] {
                let mut o = Orbit {
                    target: [430_000.0, 9_150_000.0, 5.0],
                    distance: 80.0,
                    yaw,
                    pitch,
                    scene: None,
                    parallel,
                };
                let p = o.target;
                o.pan(40.0, -25.0, h);
                let c = ndc(&o.camera(w / h), p);
                // Screen pixels: +x right, +y down; NDC y is up.
                let (sx, sy) = (c[0] * w as f64 / 2.0, -c[1] * h as f64 / 2.0);
                assert!(
                    (sx - 40.0).abs() < 1e-3 && (sy + 25.0).abs() < 1e-3,
                    "yaw {yaw} pitch {pitch}: moved ({sx}, {sy})"
                );
            }
        }
    }

    #[test]
    fn zoom_is_bounded_both_ways() {
        let mut o = Orbit::default();
        o.zoom(1.0);
        assert!(o.distance < 50.0);
        o.zoom(-1.0);
        assert!((o.distance - 50.0).abs() < 1e-9);
        o.zoom(10_000.0);
        assert_eq!(o.distance, 0.1);
        o.zoom(-10_000.0);
        assert_eq!(o.distance, 1e6);
    }

    /// Uniform in `lo..hi`, from a fixed sequence.
    fn random(seed: &mut u64, lo: f64, hi: f64) -> f64 {
        *seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        lo + (hi - lo) * (*seed >> 11) as f64 / (1u64 << 53) as f64
    }

    #[test]
    fn zoom_toward_keeps_the_point_under_the_cursor() {
        let (w, h) = (800.0f32, 600.0f32);
        let seed = &mut 7u64;
        for _ in 0..2000 {
            let mut o = Orbit {
                target: std::array::from_fn(|_| random(seed, -700.0, 700.0)),
                distance: random(seed, 0.5, 3000.0),
                yaw: random(seed, -3.2, 3.2),
                pitch: random(seed, -PITCH_LIMIT, PITCH_LIMIT),
                scene: None,
                parallel: false,
            };
            let (x, y) = (random(seed, 0.0, 800.0), random(seed, 0.0, 600.0));
            let (eye, dir) = o.ray(x as f32, y as f32, w, h);
            let depth = random(seed, 0.5, 3000.0);
            let p: [f64; 3] = std::array::from_fn(|k| eye[k] + dir[k] * depth);
            let steps = random(seed, -8.0, 8.0) as f32;
            o.zoom_toward(steps, (eye, dir), Some(depth));
            let c = ndc(&o.camera(w / h), p);
            let (sx, sy) = ((c[0] + 1.0) / 2.0 * w as f64, (1.0 - c[1]) / 2.0 * h as f64);
            assert!(
                (sx - x).abs() < 0.05 && (sy - y).abs() < 0.05,
                "({x}, {y}) went to ({sx}, {sy}), {o:?}"
            );
            // The distance is the depth of that point, scaled like the way to it.
            let want = depth * 0.9f64.powf(steps as f64);
            assert!((o.distance - want.clamp(0.1, 1e6)).abs() < 1e-6 * want);
        }
    }

    #[test]
    fn zoom_toward_does_not_drift_at_a_limit() {
        for (limit, steps) in [(0.1, 3.0), (1e6, -3.0)] {
            let mut o = Orbit::default();
            let (eye, dir) = o.ray(700.0, 100.0, 800.0, 600.0);
            for _ in 0..50 {
                o.zoom_toward(steps, (eye, dir), Some(limit));
            }
            assert_eq!(o.distance, limit);
            assert!(dist(o.eye(), eye) < 1e-6, "{limit}: {:?}", o.eye());
        }
    }

    #[test]
    fn a_parallel_view_stays_at_a_zoom_limit() {
        for (limit, steps) in [(0.1, 3.0), (1e6, -3.0)] {
            let mut o = Orbit {
                parallel: true,
                distance: limit,
                ..Orbit::default()
            };
            let before = o;
            let ray = o.ray(700.0, 100.0, 800.0, 600.0);
            o.zoom_toward(steps, ray, Some(50.0));
            assert_eq!((o.distance, o.target), (before.distance, before.target));
        }
    }

    /// The thing under the cursor is reached, not the depth of the old target.
    #[test]
    fn zoom_toward_reaches_a_point_far_off_centre() {
        let (w, h) = (800.0f32, 600.0f32);
        let mut o = Orbit {
            distance: 1500.0,
            yaw: -std::f64::consts::FRAC_PI_2,
            pitch: 0.6,
            ..Orbit::default()
        };
        let p = [500.0, 100.0, 3.0];
        // Start somewhere close to another thing: the old distance is small.
        o.distance = 20.0;
        o.target = [0.0, -100.0, 0.0];
        let back = o.back();
        for _ in 0..200 {
            let eye = o.eye();
            let v: [f64; 3] = std::array::from_fn(|k| p[k] - eye[k]);
            let depth = -(0..3).map(|k| v[k] * back[k]).sum::<f64>();
            let dir = v.map(|x| x / depth);
            o.zoom_toward(1.0, (eye, dir), Some(depth));
        }
        assert!(dist(o.eye(), p) < 1.0, "{}", dist(o.eye(), p));
        assert!(o.camera(w / h).near < 0.01);
    }

    /// All 8 box corners land inside the clip volume, portrait and landscape,
    /// and stay inside the far plane after zooming in on a corner.
    #[test]
    fn fit_shows_every_corner() {
        let (lo, hi) = ([-200.0, 10.0, 0.0], [300.0, 90.0, 45.0]);
        let corners = (0..8).map(|i| {
            std::array::from_fn::<f64, 3, _>(|k| if i >> k & 1 == 0 { lo[k] } else { hi[k] })
        });
        for aspect in [0.4f32, 1.0, 2.5] {
            let mut o = Orbit::default();
            o.fit(lo, hi, aspect);
            assert_eq!(o.target, [50.0, 50.0, 22.5]);
            let cam = o.camera(aspect);
            for p in corners.clone() {
                let c = ndc(&cam, p);
                assert!(
                    c[0].abs() <= 1.0 && c[1].abs() <= 1.0 && (0.0..=1.0).contains(&c[2]),
                    "aspect {aspect}: corner {p:?} at {c:?}"
                );
            }
            // Zoomed in close on one end, the far end is still before the far plane.
            o.target = lo;
            o.distance = 0.5;
            let cam = o.camera(aspect);
            for p in corners.clone() {
                assert!((dist(cam.eye, p) as f32) < cam.far, "far plane clips {p:?}");
            }
        }
    }

    /// Where `p` shows on a `w` x `h` viewport.
    fn screen(o: &Orbit, p: [f64; 3], (w, h): (f32, f32)) -> (f64, f64) {
        let c = ndc(&o.camera(w / h), p);
        ((c[0] + 1.0) / 2.0 * w as f64, (1.0 - c[1]) / 2.0 * h as f64)
    }

    /// Switching projections keeps what is at the target's depth where it is.
    #[test]
    fn switching_projection_keeps_the_size_at_the_target() {
        let seed = &mut 3u64;
        for _ in 0..200 {
            let mut o = Orbit {
                target: std::array::from_fn(|_| random(seed, -700.0, 700.0)),
                distance: random(seed, 0.5, 3000.0),
                yaw: random(seed, -3.2, 3.2),
                pitch: random(seed, -PITCH_LIMIT, PITCH_LIMIT),
                ..Orbit::default()
            };
            let (right, up) = o.screen();
            let (a, b) = (random(seed, -0.5, 0.5), random(seed, -0.3, 0.3));
            let p = std::array::from_fn(|k| o.target[k] + (right[k] * a + up[k] * b) * o.distance);
            let size = (800.0, 600.0);
            let before = screen(&o, p, size);
            o.parallel = true;
            let after = screen(&o, p, size);
            assert!(
                (before.0 - after.0).hypot(before.1 - after.1) < 0.05,
                "{before:?} {after:?} {o:?}"
            );
        }
    }

    #[test]
    fn parallel_zoom_toward_keeps_the_point_under_the_cursor() {
        let (w, h) = (800.0f32, 600.0f32);
        let seed = &mut 11u64;
        for _ in 0..500 {
            let mut o = Orbit {
                target: std::array::from_fn(|_| random(seed, -700.0, 700.0)),
                distance: random(seed, 0.5, 3000.0),
                yaw: random(seed, -3.2, 3.2),
                pitch: random(seed, -PITCH_LIMIT, PITCH_LIMIT),
                parallel: true,
                ..Orbit::default()
            };
            let (x, y) = (random(seed, 0.0, 800.0), random(seed, 0.0, 600.0));
            let ray = o.ray(x as f32, y as f32, w, h);
            let depth = o.depth_back() + random(seed, -100.0, 100.0);
            let p: [f64; 3] = std::array::from_fn(|k| ray.0[k] + ray.1[k] * depth);
            let (steps, from) = (random(seed, -8.0, 8.0) as f32, o.distance);
            o.zoom_toward(steps, ray, Some(depth));
            let (sx, sy) = screen(&o, p, (w, h));
            assert!(
                (sx - x).abs() < 0.05 && (sy - y).abs() < 0.05,
                "({x}, {y}) went to ({sx}, {sy}), {o:?}"
            );
            let want = (from * 0.9f64.powf(steps as f64)).clamp(0.1, 1e6);
            assert!((o.distance - want).abs() < 1e-9 * want);
        }
    }

    /// At the pole the matrix stays finite, and a pixel's drag past it moves the
    /// picture by a little, not a turn.
    #[test]
    fn nothing_jumps_looking_straight_down_or_up() {
        let size = (800.0, 600.0);
        for parallel in [false, true] {
            for (pitch, dy) in [(PITCH_LIMIT, -1.0), (-PITCH_LIMIT, 1.0)] {
                for yaw in [-2.2, 0.0, 1.0, std::f64::consts::PI] {
                    let mut o = Orbit {
                        target: [430.0, 915.0, 5.0],
                        yaw,
                        pitch,
                        parallel,
                        ..Orbit::default()
                    };
                    let points = [[440.0, 915.0, 5.0], [430.0, 925.0, 8.0]];
                    let before = points.map(|p| screen(&o, p, size));
                    assert!(
                        o.camera(1.5)
                            .view_proj_at_eye()
                            .iter()
                            .flatten()
                            .all(|v| v.is_finite())
                    );
                    o.orbit(0.0, dy);
                    assert!(o.pitch.abs() < PITCH_LIMIT);
                    for (p, a) in points.into_iter().zip(before) {
                        let b = screen(&o, p, size);
                        assert!(
                            (a.0 - b.0).hypot(a.1 - b.1) < 10.0,
                            "{yaw} {pitch}: {a:?} to {b:?}"
                        );
                    }
                }
            }
        }
    }

    /// The Top view is straight down, north up.
    #[test]
    fn top_view_is_perpendicular_with_north_up() {
        let (_, yaw, pitch) = VIEWS[0];
        for parallel in [false, true] {
            let o = Orbit {
                yaw,
                pitch,
                parallel,
                ..Orbit::default()
            };
            let (x0, y0) = screen(&o, [0.0; 3], (800.0, 600.0));
            let north = screen(&o, [0.0, 5.0, 0.0], (800.0, 600.0));
            assert!(
                (north.0 - x0).abs() < 1e-3 && north.1 < y0 - 10.0,
                "{north:?}"
            );
            let dir = o.ray(400.0, 300.0, 800.0, 600.0).1;
            assert!(dir[0].abs() < 1e-15 && dir[1].abs() < 1e-15 && dir[2] == -1.0);
        }
    }

    /// With no model at all, both projections stay usable.
    #[test]
    fn an_empty_project_has_a_valid_view() {
        for pitch in [0.6, PITCH_LIMIT] {
            for distance in [0.1, 50.0, 1e6] {
                let o = Orbit {
                    pitch,
                    distance,
                    parallel: true,
                    ..Orbit::default()
                };
                let cam = o.camera(1.5);
                assert!(cam.far > cam.near);
                assert!(
                    cam.view_proj_at_eye()
                        .iter()
                        .flatten()
                        .all(|v| v.is_finite())
                );
                // The ground under the cursor is ahead of where the ray starts.
                let (eye, dir) = o.ray(400.0, 300.0, 800.0, 600.0);
                assert!(-eye[2] / dir[2] > 0.0);
            }
        }
    }

    /// A visible corner, put on screen and snapped to from there, is that corner,
    /// in both projections, far from the world's zero and across a tile edge.
    #[test]
    fn a_corner_snaps_back_from_its_pixel() {
        let origin = ProjectOrigin {
            epsg: 32749,
            origin: [430_000.0, 9_140_000.0, 0.0],
        };
        let ground = Plane::from_point_normal(Point3::ORIGIN, Vec3::new(0.0, 0.0, 1.0)).unwrap();
        let mut scene = Scene::new(Project::new(Some(origin)).unwrap());
        let mut corners = Vec::new();
        // Each side of the tile edge at x = 500.
        for x in [494.0, 501.0] {
            let p = |a: f64, b: f64| Point3::new(x + a, 200.0 + b, 0.0);
            let r = [p(0.0, 0.0), p(4.0, 0.0), p(4.0, 3.0), p(0.0, 3.0)];
            let sides: Vec<_> = (0..4).map(|k| (r[k], r[(k + 1) % 4])).collect();
            let drawn = scene.draw(None, ground, &sides).unwrap();
            let (tile, sketch) = (drawn.tile, drawn.sketch.unwrap());
            let region = scene.project().tiles[&tile]
                .extrudable_regions(sketch)
                .unwrap()[0];
            scene.extrude(tile, sketch, region, 3.0).unwrap();
            for c in r {
                corners.push((Point3::new(c.x, c.y, 0.0), false));
                corners.push((Point3::new(c.x, c.y, 3.0), true));
            }
        }
        assert_eq!(scene.project().tiles.len(), 2);
        let (w, h) = (1280.0f32, 800.0f32);
        let seed = &mut 5u64;
        let mut tried = [0; 2];
        for _ in 0..600 {
            let parallel = random(seed, 0.0, 1.0) < 0.5;
            let o = Orbit {
                target: [random(seed, 497.0, 503.0), random(seed, 199.0, 204.0), 1.0],
                distance: random(seed, 12.0, 60.0),
                yaw: random(seed, -3.2, 3.2),
                // Steep enough that no box hides the other's roof.
                pitch: random(seed, 0.8, PITCH_LIMIT),
                parallel,
                ..Orbit::default()
            };
            let px = |p: Point3| screen(&o, [p.x, p.y, p.z], (w, h));
            // A roof corner: nothing is over it.
            let (corner, top) = corners[random(seed, 0.0, 16.0) as usize % 16];
            let (x, y) = px(corner);
            let alone = corners.iter().all(|&(c, _)| {
                let (cx, cy) = px(c);
                c == corner || (cx - x).hypot(cy - y) > 9.0
            });
            if !top || !alone || !(0.0..w as f64).contains(&x) || !(0.0..h as f64).contains(&y) {
                continue;
            }
            let (eye, dir) = o.ray(x as f32, y as f32, w, h);
            let reach = crate::aperture(&o, h);
            let hit = scene.snap(&SnapQuery {
                ray: PickRay {
                    origin: Point3::new(eye[0], eye[1], eye[2]),
                    direction: Vec3::new(dir[0], dir[1], dir[2]),
                },
                anchor: None,
                lock: None,
                aperture: reach.size,
                aperture_mode: reach.mode,
                constraint_plane: None,
                weights: SnapWeights::default(),
                soft_axis_aperture_scale: None,
                off_plane_points: false,
                see_through_points: false,
            });
            let hit = hit.unwrap_or_else(|| panic!("nothing at {corner:?}, {o:?}"));
            assert!(
                (hit.snap.position - corner).length() <= 1e-9,
                "{:?} for {corner:?}, {o:?}",
                hit.snap.position
            );
            tried[usize::from(parallel)] += 1;
        }
        assert!(tried.iter().all(|&n| n > 50), "{tried:?}");
    }
}
