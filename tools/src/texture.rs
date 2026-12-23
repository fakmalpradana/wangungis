//! Textures (#50): a material with an image, and where the image sits on a face.
//!
//! Hew maps a face by a [`UvFrame`]: `uv = (s·p + u0, t·p + v0)`, `v` growing
//! down the image. A face without one gets Hew's planar default, which lays
//! pictures sideways on walls, so painting sets an upright frame instead.

use inference::{ElementRef, SnapSource};
use kernel::{Document, FaceId, ObjectId, Rgba8, Texture, UvFrame, Vec3};
use wangungis_scene::texture::{TextureError, probe};

use crate::tool::MIN_LEN;
use crate::{EditError, KERNEL_FRAME_BOUND_M, Paint, Scene, Surface, TileKey, kernel_err};

/// Where the image sits on a face, against the upright position: its top left
/// corner moved `shift` metres right and down, then turned (degrees, clockwise
/// seen from outside) and enlarged about that corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TexturePosition {
    pub shift: [f64; 2],
    pub rotation_deg: f64,
    pub scale: f64,
}

/// Whether one side of an image tile may be `m` metres.
pub(crate) fn fits(m: f64) -> bool {
    (MIN_LEN..=KERNEL_FRAME_BOUND_M).contains(&m)
}

impl Paint {
    /// Paint with a PNG or JPEG image, one copy of it `world_size` metres
    /// (width, height). The image is decoded once here, to refuse a bad one.
    pub fn texture(name: &str, image: Vec<u8>, world_size: [f64; 2]) -> Result<Paint, EditError> {
        let refuse = |e| {
            EditError::Refused(match e {
                TextureError::Format => "error.texture_format",
                TextureError::FileTooBig => "error.texture_file_too_big",
                TextureError::TooBig => "error.texture_too_big",
                TextureError::Broken => "error.texture_broken",
            })
        };
        if !world_size.into_iter().all(fits) {
            return Err(EditError::Refused("error.texture_size"));
        }
        let (format, ..) = probe(&image).map_err(refuse)?;
        wangungis_scene::texture::decode(&image).map_err(refuse)?;
        // A file name must not turn the face into a window or a door.
        let name = match Surface::from_label(name) {
            Some(_) => "texture",
            None => name,
        };
        Ok(Paint {
            name: name.to_owned(),
            // White: the color tints the image.
            color: Rgba8::rgb(255, 255, 255),
            texture: Some(Texture {
                image,
                format,
                world_size,
            }),
        })
    }
}

/// Unit vectors right and down of a face seen from outside, upright on walls
/// and slopes; on a level face right is +X.
fn upright_axes(normal: Vec3) -> (Vec3, Vec3) {
    let level = Vec3::new(0.0, 0.0, 1.0).cross(normal);
    let right = if level.length() > kernel::tol::NORMAL_DIRECTION {
        level * (1.0 / level.length())
    } else {
        Vec3::new(1.0, 0.0, 0.0)
    };
    (right, right.cross(normal))
}

fn frame_at(normal: Vec3, size: [f64; 2], at: TexturePosition) -> UvFrame {
    let (right, down) = upright_axes(normal);
    let (sin, cos) = at.rotation_deg.to_radians().sin_cos();
    let (w, h) = (at.scale * size[0], at.scale * size[1]);
    let [dx, dy] = at.shift;
    UvFrame::new(
        (right * cos + down * sin) * (1.0 / w),
        (down * cos - right * sin) * (1.0 / h),
        -(dx * cos + dy * sin) / w,
        (dx * sin - dy * cos) / h,
    )
}

// ponytail: a skewed or mirrored frame (an imported one) reads as the nearest
// plain position, and setting it makes it plain.
fn position_in(normal: Vec3, size: [f64; 2], frame: UvFrame) -> TexturePosition {
    let (right, down) = upright_axes(normal);
    let (sin, cos) = frame.s.dot(down).atan2(frame.s.dot(right)).sin_cos();
    let scale = 1.0 / (size[0] * frame.s.length());
    let a = -frame.u0 * scale * size[0];
    let b = -frame.v0 * scale * size[1];
    TexturePosition {
        shift: [a * cos - b * sin, a * sin + b * cos],
        rotation_deg: sin.atan2(cos).to_degrees(),
        scale,
    }
}

