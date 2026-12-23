//! Textures: picking an image for the Paint Bucket, and placing the image of
//! the face Select holds.

use std::io::Read;
use std::path::Path;

use eframe::egui;
use wangungis_i18n::{t, tf};
use wangungis_scene::KERNEL_FRAME_BOUND_M;
use wangungis_scene::texture::{MAX_BYTES, decode};
use wangungis_tools::tool::Target;
use wangungis_tools::{Paint, TexturePosition};

use super::App;

/// Longest side of the picture shown beside the button (pixels).
const THUMB_PX: u32 = 64;

#[derive(Default)]
pub(crate) struct Picker {
    /// Metres one copy of the next image covers: width, height.
    pub size: Option<[f64; 2]>,
    /// The picked image, small; uploaded to egui when first drawn.
    thumb: Option<(egui::ColorImage, Option<egui::TextureHandle>)>,
    /// A field of the position row being dragged: not yet an edit.
    held: Option<(Target, TexturePosition)>,
}

/// At most one byte more than the largest image, so that a huge file is
/// refused without being read whole.
fn read_image(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn thumbnail(bytes: &[u8]) -> Option<egui::ColorImage> {
    let full = decode(bytes).ok()?;
    let (w, h) = full.dimensions();
    let long = w.max(h);
    let fit = |v: u32| (u64::from(v) * u64::from(THUMB_PX) / u64::from(long)).max(1) as u32;
    let small = image::imageops::thumbnail(&full, fit(w), fit(h));
    let size = [small.width() as usize, small.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(
        size,
        small.as_raw(),
    ))
}

impl App {
    fn texture_size(&self) -> [f64; 2] {
        self.texture.size.unwrap_or([1.0, 1.0])
    }

    /// Takes the image at `path` on the Paint Bucket.
    pub(crate) fn import_texture(&mut self, path: &Path) {
        let bytes = match read_image(path) {
            Ok(bytes) => bytes,
            Err(e) => {
                self.error = Some(tf("error.texture_read", &[&e]));
                return;
            }
        };
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        match Paint::texture(&name, bytes, self.texture_size()) {
            Ok(paint) => {
                self.error = None;
                self.texture.thumb = paint
                    .texture
                    .as_ref()
                    .and_then(|x| thumbnail(&x.image))
                    .map(|small| (small, None));
                self.set_paint(Some(paint));
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    /// Sets how many metres the next image covers, and the held one.
    pub(crate) fn set_texture_size(&mut self, size: [f64; 2]) {
        // A typed "nan" gets past a DragValue's range.
        if !size
            .into_iter()
            .all(|m| m > 0.0 && m <= KERNEL_FRAME_BOUND_M)
        {
            return;
        }
        self.texture.size = Some(size);
        if let Some(mut paint) = self.paint.clone()
            && let Some(image) = &mut paint.texture
        {
            image.world_size = size;
            self.set_paint(Some(paint));
        }
    }

    /// The image part of the paint row.
    pub(crate) fn texture_picker(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        if ui.button(t("paint.texture")).clicked() {
            self.dialog = Some(super::Dialog::ImportTexture);
        }
        let mut size = self.texture_size();
        let before = size;
        for (value, key) in size
            .iter_mut()
            .zip(["paint.texture_width", "paint.texture_height"])
        {
            ui.label(t(key));
            ui.add(
                egui::DragValue::new(value)
                    .speed(0.01)
                    .range(0.001..=KERNEL_FRAME_BOUND_M)
                    .max_decimals(3)
                    .suffix(" m")
                    .update_while_editing(false),
            );
        }
        if size != before {
            self.set_texture_size(size);
        }
        if self.paint.as_ref().is_some_and(|p| p.texture.is_some())
            && let Some((small, handle)) = &mut self.texture.thumb
        {
            let handle = handle.get_or_insert_with(|| {
                ui.ctx()
                    .load_texture("paint-image", small.clone(), Default::default())
            });
            let size = handle.size_vec2();
            ui.image((handle.id(), size * (32.0 / size.max_elem())));
        }
    }

    /// The face Select holds and where its image sits, when it has one.
    pub(crate) fn placed(&self) -> Option<(Target, TexturePosition)> {
        let target = self.tool.selected()?;
        let Target::Solid { tile, source } = target else {
            return None;
        };
        Some((target, self.scene.texture_position(tile, source)?))
    }

    /// Makes `to` the position of the selected face's image.
    pub(crate) fn place_texture(&mut self, to: TexturePosition) {
        let Some((Target::Solid { tile, source }, _)) = self.placed() else {
            return;
        };
        match self.scene.set_texture_position(tile, source, to) {
            Ok(()) => self.error = None,
            Err(e) => self.error = Some(e.to_string()),
        }
        self.sync_edits();
    }

    /// Shift, turn and size of the selected face's image. A drag becomes one
    /// edit, when it is let go.
    pub(crate) fn texture_row(&mut self, ui: &mut egui::Ui) {
        let Some((target, now)) = self.placed() else {
            self.texture.held = None;
            return;
        };
        let held = self.texture.held.filter(|h| h.0 == target);
        let mut to = held.map_or(now, |h| h.1);
        let mut dragging = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(t("paint.texture_position"));
            let [x, y] = &mut to.shift;
            for (key, value, speed, suffix) in [
                ("paint.shift_x", x, 0.01, " m"),
                ("paint.shift_y", y, 0.01, " m"),
                ("paint.rotation", &mut to.rotation_deg, 1.0, "°"),
                ("paint.scale", &mut to.scale, 0.01, " ×"),
            ] {
                ui.label(t(key));
                let field = ui.add(
                    egui::DragValue::new(value)
                        .speed(speed)
                        .max_decimals(3)
                        .suffix(suffix)
                        .update_while_editing(false),
                );
                dragging |= field.dragged();
            }
        });
        self.texture.held = dragging.then_some((target, to));
        if !dragging && to != now {
            self.place_texture(to);
        }
    }
}