/// The frame a face without its own gets from Hew.
fn planar(normal: Vec3, size: [f64; 2]) -> UvFrame {
    let (u, v) = tessellate::plane_basis(normal);
    UvFrame::new(u * (1.0 / size[0]), v * (1.0 / size[1]), 0.0, 0.0)
}

/// Puts `material` on a face that has just been made: a textured one with
/// `frame`, or upright.
pub(crate) fn paint_new(
    doc: &mut Document,
    object: ObjectId,
    face: FaceId,
    material: kernel::MaterialId,
    frame: Option<UvFrame>,
) -> Result<(), kernel::DocumentError> {
    doc.paint_face(object, face, Some(material))?;
    // A damaged file may hold any size: Hew's own mapping then stays.
    let Some(size) = world_size(doc, Some(material)).filter(|s| s.iter().copied().all(fits)) else {
        return Ok(());
    };
    let Some(normal) = normal_of(doc, object, face) else {
        return Ok(());
    };
    let frame = frame.unwrap_or_else(|| upright(normal, size));
    doc.set_face_uv_frame(object, face, Some(frame))?;
    Ok(())
}

pub(crate) fn upright(normal: Vec3, size: [f64; 2]) -> UvFrame {
    let none = TexturePosition {
        shift: [0.0, 0.0],
        rotation_deg: 0.0,
        scale: 1.0,
    };
    frame_at(normal, size, none)
}

pub(crate) fn normal_of(doc: &Document, object: ObjectId, face: FaceId) -> Option<Vec3> {
    Some(doc.object(object)?.faces().get(face)?.plane.normal())
}

fn world_size(doc: &Document, material: Option<kernel::MaterialId>) -> Option<[f64; 2]> {
    Some(doc.material(material?)?.texture.as_ref()?.world_size)
}

impl Scene {
    /// A textured face: its document, normal, image tile size and frame.
    fn textured(
        &self,
        key: TileKey,
        source: SnapSource,
    ) -> Option<(FaceId, Vec3, [f64; 2], Option<UvFrame>)> {
        let ElementRef::Face(face) = source.element else {
            return None;
        };
        if source.instance.is_some() {
            return None;
        }
        let doc = self.project.tiles.get(&key)?;
        let object = doc.object(source.object)?;
        let f = object.faces().get(face)?;
        let size = world_size(doc, f.material.or(object.default_material()))?;
        // A damaged file may hold any numbers.
        let sound = size.into_iter().all(|m| m.is_finite() && m > 0.0);
        sound.then(|| (face, f.plane.normal(), size, f.uv_frame))
    }

    /// Where the image sits on a textured solid face; `None` for any other.
    pub fn texture_position(&self, key: TileKey, source: SnapSource) -> Option<TexturePosition> {
        let (_, normal, size, frame) = self.textured(key, source)?;
        let at = position_in(normal, size, frame.unwrap_or_else(|| planar(normal, size)));
        let [x, y] = at.shift;
        [x, y, at.rotation_deg, at.scale]
            .into_iter()
            .all(f64::is_finite)
            .then_some(at)
    }

    /// Moves, turns or resizes the image on a textured face. One undo step,
    /// none when it already sits there.
    pub fn set_texture_position(
        &mut self,
        key: TileKey,
        source: SnapSource,
        to: TexturePosition,
    ) -> Result<(), EditError> {
        self.check_source(key, source)?;
        self.check_tile(key)?;
        let (face, normal, size, held) = self
            .textured(key, source)
            .ok_or(EditError::Refused("error.texture_none"))?;
        let shift_ok = to
            .shift
            .into_iter()
            .all(|d| d.abs() <= KERNEL_FRAME_BOUND_M);
        if !(shift_ok
            && to.rotation_deg.is_finite()
            && size.into_iter().all(|m| fits(m * to.scale)))
        {
            return Err(EditError::Refused("error.texture_position"));
        }
        let frame = frame_at(normal, size, to);
        if self.texture_position(key, source) == Some(to) || held == Some(frame) {
            return Ok(());
        }
        let doc = self.project.tile_mut(key)?;
        doc.set_face_uv_frame(source.object, face, Some(frame))
            .map_err(kernel_err)?;
        self.record(key);
        Ok(())
    }
}
