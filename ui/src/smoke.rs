//! The smoke checklist (`docs/user/uji-asap.md`) and the v0.1 exit task played
//! against the real `App`:
//! raw egui events in, real renderer on an offscreen GPU, no window. This is
//! what stands in for clicking through the app, which CI cannot do. Buttons are
//! called directly: finding them needs layout positions, and they only call
//! the same methods.

use std::sync::Mutex;

use eframe::{egui, egui_wgpu};

use super::*;

const SCREEN: egui::Vec2 = egui::vec2(1280.0, 800.0);
const COMMAND: egui::Modifiers = egui::Modifiers::COMMAND;

/// One GPU test at a time: software adapters race, like in `render`.
static GPU_LOCK: Mutex<()> = Mutex::new(());

fn render_state() -> Option<egui_wgpu::RenderState> {
    render_state_with(wgpu::Features::DEPTH32FLOAT_STENCIL8)
}

/// A device with those of `features` the adapter has.
fn render_state_with(features: wgpu::Features) -> Option<egui_wgpu::RenderState> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let found = [false, true].into_iter().find_map(|fallback| {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            force_fallback_adapter: fallback,
            ..Default::default()
        }))
        .ok()?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: adapter.features() & features,
            ..Default::default()
        }))
        .ok()?;
        Some((adapter, device, queue))
    });
    let Some((adapter, device, queue)) = found else {
        assert!(
            std::env::var_os("WANGUNGIS_REQUIRE_GPU").is_none(),
            "no GPU adapter, and WANGUNGIS_REQUIRE_GPU is set"
        );
        eprintln!("no GPU adapter: smoke test skipped");
        return None;
    };
    let config = egui_wgpu::WgpuConfiguration {
        wgpu_setup: egui_wgpu::WgpuSetupExisting {
            instance: instance.clone(),
            adapter,
            device,
            queue,
        }
        .into(),
        ..Default::default()
    };
    pollster::block_on(egui_wgpu::RenderState::create(
        &config,
        &instance,
        None,
        Default::default(),
    ))
    .ok()
}

struct Driver {
    ctx: egui::Context,
    app: App,
    time: f64,
    /// Every text the last frame drew, one per line.
    text: String,
    /// Viewport commands the last frame sent, as `Debug` text.
    commands: Vec<String>,
    /// Texts the last frame put on the clipboard.
    copied: Vec<String>,
    screen: egui::Vec2,
    /// What the desktop says its theme is.
    system: Option<egui::Theme>,
    /// Texture uploads the frames made, kept for `shot` (only with WANGUNGIS_UI_SHOT).
    pending: egui::TexturesDelta,
    shots: bool,
    /// Buttons by accessibility node: name, whether they are enabled, and where they
    /// are, also when scrolled out of sight.
    buttons: std::collections::HashMap<egui::accesskit::NodeId, (String, bool, egui::Rect)>,
}

impl Driver {
    /// `None` without a GPU.
    fn start() -> Option<Self> {
        Self::start_with(account::Account::off())
    }

    /// With the account gate `account` stands for.
    fn start_with(account: account::Account) -> Option<Self> {
        let mut app = App::with_render_state(render_state()?);
        app.account = account;
        let mut d = Driver {
            ctx: egui::Context::default(),
            app,
            time: 0.0,
            text: String::new(),
            commands: Vec::new(),
            copied: Vec::new(),
            screen: SCREEN,
            system: None,
            pending: Default::default(),
            shots: std::env::var_os("WANGUNGIS_UI_SHOT").is_some(),
            buttons: Default::default(),
        };
        d.ctx.enable_accesskit();
        theme::install(&d.ctx, Default::default());
        // Panels take their size from the frame before: let the layout settle.
        for _ in 0..3 {
            d.frame(vec![]);
        }
        Some(d)
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.screen)),
            time: Some(self.time),
            predicted_dt: 0.05,
            system_theme: self.system,
            events,
            ..Default::default()
        };
        let app = &mut self.app;
        // Only the 3D view is under test, nothing paints the egui output.
        let mut output = self.ctx.run_ui(input, |ui| app.shell(ui));
        if self.shots {
            self.pending
                .append(std::mem::take(&mut output.textures_delta));
        } else {
            output.textures_delta.clear();
        }
        for (id, node) in output
            .platform_output
            .accesskit_update
            .iter()
            .flat_map(|u| &u.nodes)
        {
            if node.role() == egui::accesskit::Role::Button {
                let name = node.label().unwrap_or_default().to_owned();
                let b = node.bounds().unwrap_or_default();
                let rect = egui::Rect::from_min_max(
                    egui::pos2(b.x0 as f32, b.y0 as f32),
                    egui::pos2(b.x1 as f32, b.y1 as f32),
                );
                self.buttons.insert(*id, (name, !node.is_disabled(), rect));
            }
        }
        self.commands = output
            .viewport_output
            .values()
            .flat_map(|v| v.commands.iter().map(|c| format!("{c:?}")))
            .collect();
        self.copied = output
            .platform_output
            .commands
            .iter()
            .filter_map(|c| match c {
                egui::OutputCommand::CopyText(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
        self.text = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
    }

    /// Where the one button named `label` is.
    fn button(&self, label: &str) -> egui::Rect {
        let hit: Vec<_> = self.buttons.values().filter(|b| b.0 == label).collect();
        assert_eq!(
            hit.len(),
            1,
            "one button named {label:?}: {:?}",
            self.buttons
        );
        hit[0].2
    }

    /// A frame, and the text it drew with where it sits.
    fn fills(&mut self) -> Vec<egui::Color32> {
        self.painted()
            .into_iter()
            .filter_map(|s| match s {
                egui::epaint::Shape::Rect(r) => Some(r.fill),
                _ => None,
            })
            .collect()
    }

    fn texts(&mut self) -> Vec<(String, egui::Rect)> {
        self.painted()
            .into_iter()
            .filter_map(|s| match s {
                egui::epaint::Shape::Text(t) => Some((
                    t.galley.text().to_owned(),
                    t.galley.rect.translate(t.pos.to_vec2()),
                )),
                _ => None,
            })
            .collect()
    }

    /// Every shape of one more frame, groups taken apart.
    fn painted(&mut self) -> Vec<egui::epaint::Shape> {
        fn flat(shape: egui::epaint::Shape, out: &mut Vec<egui::epaint::Shape>) {
            match shape {
                egui::epaint::Shape::Vec(v) => v.into_iter().for_each(|s| flat(s, out)),
                s => out.push(s),
            }
        }
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN)),
            time: Some(self.time),
            predicted_dt: 0.05,
            ..Default::default()
        };
        let app = &mut self.app;
        let mut output = self.ctx.run_ui(input, |ui| app.shell(ui));
        if self.shots {
            self.pending
                .append(std::mem::take(&mut output.textures_delta));
        } else {
            output.textures_delta.clear();
        }
        let mut out = Vec::new();
        for clipped in output.shapes {
            flat(clipped.shape, &mut out);
        }
        out
    }

    /// The pixel showing `p`, from the same public `ray` the tools use.
    fn pixel(&self, p: [f64; 3]) -> egui::Pos2 {
        let r = self.app.view_rect;
        let (w, h) = (r.width(), r.height());
        let (eye, f) = self.app.orbit.ray(w / 2.0, h / 2.0, w, h);
        let (_, right) = self.app.orbit.ray(w, h / 2.0, w, h);
        let (_, up) = self.app.orbit.ray(w / 2.0, 0.0, w, h);
        let dot = |a: [f64; 3], b: [f64; 3]| (0..3).map(|k| a[k] * b[k]).sum::<f64>();
        let sub = |a: [f64; 3], b: [f64; 3]| -> [f64; 3] { std::array::from_fn(|k| a[k] - b[k]) };
        let (right, up) = (sub(right, f), sub(up, f));
        let v = sub(p, eye);
        // In parallel the rays differ in where they start, not where they go.
        let (right, up, z) = if self.app.orbit.parallel {
            let (o, _) = self.app.orbit.ray(w / 2.0, h / 2.0, w, h);
            let (side, _) = self.app.orbit.ray(w, h / 2.0, w, h);
            let (top, _) = self.app.orbit.ray(w / 2.0, 0.0, w, h);
            (sub(side, o), sub(top, o), 1.0)
        } else {
            (right, up, dot(v, f) / dot(f, f))
        };
        let x = dot(v, right) / dot(right, right) / z;
        let y = dot(v, up) / dot(up, up) / z;
        egui::pos2(
            r.min.x + (w / 2.0) * (1.0 + x as f32),
            r.min.y + (h / 2.0) * (1.0 - y as f32),
        )
    }

    fn hover(&mut self, p: [f64; 3]) {
        let at = self.pixel(p);
        self.frame(vec![egui::Event::PointerMoved(at)]);
    }

    fn click_at(&mut self, at: egui::Pos2) {
        let m = self.ctx.input(|i| i.modifiers);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: m,
        };
        self.frame(vec![egui::Event::PointerMoved(at)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
    }

    fn hold(&mut self, m: egui::Modifiers) {
        self.frame(vec![egui::Event::ModifiersChanged(m)]);
    }

    fn click(&mut self, p: [f64; 3]) {
        let at = self.pixel(p);
        self.click_at(at);
    }

    fn key_with(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        let ev = |pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        self.frame(vec![ev(true), ev(false)]);
    }

    fn key(&mut self, key: egui::Key) {
        self.key_with(key, egui::Modifiers::NONE);
    }

    /// A tool letter: the window also delivers it as text.
    fn letter(&mut self, key: egui::Key, text: &str) {
        self.frame(vec![egui::Event::Text(text.into())]);
        self.key(key);
    }

    /// The file window waiting, answered as if the user chose `path`.
    fn answer_dialog(&mut self, path: Option<&std::path::Path>) {
        let dialog = self.app.dialog.take().expect("a file window is waiting");
        self.app.answer_dialog(dialog, path.map(ToOwned::to_owned));
    }

    /// Typed value, then Enter.
    fn value(&mut self, text: &str) {
        self.frame(vec![egui::Event::Text(text.into())]);
        assert_eq!(self.app.typed, text, "typed text reaches the value box");
        self.key(egui::Key::Enter);
        assert_eq!(self.app.error, None, "value {text}");
    }

    fn counts(&self) -> (usize, usize) {
        (
            self.app.stats.values().map(|s| s.objects).sum(),
            self.app.stats.values().map(|s| s.triangles).sum(),
        )
    }

    fn extents(&self) -> [f64; 3] {
        let (lo, hi) = self.app.bounds().expect("something is drawn");
        std::array::from_fn(|k| hi[k] - lo[k])
    }

    /// The 3D view as RGBA, read back from its texture.
    fn pixels(&self) -> (u32, u32, Vec<u8>) {
        let v = self.app.view.as_ref().expect("view exists after a frame");
        let [w, h] = v.size;
        (w, h, self.readback(&v.color, w, h))
    }

    /// The RGBA bytes of a `w` x `h` texture.
    fn readback(&self, texture: &wgpu::Texture, w: u32, h: u32) -> Vec<u8> {
        let rs = &self.app.rs;
        let bytes_per_row = (4 * w).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = rs.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("smoke readback"),
            size: u64::from(bytes_per_row * h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = rs.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        rs.queue.submit([enc.finish()]);
        let slice = buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.unwrap());
        rs.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let data = slice.get_mapped_range().unwrap();
        let mut out = Vec::with_capacity((4 * w * h) as usize);
        for row in data.chunks(bytes_per_row as usize) {
            out.extend_from_slice(&row[..(4 * w) as usize]);
        }
        out
    }

    /// Pixels neither background nor an axis line would explain: gray model.
    fn model_pixels(&self) -> usize {
        let (_, _, px) = self.pixels();
        px.chunks(4)
            .filter(|p| {
                let spread = p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2]);
                spread < 40 && p[0] < 225
            })
            .count()
    }

    /// With `WANGUNGIS_SMOKE_DUMP=dir`: the view as a PPM, to look at by eye.
    fn dump(&self, name: &str) {
        let Some(dir) = std::env::var_os("WANGUNGIS_SMOKE_DUMP") else {
            return;
        };
        let (w, h, px) = self.pixels();
        let mut out = format!("P6 {w} {h} 255\n").into_bytes();
        for p in px.chunks(4) {
            out.extend_from_slice(&p[..3]);
        }
        std::fs::write(PathBuf::from(dir).join(format!("{name}.ppm")), out).unwrap();
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        self.pending.clear();
    }
}

impl Driver {
    /// Paints tessellated egui output, with the textures kept in `pending`, into a
    /// new `w` x `h` texture, as eframe does into the window.
    fn paint(
        &mut self,
        jobs: &[egui::ClippedPrimitive],
        [w, h]: [u32; 2],
        ppp: f32,
    ) -> wgpu::Texture {
        let rs = self.app.rs.clone();
        let target = rs.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ui shot"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: rs.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [w, h],
            pixels_per_point: ppp,
        };
        let mut enc = rs.device.create_command_encoder(&Default::default());
        {
            let mut renderer = rs.renderer.write();
            for (id, deltas) in &self.pending.set {
                for delta in deltas {
                    renderer.update_texture(&rs.device, &rs.queue, *id, delta);
                }
            }
            renderer.update_buffers(&rs.device, &rs.queue, &mut enc, jobs, &screen);
            let view = target.create_view(&Default::default());
            let mut pass = enc
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                })
                .forget_lifetime();
            renderer.render(&mut pass, jobs, &screen);
        }
        rs.queue.submit([enc.finish()]);
        self.pending.clear();
        target
    }

    /// With `WANGUNGIS_UI_SHOT=dir`: the whole window of a `size` screen at 2 pixels
    /// per point, painted by egui_wgpu, as `<name>.ppm`. Otherwise nothing.
    fn shot(&mut self, name: &str, size: egui::Vec2) {
        let Some(dir) = std::env::var_os("WANGUNGIS_UI_SHOT") else {
            return;
        };
        const PPP: f32 = 2.0;
        self.screen = size;
        self.ctx.set_pixels_per_point(PPP);
        let mut output = None;
        for _ in 0..4 {
            self.frame(vec![]);
            // `frame` drops its output: run the last pass again to paint it.
        }
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            time: Some(self.time),
            predicted_dt: 0.05,
            system_theme: self.system,
            ..Default::default()
        };
        let app = &mut self.app;
        output.replace(self.ctx.run_ui(input, |ui| app.shell(ui)));
        let mut output = output.unwrap();
        self.pending
            .append(std::mem::take(&mut output.textures_delta));
        let jobs = self.ctx.tessellate(output.shapes, PPP);
        let (w, h) = ((size.x * PPP) as u32, (size.y * PPP) as u32);
        let target = self.paint(&jobs, [w, h], PPP);
        let rs = self.app.rs.clone();
        let bgra = matches!(
            rs.target_format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        );
        let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
        for p in self.readback(&target, w, h).chunks(4) {
            let (r, b) = if bgra { (p[2], p[0]) } else { (p[0], p[2]) };
            ppm.extend_from_slice(&[r, p[1], b]);
        }
        std::fs::write(PathBuf::from(dir).join(format!("{name}.ppm")), ppm).unwrap();
        self.screen = SCREEN;
        self.ctx.set_pixels_per_point(1.0);
    }
}

fn close(got: [f64; 3], want: [f64; 3]) {
    for k in 0..3 {
        assert!(
            (got[k] - want[k]).abs() < 1e-3,
            "got {got:?}, want {want:?}"
        );
    }
}

/// The model's low corner is where it was clicked, on the ground. In the default
/// view (2, 2, 0) lies right over the Z axis, which must not catch the click.
fn on_the_ground(d: &Driver, at: [f64; 2]) {
    let (lo, _) = d.app.bounds().expect("something is drawn");
    close(lo, [at[0], at[1], 0.0]);
}

#[test]
fn smoke_checklist_in_the_real_app() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    use egui::Key as K;

    // Step 1: an empty project, axes in view.
    assert_eq!(d.counts(), (0, 0));
    d.dump("1-empty");

    // Steps 2-3: Rectangle, first corner, typed size.
    d.letter(K::R, "r");
    d.click([2.0, 2.0, 0.0]);
    assert!(d.app.tool.busy(), "the first click starts the rectangle");
    d.hover([3.0, 3.0, 0.0]);
    assert!(!d.app.tool.preview().lines.is_empty(), "preview follows");
    d.value("5;4");
    assert!(!d.app.tool.busy());
    assert_eq!(d.app.scene.project().occupied().count(), 1);
    assert!(d.app.scene.can_undo());
    assert!(d.app.unsaved);
    d.dump("3-rectangle");

    // Steps 4-5: Push/Pull the rectangle to 3 m.
    d.letter(K::P, "p");
    d.hover([3.5, 3.0, 0.0]);
    assert!(
        !d.app.tool.preview().lines.is_empty(),
        "the region lights up"
    );
    d.click([3.5, 3.0, 0.0]);
    assert!(d.app.tool.busy(), "the click picks the region");
    d.value("3");
    assert_eq!(d.counts(), (1, 12));
    close(d.extents(), [5.0, 4.0, 3.0]);
    on_the_ground(&d, [2.0, 2.0]);
    assert!(d.model_pixels() > 1000, "the box shows in the view");
    d.dump("5-box");

    // Step 6: the top face follows the cursor, then a click ends it.
    d.click([3.5, 3.0, 3.0]);
    assert!(d.app.tool.busy(), "the top face is picked");
    d.hover([3.5, 3.0, 4.5]);
    d.click([3.5, 3.0, 4.5]);
    assert!(!d.app.tool.busy());
    assert_eq!(d.app.error, None);
    let tall = d.extents();
    assert!(tall[2] > 3.5, "the box grew: {tall:?}");
    d.dump("6-taller");

    // Step 7: undo to empty, redo back. Rectangle, extrude, pull: three steps.
    for _ in 0..3 {
        assert!(d.app.scene.can_undo());
        d.key_with(K::Z, COMMAND);
    }
    assert!(!d.app.scene.can_undo());
    assert_eq!(d.counts(), (0, 0));
    for _ in 0..3 {
        d.key_with(K::Z, COMMAND | egui::Modifiers::SHIFT);
    }
    assert!(!d.app.scene.can_redo());
    assert_eq!(d.counts(), (1, 12));
    close(d.extents(), tall);

    // Step 8: Line, four corners, closing click ends the chain. The corner
    // snaps on hover. Beside the box, so nothing there interferes.
    d.letter(K::L, "l");
    let corners = [
        [10.0, 1.0, 0.0],
        [13.0, 1.0, 0.0],
        [13.0, 4.0, 0.0],
        [10.0, 4.0, 0.0],
    ];
    for c in corners {
        d.click(c);
    }
    d.hover(corners[0]);
    let snap = d.app.tool.preview().snap.expect("the first corner snaps");
    assert_eq!(snap.snap.kind, SnapKind::Endpoint);
    d.click(corners[0]);
    assert!(!d.app.tool.busy(), "closing the loop ends the chain");
    assert_eq!(d.app.error, None);
    d.dump("8-line");

    // Step 9: save, Baru, open the same file.
    let dir = std::env::temp_dir().join(format!("wangungis-smoke-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("uji.hew");
    // Cmd+S on a project never saved asks where.
    d.key_with(K::S, COMMAND);
    assert_eq!(d.app.dialog, Some(Dialog::SaveAs));
    d.answer_dialog(Some(&file));
    assert_eq!(d.app.error, None);
    assert!(!d.app.unsaved);
    let saved = std::fs::read(&file).unwrap();
    let before = (d.counts(), d.extents());

    d.app.new_project();
    d.frame(vec![]);
    assert_eq!(d.counts(), (0, 0));
    assert_eq!(d.app.source.path, None);
    assert!(!d.app.scene.can_undo());

    d.key_with(K::O, COMMAND);
    assert_eq!(d.app.dialog, Some(Dialog::Open));
    d.answer_dialog(Some(&file));
    d.frame(vec![]);
    assert_eq!(d.app.error, None);
    assert_eq!((d.counts(), d.extents()), before);
    d.dump("9-reopened");

    // Saving again changes nothing on disk.
    d.key_with(K::S, COMMAND);
    assert_eq!(std::fs::read(&file).unwrap(), saved);

    // A name changed here was never asked about: it replaces nothing.
    let other = dir.join("lain.hew");
    std::fs::write(&other, b"milik orang").unwrap();
    d.app.save_to(&dir.join("lain.wangun"));
    assert!(d.app.error.is_some());
    assert_eq!(std::fs::read(&other).unwrap(), b"milik orang");

    // The window asked about this one: Save As replaces it and moves on to it.
    d.key_with(K::S, COMMAND | egui::Modifiers::SHIFT);
    assert_eq!(d.app.dialog, Some(Dialog::SaveAs));
    d.answer_dialog(Some(&other));
    assert_eq!(d.app.error, None);
    assert_eq!(std::fs::read(&other).unwrap(), saved);
    assert_eq!(d.app.source.path.as_deref(), Some(other.as_path()));
    // Cancelling changes nothing.
    d.key_with(K::S, COMMAND | egui::Modifiers::SHIFT);
    d.answer_dialog(None);
    assert_eq!(d.app.source.path.as_deref(), Some(other.as_path()));

    std::fs::remove_dir_all(&dir).unwrap();
}

/// The first save over a file of v0.4 keeps that file beside it, and says so. A
/// later save has nothing to keep, and a copy is never written over another file.
#[test]
fn saving_over_a_v04_file_keeps_it() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = std::env::temp_dir().join(format!("wangungis-keep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let count = || std::fs::read_dir(&dir).unwrap().count();
    let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures/v04");
    for name in ["one-tile.hew", "two-tiles.wangun"] {
        let old = std::fs::read(format!("{fixtures}/{name}")).unwrap();
        let file = dir.join(name);
        std::fs::write(&file, &old).unwrap();
        let before = count();

        d.app.open_path(&file);
        assert_eq!(count(), before, "opening keeps nothing");
        d.app.save();
        assert_eq!(d.app.error, None);
        let kept = format!("{name}.v0.4.bak");
        assert_eq!(std::fs::read(dir.join(&kept)).unwrap(), old);
        assert_ne!(std::fs::read(&file).unwrap(), old);
        assert_eq!(
            d.app.notice,
            Some(tf("status.old_format_kept", &[&kept])),
            "the user is told"
        );
        d.app.save();
        assert_eq!((count(), &d.app.notice), (before + 1, &None));

        // The old file put back and saved again: both copies stay.
        std::fs::write(dir.join(&kept), b"milik orang").unwrap();
        std::fs::write(&file, &old).unwrap();
        d.app.open_path(&file);
        d.app.save();
        assert_eq!(std::fs::read(dir.join(&kept)).unwrap(), b"milik orang");
        let second = dir.join(format!("{name}.v0.4-2.bak"));
        assert_eq!(std::fs::read(second).unwrap(), old);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// No copy, no save: the old file stays as it was.
#[cfg(unix)]
#[test]
fn a_v04_file_that_cannot_be_kept_is_not_replaced() {
    use std::os::unix::fs::PermissionsExt;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = std::env::temp_dir().join(format!("wangungis-nokeep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let old = include_bytes!("../../tests/fixtures/v04/one-tile.hew");
    let file = dir.join("a.hew");
    std::fs::write(&file, old).unwrap();
    d.app.open_path(&file);
    d.app.unsaved = true;
    let mode = |m| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    // Root writes anywhere, so there is nothing to see.
    let refused = std::fs::write(dir.join("probe"), b"").is_err();
    d.app.save();
    mode(0o755);
    if refused {
        assert!(d.app.error.is_some() && d.app.unsaved);
        assert_eq!(std::fs::read(&file).unwrap(), old);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn navigation_never_reaches_the_tool() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };

    d.letter(egui::Key::R, "r");
    let start = d.app.orbit.eye();
    let from = d.pixel([0.0, 0.0, 0.0]);
    let to = from + egui::vec2(60.0, 20.0);
    let button = |pos, pressed, modifiers| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    };

    // Alt + left-drag orbits, and draws nothing.
    let m = egui::Modifiers::ALT;
    d.hold(m);
    d.frame(vec![egui::Event::PointerMoved(from)]);
    d.frame(vec![button(from, true, m)]);
    for t in 1..=6 {
        d.frame(vec![egui::Event::PointerMoved(
            from + (to - from) * t as f32 / 6.0,
        )]);
    }
    d.frame(vec![button(to, false, m)]);
    d.hold(egui::Modifiers::NONE);
    assert_ne!(d.app.orbit.eye(), start, "the camera moved");
    assert!(!d.app.tool.busy(), "the drag fed no click to the tool");
    assert!(!d.app.scene.can_undo());

    // An Alt click is navigation too.
    d.hold(m);
    d.click_at(from);
    d.hold(egui::Modifiers::NONE);
    assert!(!d.app.tool.busy());

    // Scroll zooms.
    let far = d.app.orbit.eye();
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, 80.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    };
    d.frame(vec![egui::Event::PointerMoved(from)]);
    d.frame(vec![wheel]);
    for _ in 0..20 {
        d.frame(vec![]);
    }
    assert_ne!(d.app.orbit.eye(), far, "scroll zooms");

    // A digit is a value, a tool letter after it is not a tool.
    d.frame(vec![egui::Event::Text("5".into())]);
    assert_eq!(d.app.typed, "5");
    d.letter(egui::Key::L, "l");
    assert!(
        d.app.tool.same_kind(&Tool::rectangle(0.0)),
        "still Rectangle"
    );
    assert_eq!(d.app.typed, "5");
    d.key(egui::Key::Escape);
    assert!(d.app.typed.is_empty());
}

/// The v0.1 exit task, start to finish through the real input path: a 5 x 4 x 3 m
/// box with a door, copied ten times in an array, saved and reopened.
#[test]
fn box_with_a_door_in_an_array_of_ten() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    use egui::Key as K;

    d.letter(K::R, "r");
    d.click([2.0, 2.0, 0.0]);
    d.hover([3.0, 3.0, 0.0]);
    d.value("5;4");
    d.letter(K::P, "p");
    d.click([3.5, 3.0, 0.0]);
    d.value("3");
    assert_eq!(d.counts(), (1, 12));
    close(d.extents(), [5.0, 4.0, 3.0]);
    on_the_ground(&d, [2.0, 2.0]);

    // The door, zoomed in so that the corner of the box is out of the snap's reach.
    // The cursor is on the wall just above its bottom edge, which the corner of
    // the rectangle snaps to.
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.letter(K::R, "r");
    d.click([3.0, 2.0, 0.03]);
    assert!(d.app.tool.busy());
    d.hover([3.6, 2.0, 1.0]);
    d.value("1;2");
    assert_eq!(d.app.error, None);
    assert_eq!(d.app.scene.project().occupied().count(), 1);
    let object = |d: &Driver| {
        let doc = &d.app.scene.project().tiles[&TileKey::ORIGIN];
        doc.object(doc.visible_object_ids()[0])
            .unwrap()
            .faces()
            .len()
    };
    assert_eq!(object(&d), 7, "the wall was split");
    d.dump("exit-1-door-drawn");

    d.letter(K::P, "p");
    // Where the corner snapped depends on the zoom: ask the model where it went.
    let door = {
        let doc = &d.app.scene.project().tiles[&TileKey::ORIGIN];
        let o = doc.object(doc.visible_object_ids()[0]).unwrap();
        let ring: Vec<Point3> = o
            .faces()
            .values()
            .map(|f| o.loop_positions(f.outer_loop).collect::<Vec<_>>())
            .find(|r| {
                let span = |k: fn(&Point3) -> f64| {
                    let (lo, hi) = r
                        .iter()
                        .map(k)
                        .fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
                    hi - lo
                };
                span(|p| p.y) < 1e-6 && (span(|p| p.x) - 1.0).abs() < 1e-3
            })
            .expect("the door face");
        let n = ring.len() as f64;
        [
            ring.iter().map(|p| p.x).sum::<f64>() / n,
            ring[0].y,
            ring.iter().map(|p| p.z).sum::<f64>() / n,
        ]
    };
    d.click(door);
    assert!(d.app.tool.busy(), "the door face is picked");
    d.value("-4");
    assert_eq!(
        object(&d),
        10,
        "an inverted U: the door opens right through"
    );
    d.dump("exit-2-door-open");
    let solid = d.app.stats.values().map(|s| s.triangles).sum::<usize>();
    assert!(solid > 12, "the box gained an opening: {solid} triangles");

    // Move, copy, along X, 7 m on, then ten copies.
    d.letter(K::M, "m");
    d.click([3.5, 3.0, 3.0]);
    assert!(d.app.tool.busy());
    d.letter(K::C, "c");
    assert!(d.app.tool.copying());
    d.key(K::ArrowRight);
    d.hover([12.0, 3.0, 3.0]);
    d.value("7");
    assert_eq!(d.counts().0, 2);
    d.value("x10");
    assert_eq!(d.counts().0, 11, "the source and ten copies");
    close(d.extents(), [75.0, 4.0, 3.0]);
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.frame(vec![]);
    d.dump("exit-3-array");

    // One undo removes the array, one redo brings it back.
    d.key_with(K::Z, COMMAND);
    assert_eq!(d.counts().0, 1);
    d.key_with(K::Z, COMMAND | egui::Modifiers::SHIFT);
    assert_eq!(d.counts().0, 11);

    // Save, reopen, save again: byte-identical.
    let dir = std::env::temp_dir().join(format!("wangungis-exit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("kota.hew");
    d.app.save_to(&file);
    assert_eq!(d.app.error, None);
    let saved = std::fs::read(&file).unwrap();
    let before = d.counts();
    d.app.new_project();
    d.frame(vec![]);
    d.app.open_path(&file);
    d.frame(vec![]);
    assert_eq!(d.counts(), before);
    close(d.extents(), [75.0, 4.0, 3.0]);
    d.key_with(K::S, COMMAND);
    assert_eq!(std::fs::read(&file).unwrap(), saved, "byte-identical");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// X is Mirror: C copies, and Enter with nothing typed takes the middle of what
/// was clicked or picked.
#[test]
fn x_mirrors_and_enter_takes_the_middle() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    d.letter(egui::Key::R, "r");
    d.click([2.0, 2.0, 0.0]);
    d.hover([3.0, 3.0, 0.0]);
    d.value("5;4");
    d.letter(egui::Key::P, "p");
    d.click([3.5, 3.0, 0.0]);
    d.value("3");

    d.letter(egui::Key::X, "x");
    assert_eq!(d.app.tool.hint(), t("tool.hint.mirror_pick"));
    d.click([3.5, 3.0, 3.0]);
    assert_eq!(d.app.tool.hint(), t("tool.hint.mirror_plane"));
    d.letter(egui::Key::C, "c");
    assert!(d.app.tool.copying(), "C copies here, it is not Circle");
    // Beside the box, on the ground: the copy goes to the other side of x = 10.
    d.hover([10.0, 3.0, 0.0]);
    assert!(!d.app.tool.preview().lines.is_empty());
    d.click([10.0, 3.0, 0.0]);
    assert_eq!(d.app.error, None);
    assert_eq!(d.counts(), (2, 24));
    close(d.extents(), [16.0, 4.0, 3.0]);

    // Enter alone: about the box's own middle, so nothing seems to move.
    d.click([3.5, 3.0, 3.0]);
    d.key(egui::Key::Enter);
    assert_eq!(d.app.error, None);
    assert!(!d.app.tool.busy(), "applied");
    close(d.extents(), [16.0, 4.0, 3.0]);
    d.dump("mirror");

    // Right after a copy, x starts a count. As from a keyboard: the key, then its text.
    d.letter(egui::Key::M, "m");
    d.letter(egui::Key::C, "c");
    d.click([3.5, 3.0, 3.0]);
    d.click([3.5, 13.0, 3.0]);
    assert_eq!(d.app.error, None);
    let copied = d.counts().0;
    let press = |d: &mut Driver, key, text: &str| {
        let event = |pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        d.frame(vec![event(true), egui::Event::Text(text.into())]);
        d.frame(vec![event(false)]);
    };
    press(&mut d, egui::Key::X, "x");
    press(&mut d, egui::Key::Num3, "3");
    d.key(egui::Key::Enter);
    assert_eq!(d.app.error, None);
    assert_eq!(d.counts().0, copied + 2, "x3 makes two more");
    press(&mut d, egui::Key::L, "l");
    press(&mut d, egui::Key::X, "x");
    assert_eq!(d.app.typed, "");
    assert_eq!(d.app.tool.hint(), t("tool.hint.mirror_pick"));
}

/// D is the Protractor: three steps, the value box reads the angle, and a slope
/// is typed with its colon.
#[test]
fn d_measures_an_angle_and_leaves_a_guide() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    d.letter(egui::Key::D, "d");
    assert_eq!(d.app.tool.hint(), t("tool.hint.protractor_center"));
    d.click([2.0, 2.0, 0.0]);
    d.click([8.0, 2.0, 0.0]);
    assert_eq!(d.app.tool.hint(), t("tool.hint.protractor_end"));
    // Free of any snap, so the 15 degree step takes it to 45.
    d.hover([6.0, 6.1, 0.0]);
    d.frame(vec![]);
    d.frame(vec![]);
    let shown = tf("status.angle", &[&"45.00"]);
    assert!(d.text.contains(&shown), "{}", d.text);
    d.value("1:12");
    assert_eq!(d.app.error, None);
    assert!(!d.app.tool.busy(), "back to the first step");
    assert_eq!(d.app.scene.guide_lines().len(), 1);
    d.dump("protractor");
}

/// A bare tap of Ctrl flips copying like the C key; a chord with it does not.
#[test]
fn a_ctrl_tap_toggles_copying_in_move() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    d.letter(egui::Key::M, "m");
    d.hold(egui::Modifiers::CTRL);
    d.frame(vec![]);
    assert!(!d.app.tool.copying(), "nothing until it is released");
    d.hold(egui::Modifiers::NONE);
    d.frame(vec![]);
    assert!(d.app.tool.copying(), "a tap copies");
    d.hold(egui::Modifiers::CTRL);
    d.hold(egui::Modifiers::NONE);
    d.frame(vec![]);
    assert!(!d.app.tool.copying(), "a second tap goes back");

    // Ctrl+S on the way does not count as a tap.
    d.hold(egui::Modifiers::CTRL);
    d.frame(vec![egui::Event::Key {
        key: egui::Key::S,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::CTRL,
    }]);
    d.hold(egui::Modifiers::NONE);
    d.frame(vec![]);
    assert!(!d.app.tool.copying());

    // Ctrl+C reaches egui as Copy, not as a key. And Ctrl may go up in the same
    // frame as the key goes down.
    d.hold(egui::Modifiers::CTRL);
    d.frame(vec![egui::Event::Copy]);
    d.hold(egui::Modifiers::NONE);
    assert!(!d.app.tool.copying());
    d.hold(egui::Modifiers::CTRL);
    d.frame(vec![
        egui::Event::ModifiersChanged(egui::Modifiers::NONE),
        egui::Event::Key {
            key: egui::Key::S,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL,
        },
    ]);
    d.frame(vec![]);
    assert!(!d.app.tool.copying());
}

/// A box drawn through the real input path.
fn draw_a_box(d: &mut Driver) {
    use egui::Key as K;
    d.letter(K::R, "r");
    d.click([2.0, 2.0, 0.0]);
    d.hover([3.0, 3.0, 0.0]);
    d.value("5;4");
    d.letter(K::P, "p");
    d.click([3.5, 3.0, 0.0]);
    d.value("3");
    assert_eq!(d.counts(), (1, 12));
}

/// The unit reads back after a restart, rules what is typed, and shows on the tape.
#[test]
fn millimeters_from_the_status_bar_to_the_model() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("unit");
    d.app.unit_file = Some(dir.join("data").join("unit"));

    d.app.set_unit(Unit::Mm);
    assert_eq!(d.app.error, None);
    assert_eq!(read_unit(&dir.join("data").join("unit")), Unit::Mm);

    d.letter(K::R, "r");
    d.click([2.0, 2.0, 0.0]);
    d.hover([3.0, 3.0, 0.0]);
    d.value("5000;4000");
    d.letter(K::P, "p");
    d.click([3.5, 3.0, 0.0]);
    d.value("3000");
    close(d.extents(), [5.0, 4.0, 3.0]);

    // F and T are units here, not the Offset and Tape tools.
    d.letter(K::P, "p");
    d.click([3.5, 3.0, 3.0]);
    d.frame(vec![egui::Event::Text("10".into())]);
    d.letter(K::F, "f");
    d.letter(K::T, "t");
    assert_eq!(d.app.typed, "10ft");
    d.key(K::Enter);
    assert_eq!(d.app.error, None);
    close(d.extents(), [5.0, 4.0, 6.048]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The pointer on a corner names it, and the line drawn past an edge runs along it.
#[test]
fn a_line_drawn_parallel_through_the_app() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };

    d.letter(K::L, "l");
    d.click([20.0, 20.0, 0.0]);
    d.click([24.0, 23.0, 0.0]);
    d.key(K::Escape);
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.frame(vec![]);

    d.click([26.0, 21.0, 0.0]);
    d.hover([24.0, 23.0, 0.0]);
    let kind = d.app.tool.preview().snap.map(|h| snap_label(h.snap.kind));
    assert_eq!(kind, Some("Titik ujung"));
    d.hover([22.0, 21.5, 0.0]);
    d.hover([28.0, 22.52, 0.0]);
    let kind = d.app.tool.preview().snap.map(|h| snap_label(h.snap.kind));
    assert_eq!(kind, Some("Sejajar tepi"));
    d.click([28.0, 22.52, 0.0]);
    assert_eq!(d.app.error, None);
    d.key(K::Escape);
}

/// A tap of Ctrl in Push/Pull: the top goes up as a second solid.
#[test]
fn push_pull_with_ctrl_through_the_app() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    draw_a_box(&mut d);
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.frame(vec![]);

    d.letter(K::P, "p");
    assert!(!d.app.tool.keeping());
    d.hold(egui::Modifiers::CTRL);
    d.hold(egui::Modifiers::NONE);
    assert!(d.app.tool.keeping(), "tapping Ctrl turned it on");

    d.click([4.5, 4.0, 3.0]);
    d.value("2");
    assert_eq!(d.counts().0, 2, "a second solid");
    close(d.extents(), [5.0, 4.0, 5.0]);
    assert!(d.app.tool.keeping(), "it stays on for the next face");

    d.key_with(K::Z, egui::Modifiers::COMMAND);
    assert_eq!(d.counts().0, 1, "one undo takes it back");
    close(d.extents(), [5.0, 4.0, 3.0]);
}

/// Pulling a top up to a corner of another solid, through the app: the marker
/// names the corner and the height comes out exact.
#[test]
fn push_pull_snaps_through_the_app() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    two_boxes(&mut d);

    d.click([4.5, 4.0, 3.0]);
    d.hover([12.0, 2.0, 6.0]);
    let kind = d.app.tool.preview().snap.map(|h| snap_label(h.snap.kind));
    assert_eq!(kind, Some(snap_label(inference::SnapKind::Endpoint)));
    d.click([12.0, 2.0, 6.0]);
    assert_eq!(d.app.error, None);
    assert_eq!(d.counts().0, 2);
    let top = d
        .app
        .scene
        .project()
        .tiles
        .values()
        .flat_map(|doc| {
            doc.visible_object_ids()
                .into_iter()
                .filter_map(|id| doc.object(id).map(|o| o.vertices().clone()))
                .collect::<Vec<_>>()
        })
        .flat_map(|v| {
            v.values()
                .map(|p| (p.position.x, p.position.z))
                .collect::<Vec<_>>()
        })
        .filter(|(x, _)| *x < 8.0)
        .map(|(_, z)| z)
        .fold(f64::MIN, f64::max);
    assert!((top - 6.0).abs() < 1e-3, "{top}");
}

/// Two boxes next to each other, 3 m and 6 m tall, in view.
fn two_boxes(d: &mut Driver) {
    use egui::Key as K;
    draw_a_box(d);
    d.letter(K::R, "r");
    d.click([12.0, 2.0, 0.0]);
    d.hover([13.0, 3.0, 0.0]);
    d.value("5;4");
    d.letter(K::P, "p");
    d.click([13.5, 3.0, 0.0]);
    d.value("6");
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.frame(vec![]);
}

/// While a face is pulled the result shows as a solid, and it is gone after the
/// click, after Esc and with the tool.
#[test]
fn push_pull_shows_a_solid_preview_until_it_ends() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    two_boxes(&mut d);
    let shown = |d: &Driver| d.app.renderer.has_preview();
    // A pull armed on the lower top, and dragged to the height of the higher one.
    let pull = |d: &mut Driver| {
        d.click([4.5, 4.0, 3.0]);
        assert!(!shown(d), "nothing pulled yet");
        d.hover([12.0, 2.0, 6.0]);
        if let Some((preview, _)) = &mut d.app.pull {
            preview.limit = std::time::Duration::MAX;
        }
    };
    pull(&mut d);
    assert!(shown(&d));
    let before = d.app.scene.project().save();
    d.hover([4.5, 4.0, 6.0]);
    assert_eq!(
        d.app.scene.project().save(),
        before,
        "the project is not touched"
    );
    d.key(K::Escape);
    d.frame(vec![]);
    assert!(!shown(&d), "Esc");

    pull(&mut d);
    assert!(shown(&d));
    d.letter(K::Space, " ");
    assert!(!shown(&d), "another tool");

    d.letter(K::P, "p");
    pull(&mut d);
    assert!(shown(&d));
    d.click([12.0, 2.0, 6.0]);
    assert!(!shown(&d), "applied");
    assert_eq!(d.app.error, None);
    assert!(d.app.scene.project().save() != before);
}

/// Pick two solids, press P, pull one top: both go up in one undo. Then the same
/// with Shift+click in the tool.
#[test]
fn push_pull_two_solids_through_the_app() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    two_boxes(&mut d);

    d.letter(K::Space, " ");
    d.click([4.5, 4.0, 3.0]);
    d.hold(egui::Modifiers::SHIFT);
    d.click([14.5, 4.0, 6.0]);
    d.hold(egui::Modifiers::NONE);
    assert_eq!(d.app.tool.picked_nodes().map(|p| p.1.len()), Some(2));
    d.letter(K::P, "p");
    d.click([4.5, 4.0, 3.0]);
    // The boxes are drawn by screen clicks, so their corners follow the viewport
    // offset, and Hew's face normal carries ulps from them (3.6e-15 at 7 m once the
    // toolbar changed width). The exact-height promise of a snap is tested in tools.
    let height = |d: &Driver| d.extents()[2];
    d.value("1");
    assert!((height(&d) - 7.0).abs() < 1e-6, "the taller one moved too");
    d.key_with(K::Z, COMMAND);
    assert!((height(&d) - 6.0).abs() < 1e-6, "one undo");

    // An undo resets the tool, and the selection with it.
    d.letter(K::P, "p");
    d.hold(egui::Modifiers::SHIFT);
    d.click([4.5, 4.0, 3.0]);
    d.click([14.5, 4.0, 6.0]);
    d.hold(egui::Modifiers::NONE);
    d.value("2");
    assert!((height(&d) - 8.0).abs() < 1e-6, "{}", height(&d));
    assert_eq!(d.app.error, None);
}

/// B paints the face under the pointer: the view shows it, undo takes it off.
#[test]
fn paint_a_face_through_the_app() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    draw_a_box(&mut d);
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.frame(vec![]);
    let blue = |d: &Driver| {
        let (_, _, px) = d.pixels();
        px.chunks(4)
            .filter(|p| i32::from(p[2]) > i32::from(p[0]) + 40)
            .count()
    };
    // The Z axis is blue too.
    let before = blue(&d);
    let plain = wangungis_io::export(d.app.scene.project(), "glb").unwrap();

    d.letter(K::B, "b");
    d.app.set_paint(Some(ready_paint(("Biru", [70, 110, 170]))));
    d.click([4.5, 4.0, 3.0]);
    assert_eq!(d.app.error, None);
    d.frame(vec![]);
    d.dump("paint");
    assert!(blue(&d) > before + 500, "the top is blue: {}", blue(&d));

    // The export carries it.
    let painted = wangungis_io::export(d.app.scene.project(), "glb").unwrap();
    let has = |b: &[u8], what: &[u8]| b.windows(what.len()).any(|w| w == what);
    assert!(!has(&plain, b"Biru"), "not painted yet");
    assert!(has(&painted, b"baseColorFactor") && has(&painted, b"Biru"));

    d.key_with(K::Z, egui::Modifiers::COMMAND);
    d.frame(vec![]);
    // No more than before: the row of colors shrinks the view, and the axis in it.
    assert!(blue(&d) <= before, "undo took it off: {}", blue(&d));
}

/// Two clicks open a group, a member takes an edit, Esc closes it.
#[test]
fn edit_a_group_in_place_through_the_app() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    draw_a_box(&mut d);
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.frame(vec![]);

    d.key(K::Space);
    d.click([4.5, 4.0, 3.0]);
    d.app.on_picked(|s, t, n| s.group(t, n).map(Some));
    assert_eq!(d.app.error, None);

    // A member of a closed group is out of reach.
    d.letter(K::P, "p");
    d.click([4.5, 4.0, 3.0]);
    assert!(!d.app.tool.busy());

    // A quick click after the one above is a double click to egui, but it only picks.
    d.key(K::Space);
    d.click([4.5, 4.0, 3.0]);
    assert_eq!(d.app.session_label(), None);
    d.key(K::Escape);

    // Far from the click before: a third quick click is no double click.
    d.time += 1.0;
    let at = d.pixel([4.5, 4.0, 3.0]);
    d.click_at(at);
    d.click_at(at);
    assert_eq!(d.app.error, None);
    let label = d.app.session_label();
    assert_eq!(
        label.as_deref(),
        Some("Mengedit: Grup"),
        "two clicks opened it"
    );
    d.frame(vec![]);
    d.dump("inside-group");

    d.letter(K::P, "p");
    d.click([4.5, 4.0, 3.0]);
    assert!(d.app.tool.busy());
    d.value("1");
    close(d.extents(), [5.0, 4.0, 4.0]);

    // The first Esc ends nothing here: Push/Pull is idle, so it closes.
    d.key(K::Escape);
    assert_eq!(d.app.session_label(), None);
    close(d.extents(), [5.0, 4.0, 4.0]);
    assert_eq!(d.app.error, None);
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("wangungis-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn autosave_survives_a_crash_and_goes_after_a_save() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("autosave");
    let auto = dir.join("data").join("autosave.bin");
    d.app.autosave = Some(auto.clone());

    draw_a_box(&mut d);
    d.frame(vec![]);
    assert!(!auto.exists(), "not yet due");
    // Not in the middle of a gesture.
    d.letter(egui::Key::R, "r");
    d.click([20.0, 20.0, 0.0]);
    assert!(d.app.tool.busy());
    d.time += AUTOSAVE_S;
    d.frame(vec![]);
    assert!(!auto.exists(), "the tool is busy");
    d.key(egui::Key::Escape);
    d.frame(vec![]);
    assert!(auto.exists(), "due, and the tool is idle");
    let opened = Project::open(&std::fs::read(&auto).unwrap()).unwrap();
    assert_eq!(opened.occupied().count(), 1);

    // No change since: no rewrite.
    std::fs::remove_file(&auto).unwrap();
    d.time += AUTOSAVE_S;
    d.frame(vec![]);
    assert!(!auto.exists());

    // An edit makes it stale again, then the "crash": a new session sees it.
    d.key_with(egui::Key::Z, COMMAND);
    d.time += AUTOSAVE_S;
    d.frame(vec![]);
    assert!(auto.exists());
    d.key_with(egui::Key::Z, COMMAND | egui::Modifiers::SHIFT);
    d.time += AUTOSAVE_S;
    d.frame(vec![]);

    let mut next = Driver::start().expect("a GPU, as before");
    next.app.autosave = Some(auto.clone());
    next.app.recovery = true;
    // While the question stands, the tools get nothing.
    next.letter(egui::Key::R, "r");
    assert!(next.app.tool.same_kind(&Tool::select(0.0)));
    next.app.recover();
    next.frame(vec![]);
    assert_eq!(next.counts(), (1, 12), "the box is back");
    assert!(next.app.unsaved && next.app.source.path.is_none());
    assert!(!next.app.modal());

    // Saving makes the autosave pointless.
    next.app.save_to(&dir.join("uji.hew"));
    assert_eq!(next.app.error, None);
    assert!(!auto.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn leaving_with_changes_asks_first() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };

    // Nothing to lose: no question.
    d.app.leave(Leaving::New);
    assert_eq!(d.app.leaving, None);

    draw_a_box(&mut d);
    d.app.leave(Leaving::New);
    assert_eq!(d.app.leaving, Some(Leaving::New));
    d.frame(vec![]);
    assert_eq!(d.counts(), (1, 12), "nothing happens before the answer");
    d.app.leaving = None;

    // Closing the window: refused until answered.
    let close = |d: &mut Driver| {
        d.time += 0.05;
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN)),
            time: Some(d.time),
            ..Default::default()
        };
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
        let app = &mut d.app;
        let mut output = d.ctx.run_ui(input, |ui| app.shell(ui));
        output.textures_delta.clear();
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .clone()
    };
    let cmds = close(&mut d);
    assert!(
        cmds.contains(&egui::ViewportCommand::CancelClose),
        "{cmds:?}"
    );
    assert_eq!(d.app.leaving, Some(Leaving::Close));
    assert!(!d.app.closing);

    // Discarding lets it go.
    d.app.unsaved = false;
    d.app.do_leave(Leaving::Close);
    assert!(d.app.closing);
    let cmds = close(&mut d);
    assert!(cmds.contains(&egui::ViewportCommand::Close), "{cmds:?}");
    assert!(!cmds.contains(&egui::ViewportCommand::CancelClose));
}

#[test]
fn a_parked_pointer_follows_the_tool() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    use egui::Key as K;

    d.letter(K::L, "l");
    d.click([0.0, 0.0, 0.0]);
    d.hover([3.0, 4.0, 0.0]);

    // Locking with the mouse still: the preview and a typed length both obey.
    d.key(K::ArrowRight);
    let (_, end) = d.app.tool.preview().lines[0];
    assert!(end.y.abs() < 1e-3, "the preview left the X axis: {end:?}");
    d.value("5");

    // The chain goes on with the mouse still.
    let (from, _) = d.app.tool.preview().lines[0];
    close([from.x, from.y, from.z], [5.0, 0.0, 0.0]);
    d.key(K::ArrowLeft);
    d.value("4");
    let (from, _) = d.app.tool.preview().lines[0];
    close([from.x, from.y, from.z], [5.0, 4.0, 0.0]);
}

/// A click that snapped sits a few pixels from what it picked. With the mouse
/// still, those pixels are no direction: a typed distance has nothing to follow.
#[test]
fn a_snapped_click_is_not_a_direction() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    use egui::Key as K;

    draw_a_box(&mut d);
    let size = d.extents();
    // Picked first: Move alone would take only the corner clicked.
    d.key(K::Space);
    d.click([4.5, 4.0, 3.0]);
    d.letter(K::M, "m");
    let beside_corner = d.pixel([2.0, 2.0, 3.0]) + egui::vec2(-3.0, 0.0);
    d.click_at(beside_corner);
    assert!(d.app.tool.busy(), "the corner picks the box");
    d.frame(vec![]);

    let refused = |d: &mut Driver| {
        d.frame(vec![egui::Event::Text("5".into())]);
        d.key(K::Enter);
        assert!(d.app.error.is_some(), "a distance with no direction");
        assert!(d.app.tool.busy());
        close(d.extents(), size);
        on_the_ground(d, [2.0, 2.0]);
    };
    refused(&mut d);
    d.key(K::ArrowRight);
    refused(&mut d);

    // Moving the mouse gives it one.
    d.hover([12.0, 2.0, 3.0]);
    d.value("5");
    assert!(!d.app.tool.busy());
    on_the_ground(&d, [7.0, 2.0]);
}

#[test]
fn a_click_drops_the_value_being_typed() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };

    d.letter(egui::Key::R, "r");
    d.click([1.0, 1.0, 0.0]);
    d.frame(vec![egui::Event::Text("5".into())]);
    d.click([4.0, 4.0, 0.0]);
    assert!(!d.app.tool.busy(), "the click finished the rectangle");
    assert!(d.app.typed.is_empty());
    d.letter(egui::Key::L, "l");
    assert!(d.app.tool.same_kind(&Tool::line(0.0)));
}

#[test]
fn holding_still_while_navigating_goes_idle() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };

    let m = egui::Modifiers::ALT;
    let from = d.pixel([0.0, 0.0, 0.0]);
    d.hold(m);
    d.frame(vec![egui::Event::PointerMoved(from)]);
    d.frame(vec![egui::Event::PointerButton {
        pos: from,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: m,
    }]);
    d.frame(vec![egui::Event::PointerMoved(
        from + egui::vec2(40.0, 0.0),
    )]);
    // Let what the move itself asked for finish, then nothing happens.
    for _ in 0..5 {
        d.frame(vec![]);
    }
    assert!(
        !d.ctx.has_requested_repaint(),
        "no input, yet the frame asked for another"
    );
}

#[test]
fn the_keyboard_stays_with_the_tools() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    use egui::Key as K;

    // Tab from the view does not park focus and take the tool keys.
    d.key(K::Tab);
    d.frame(vec![]);
    d.letter(K::L, "l");
    assert!(d.app.tool.same_kind(&Tool::line(0.0)));
}

/// With changes unsaved in a project never saved, Buka asks, Simpan opens the file
/// window, and only a real answer goes on to the next window.
#[test]
fn leaving_through_a_save_window() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    use egui::Key as K;
    let dir = std::env::temp_dir().join(format!("wangungis-pergi-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    draw_a_box(&mut d);
    d.key_with(K::O, COMMAND);
    assert_eq!(d.app.leaving, Some(Leaving::Open));
    assert_eq!(d.app.dialog, None, "not before the question");

    // What the Simpan button in that question does.
    d.app.save();
    assert_eq!(d.app.dialog, Some(Dialog::SaveAs));
    d.app.after_save = d.app.leaving.take();
    d.answer_dialog(None);
    assert_eq!(d.app.dialog, None);
    assert!(d.app.unsaved, "cancelled: nothing saved");
    assert_eq!(d.app.after_save, None, "and not going anywhere");

    d.key_with(K::O, COMMAND);
    d.app.save();
    d.app.after_save = d.app.leaving.take();
    d.answer_dialog(Some(&dir.join("pergi.hew")));
    assert!(!d.app.unsaved);
    assert_eq!(d.app.dialog, Some(Dialog::Open), "on to what was asked for");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Ekspor writes what the name asks for, and says why when it cannot.
#[test]
fn export_by_the_name_chosen() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = std::env::temp_dir().join(format!("wangungis-ekspor-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    d.app.export_to(&dir.join("kosong.obj"));
    assert!(d.app.error.is_some(), "nothing to export");
    assert!(!dir.join("kosong.obj").exists());

    draw_a_box(&mut d);
    for name in ["m.obj", "m.glb", "m.stl", "m.3mf", "m.city.json"] {
        d.app.dialog = Some(Dialog::Export("obj"));
        d.answer_dialog(Some(&dir.join(name)));
        assert_eq!(d.app.error, None, "{name}");
        assert!(
            std::fs::metadata(dir.join(name)).unwrap().len() > 0,
            "{name}"
        );
    }
    let city: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("m.city.json")).unwrap()).unwrap();
    assert_eq!(city["type"], "CityJSON");
    assert_eq!(city["CityObjects"].as_object().unwrap().len(), 1);
    let saved_obj = std::fs::read(dir.join("m.obj")).unwrap();
    // A name without an extension gets that of the format chosen.
    d.app.dialog = Some(Dialog::Export("city.json"));
    d.answer_dialog(Some(&dir.join("kota")));
    assert_eq!(d.app.error, None);
    assert!(dir.join("kota.city.json").exists());
    // The file window asked: replacing is fine.
    d.app.export_to(&dir.join("m.obj"));
    assert_eq!(d.app.error, None);
    assert_eq!(std::fs::read(dir.join("m.obj")).unwrap(), saved_obj);

    // No origin, no georeference files.
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert!(
        !names
            .iter()
            .any(|n| n.ends_with(".prj") || n.ends_with(".origin.json"))
    );

    // With one, an OBJ gets both, named after it; CityJSON gets none.
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [434_000.0, 9_312_000.0, 0.0],
    };
    d.app.adopt(Scene::new(Project::new(Some(origin)).unwrap()));
    draw_a_box(&mut d);
    d.app.export_to(&dir.join("g.obj"));
    assert_eq!(d.app.error, None);
    assert!(dir.join("g.prj").exists() && dir.join("g.obj.origin.json").exists());
    d.app.export_to(&dir.join("g.stl"));
    assert!(dir.join("g.stl.origin.json").exists() && dir.join("g.obj.origin.json").exists());
    d.app.export_to(&dir.join("g.city.json"));
    assert!(!dir.join("g.city.prj").exists());
    d.app.export_to(&dir.join("g.gml"));
    assert!(d.app.error.is_none(), "{:?}", d.app.error);
    let gml = std::fs::read_to_string(dir.join("g.gml")).unwrap();
    assert!(gml.contains("<core:CityModel") && !dir.join("g.gml.origin.json").exists());
    // A sidecar that cannot be written is reported, the mesh stays.
    std::fs::create_dir(dir.join("h.prj")).unwrap();
    d.app.export_to(&dir.join("h.obj"));
    assert!(d.app.error.is_some() && d.app.notice.is_none());
    assert!(dir.join("h.obj").exists());
    assert!(d.app.error.as_ref().unwrap().contains("h.prj"));
    assert!(
        dir.join("h.obj.origin.json").exists(),
        "the other sidecar is still tried"
    );

    d.app.export_to(&dir.join("m.dxf"));
    assert!(d.app.error.is_some(), "not a format");
    assert!(!dir.join("m.dxf").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 3D Tiles goes into an empty folder only.
#[test]
fn export_3dtiles_to_an_empty_folder() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("tiles3d");
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [434_000.0, 9_312_000.0, 0.0],
    };
    d.app.adopt(Scene::new(Project::new(Some(origin)).unwrap()));
    draw_a_box(&mut d);
    d.app.dialog = Some(Dialog::Export3dTiles);
    d.answer_dialog(Some(&dir));
    assert_eq!(d.app.error, None);
    assert!(dir.join("tileset.json").exists());
    assert!(dir.join("tiles").join("0_0.glb").exists());
    // Now it is not empty.
    d.app.export_3dtiles_to(&dir);
    assert!(d.app.error.is_some() && d.app.notice.is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The formats window lists every format the app really writes.
#[test]
fn the_formats_window_tells_the_truth() {
    for format in wangungis_io::FORMATS {
        let ext = if format == "cityjson" {
            ".city.json".to_owned()
        } else {
            format!(".{format}")
        };
        assert!(FILE_FORMATS.iter().any(|(_, f, _)| *f == ext), "{format}");
        let offered = |d: &Dialog| matches!(d, Dialog::Export(e) if format!(".{e}") == ext);
        assert!(EXPORTS.iter().any(|(_, d, _)| offered(d)), "{format}");
    }
}

/// Export asks for the format first: every one is on screen with what it holds, a click
/// opens its file window, Cancel and Esc open none.
#[test]
fn export_lists_the_formats_first() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let ctx = d.ctx.clone();
    let open = |d: &mut Driver| {
        d.app.apply(&ctx, Action::Export);
        d.frame(vec![]);
        d.frame(vec![]);
        assert!(d.app.export_open && d.app.dialog.is_none());
    };
    for (name, dialog, what) in EXPORTS {
        open(&mut d);
        assert!(d.text.contains(name) && d.text.contains(t(what)), "{name}");
        let at = center_of(&mut d, name);
        d.click_at(at);
        assert_eq!(d.app.dialog.take(), Some(dialog), "{name}");
        assert!(!d.app.export_open, "{name}");
    }
    open(&mut d);
    d.dump("export");
    let at = center_of(&mut d, t("dialog.cancel"));
    d.click_at(at);
    assert!(!d.app.export_open && d.app.dialog.is_none());
    open(&mut d);
    d.key(egui::Key::Escape);
    d.frame(vec![]);
    assert!(!d.app.export_open && d.app.dialog.is_none());
}

/// The Model check window opens from the menu, counts the solids, and re-checks
/// after an edit while open.
#[test]
fn the_model_check_window_counts_solids_and_follows_edits() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    draw_a_box(&mut d);
    let ctx = d.ctx.clone();
    d.app.apply(&ctx, Action::Validate);
    for _ in 0..3 {
        d.frame(vec![]);
    }
    let status = |problems: usize, checked: usize| tf("validate.status", &[&problems, &checked]);
    assert!(d.text.contains(&status(0, 1)), "{}", d.text);
    assert!(d.text.contains(t("validate.note")), "{}", d.text);
    // A second box while the window is open: the count follows.
    use egui::Key as K;
    d.letter(K::M, "m");
    d.click([4.5, 4.0, 3.0]);
    d.letter(K::C, "c");
    d.key(K::ArrowRight);
    d.hover([10.0, 4.0, 3.0]);
    d.value("7");
    d.frame(vec![]);
    assert!(d.text.contains(&status(0, 2)), "{}", d.text);
    // Another project: the old report goes.
    d.app.adopt(Scene::new(Project::new(None).unwrap()));
    for _ in 0..2 {
        d.frame(vec![]);
    }
    assert!(!d.text.contains(&status(0, 2)), "{}", d.text);
}

/// A LAS of a green roof at 12 m over a 40 x 40 m square, 1 m apart, far from zero.
fn write_roof_las(path: &std::path::Path, wkt_epsg: Option<u32>) {
    use las::{Builder, Color, Point, Writer, point::Format};
    let mut b = Builder::from((1, 4));
    b.point_format = Format::new(7).unwrap();
    for t in [
        &mut b.transforms.x,
        &mut b.transforms.y,
        &mut b.transforms.z,
    ] {
        t.scale = 0.001;
    }
    b.transforms.x.offset = 710_000.0;
    b.transforms.y.offset = 9_316_000.0;
    let mut header = b.into_header().unwrap();
    if let Some(epsg) = wkt_epsg {
        let wkt = format!("PROJCS[\"uji\",AUTHORITY[\"EPSG\",\"{epsg}\"]]");
        header.set_wkt_crs(wkt.into_bytes()).unwrap();
    }
    let mut w = Writer::from_path(path, header).unwrap();
    for y in 0..40 {
        for x in 0..40 {
            w.write_point(Point {
                x: 710_000.0 + f64::from(x),
                y: 9_316_000.0 + f64::from(y),
                z: 12.0,
                gps_time: Some(0.0),
                color: Some(Color::new(0, 60000, 0)),
                // Ground, building and one that has no name.
                classification: las::point::Classification::new(match x {
                    0..20 => 2,
                    20..30 => 6,
                    _ => 200,
                })
                .unwrap(),
                ..Default::default()
            })
            .unwrap();
        }
    }
    w.close().unwrap();
}

/// Frames until the import and the reads behind it have ended.
fn settle_clouds(d: &mut Driver) {
    let start = std::time::Instant::now();
    loop {
        d.frame(vec![]);
        d.frame(vec![]);
        // The first LAS of a new project asks for its CRS: say yes to what it suggests.
        if d.app
            .crs_dialog
            .as_ref()
            .is_some_and(|c| c.pending.is_some())
        {
            d.app.crs_ok();
            assert!(
                d.app.crs_dialog.is_none(),
                "the dialog refused the LAS's own suggestion"
            );
            // The cloud was placed outside a frame: let one plan its reads first.
            continue;
        }
        if d.app.cloud_import.is_none()
            && d.app.cloud_queue.is_empty()
            && !d.app.scene.clouds.busy()
        {
            d.frame(vec![]);
            return;
        }
        assert!(start.elapsed().as_secs() < 60, "the import never ended");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// The pointer out of the view and no marker left, as a marker covers pixels.
fn pointer_away(d: &mut Driver) {
    d.frame(vec![egui::Event::PointerGone]);
    d.key(egui::Key::Escape);
    d.frame(vec![]);
}

fn green_pixels(d: &Driver) -> usize {
    let (_, _, px) = d.pixels();
    // The roof's own color: the view's Y axis is green too.
    px.chunks(4).filter(|p| p[..3] == [0, 234, 0]).count()
}

/// The whole job through the app: import, see it, draw on it, slice it, save it,
/// open it again.
#[test]
fn a_las_from_import_to_reopen() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = std::env::temp_dir().join(format!("wangungis-las-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    d.app.cache_dir = Some(dir.join("cache"));
    let source = dir.join("atap.las");
    write_roof_las(&source, Some(32748));

    // Through the menu's route. A brand-new project takes its origin from the cloud.
    d.app.dialog = Some(Dialog::ImportCloud);
    d.answer_dialog(Some(&source));
    settle_clouds(&mut d);
    assert_eq!(d.app.error, None);
    let origin = d.app.scene.project().origin.expect("taken from the cloud");
    assert_eq!(origin.epsg, 32748);
    assert_eq!(origin.origin, [710_020.0, 9_316_020.0, 0.0]);
    assert!(d.app.unsaved);
    assert!(d.app.notice.as_deref().is_some_and(|n| n.contains("1600")));
    assert_eq!(d.app.scene.clouds.clouds().len(), 1);
    let all = green_pixels(&d);
    assert!(all > 500, "the roof shows: {all}");
    d.dump("awan-1");

    // A footprint on the ground, under the roof: the roof would take the clicks.
    d.app.scene.clouds.snap = false;
    d.letter(K::R, "r");
    d.click([-5.0, -5.0, 0.0]);
    d.hover([-4.0, -4.0, 0.0]);
    d.value("5;4");
    d.app.scene.clouds.snap = true;
    // Pulled up to a point of the roof.
    d.letter(K::P, "p");
    d.click([-2.5, -3.0, 0.0]);
    d.hover([5.0, 5.0, 12.0]);
    let snap = d.app.tool.preview().snap;
    assert!(snap.is_some_and(|h| h.cloud.is_some()), "{snap:?}");
    assert_eq!(snap.map(|h| hit_label(&h)), Some("Titik awan"));
    d.click([5.0, 5.0, 12.0]);
    assert_eq!(d.app.error, None);
    let (_, hi) = d
        .app
        .scene
        .project()
        .tiles
        .values()
        .next()
        .map_or(([0.0; 3], [0.0; 3]), |doc| {
            let m = wangungis_render::TileMesh::from_document(doc).unwrap();
            let (a, b) = m.bounds().unwrap();
            (a.map(f64::from), b.map(f64::from))
        });
    assert!(
        (hi[2] - 12.0).abs() < 0.01,
        "the wall reaches the roof: {hi:?}"
    );

    // The point size shows at once.
    let small = green_pixels(&d);
    let cloud = d.app.scene.clouds.clouds()[0].id;
    d.app.scene.clouds.set_point_size(cloud, 6.0);
    d.frame(vec![]);
    assert!(green_pixels(&d) > small, "bigger points");
    d.app.scene.clouds.set_point_size(cloud, 2.0);
    d.frame(vec![]);

    // Two clicks make a box. What is outside hides, and comes back.
    d.letter(K::Space, " ");
    settle_clouds(&mut d);
    pointer_away(&mut d);
    let full = green_pixels(&d);
    d.letter(K::K, "k");
    d.app.scene.clouds.snap = false;
    d.click([-20.0, -20.0, 12.0]);
    assert!(d.app.tool.busy());
    d.click([0.0, 0.0, 12.0]);
    assert!(!d.app.tool.busy());
    assert_eq!(d.app.error, None);
    d.app.scene.clouds.snap = true;
    // Away from the tool, whose lines cover pixels.
    d.letter(K::Space, " ");
    pointer_away(&mut d);
    let cut = green_pixels(&d);
    d.dump("awan-2-potong");
    assert!(cut < full * 2 / 3, "{cut} of {full}");
    assert!(cut > 0);

    d.app.scene.clouds.slice_on = false;
    d.frame(vec![]);
    assert_eq!(green_pixels(&d), full, "all back");
    d.app.scene.clouds.slice_on = true;
    d.frame(vec![]);

    // Saved with its companion, then opened: the same cloud, the same box.
    let project = dir.join("kota.hew");
    d.app.save_to(&project);
    assert_eq!(d.app.error, None);
    assert!(wangungis_pointcloud::saved_clouds_path(&project).exists());
    let slice = d.app.scene.clouds.slice;
    d.app.new_project();
    d.frame(vec![]);
    assert!(d.app.scene.clouds.is_empty());
    d.app.open_path(&project);
    settle_clouds(&mut d);
    assert_eq!(d.app.error, None);
    assert_eq!(d.app.scene.clouds.clouds().len(), 1);
    assert_eq!(d.app.scene.clouds.slice, slice);
    assert!(d.app.scene.clouds.slice_on);
    assert!(!d.app.unsaved, "opening changes nothing");
    assert!(green_pixels(&d) > 0);

    // Lepas, save: no companion left behind.
    let id = d.app.scene.clouds.clouds()[0].id;
    d.app.remove_cloud(id);
    d.frame(vec![]);
    assert_eq!(green_pixels(&d), 0);
    assert_eq!(d.app.scene.clouds.slice, None, "the box went with it");
    d.app.save_to(&project);
    assert!(!wangungis_pointcloud::saved_clouds_path(&project).exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A LAZ goes the whole way like a LAS: the menu's route, the same points, the cache,
/// and the project opened again.
#[test]
fn a_laz_from_import_to_reopen() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("laz");
    d.app.cache_dir = Some(dir.join("cache"));
    let source = dir.join("atap.LAZ");
    write_roof_las(&source, Some(32748));
    let header = std::fs::read(&source).unwrap();
    assert!(header[104] & 0x80 != 0, "really compressed");

    d.app.dialog = Some(Dialog::ImportCloud);
    d.answer_dialog(Some(&source));
    settle_clouds(&mut d);
    assert_eq!(d.app.error, None);
    let cloud = &d.app.scene.clouds.clouds()[0];
    assert_eq!(cloud.info.points, 1600);
    assert_eq!(cloud.info.classes[&6], 400);
    assert!(green_pixels(&d) > 500, "the roof shows");

    let project = dir.join("kota.hew");
    d.app.save_to(&project);
    d.app.new_project();
    d.frame(vec![]);
    d.app.open_path(&project);
    settle_clouds(&mut d);
    assert_eq!(d.app.error, None);
    assert_eq!(d.app.scene.clouds.clouds()[0].info.points, 1600);
    let caches = std::fs::read_dir(dir.join("cache")).unwrap().count();
    assert_eq!(caches, 1, "the cache is used again");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// What cannot be imported says so and leaves the app running: garbage, a missing
/// file, a CRS that is not the project's, a cancel. A project with work in it keeps
/// its coordinates.
#[test]
fn a_las_that_cannot_come_in() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = std::env::temp_dir().join(format!("wangungis-lasburuk-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    d.app.cache_dir = Some(dir.join("cache"));

    let junk = dir.join("sampah.las");
    std::fs::write(&junk, vec![7u8; 5000]).unwrap();
    d.app.import_cloud(junk.clone());
    settle_clouds(&mut d);
    assert!(d.app.error.is_some(), "garbage");
    assert!(d.app.scene.clouds.is_empty());

    d.app.error = None;
    d.app.import_cloud(dir.join("tidak-ada.las"));
    settle_clouds(&mut d);
    assert!(d.app.error.is_some(), "missing");

    // Work first: the model keeps its coordinates and the cloud comes to it.
    d.app.error = None;
    d.app.clouds_missing.clear();
    draw_a_box(&mut d);
    let saved = d.app.scene.project().save();
    let utm = dir.join("utm48.las");
    write_roof_las(&utm, Some(32748));
    d.app.import_cloud(utm);
    settle_clouds(&mut d);
    assert_eq!(d.app.error, None);
    assert_eq!(d.app.scene.project().origin, None);
    assert_eq!(
        d.app.scene.project().save(),
        saved,
        "the model is untouched"
    );
    assert_eq!(d.app.scene.clouds.frame, [710_020.0, 9_316_020.0, 0.0]);
    assert!(d.app.scene.can_undo());
    assert!(
        d.app
            .notice
            .as_deref()
            .is_some_and(|n| n.contains("origin"))
    );

    // Another zone next to it: reprojected to the first cloud's.
    let other = dir.join("utm49.las");
    write_roof_las(&other, Some(32749));
    d.app.import_cloud(other);
    settle_clouds(&mut d);
    assert_eq!(d.app.error, None);
    assert_eq!(d.app.scene.clouds.clouds().len(), 2);
    let info = &d.app.scene.clouds.clouds()[1].info;
    assert_eq!((info.epsg, info.source_epsg), (Some(32748), Some(32749)));

    // Moving on from the project stops what was under way.
    d.app.error = None;
    let late = dir.join("akhir.las");
    write_roof_las(&late, None);
    d.app.import_cloud(late);
    d.app.new_project();
    settle_clouds(&mut d);
    assert!(d.app.scene.clouds.is_empty());
    assert_eq!(d.app.error, None);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Saved means all of it: a companion file that cannot be written keeps the project
/// marked as changed, so that closing still asks.
#[test]
fn a_companion_that_cannot_be_written_is_not_saved() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = std::env::temp_dir().join(format!("wangungis-pendamping-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    d.app.cache_dir = Some(dir.join("cache"));
    let source = dir.join("atap.las");
    write_roof_las(&source, Some(32748));
    d.app.import_cloud(source);
    settle_clouds(&mut d);
    let project = dir.join("kota.hew");
    // A folder in the companion's place.
    std::fs::create_dir(wangungis_pointcloud::saved_clouds_path(&project)).unwrap();
    d.app.save_to(&project);
    assert!(
        d.app
            .error
            .as_deref()
            .is_some_and(|e| e.contains("point cloud"))
    );
    assert!(d.app.unsaved);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A crash with a cloud in the project: the autosave brings the cloud back too.
#[test]
fn recovery_brings_the_clouds_back() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = std::env::temp_dir().join(format!("wangungis-pulih-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    d.app.cache_dir = Some(dir.join("cache"));
    d.app.autosave = Some(dir.join("autosave.bin"));
    let source = dir.join("atap.las");
    write_roof_las(&source, Some(32748));
    d.app.import_cloud(source);
    settle_clouds(&mut d);
    let frame = d.app.scene.clouds.frame;
    let id = d.app.scene.clouds.clouds()[0].id;
    d.app.scene.clouds.set_point_size(id, 5.0);
    d.app.autosave_stale = true;
    d.app.autosaved_at = -1e9;
    d.frame(vec![]);
    assert!(dir.join("autosave.bin").exists());

    let Some(mut next) = Driver::start() else {
        return;
    };
    next.app.cache_dir = Some(dir.join("cache"));
    next.app.autosave = Some(dir.join("autosave.bin"));
    next.app.recover();
    settle_clouds(&mut next);
    assert_eq!(next.app.error, None);
    assert_eq!(next.app.scene.clouds.clouds().len(), 1);
    assert_eq!(next.app.scene.clouds.frame, frame);
    assert_eq!(next.app.scene.clouds.clouds()[0].point_size, 5.0);
    assert!(next.app.unsaved);

    next.app.drop_autosave();
    assert!(!wangungis_pointcloud::saved_clouds_path(&dir.join("autosave.bin")).exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The next cloud after the last one is removed starts clean: no old box, no old frame.
#[test]
fn a_new_cloud_after_the_last_one_starts_clean() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = std::env::temp_dir().join(format!("wangungis-baru-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    d.app.cache_dir = Some(dir.join("cache"));
    draw_a_box(&mut d);
    let first = dir.join("a.las");
    write_roof_las(&first, None);
    d.app.import_cloud(first);
    settle_clouds(&mut d);
    assert_eq!(d.app.scene.clouds.frame, [710_020.0, 9_316_020.0, 0.0]);
    d.app.scene.clouds.slice = Some(wangungis_pointcloud::Slice {
        min: [0.0; 3],
        max: [1.0; 3],
    });
    d.app.scene.clouds.slice_on = true;
    let id = d.app.scene.clouds.clouds()[0].id;
    d.app.remove_cloud(id);
    assert_eq!(d.app.scene.clouds.frame, [0.0; 3]);
    assert_eq!(d.app.scene.clouds.active_slice(), None);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Using the box tool without changing the box changes nothing to save.
#[test]
fn the_box_tool_alone_changes_nothing() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    d.letter(K::K, "k");
    d.key(K::Escape);
    assert!(!d.app.unsaved);
}

/// Moving a cloud through the app: J, a point of it, a corner of the model. It is
/// saved and undone like any edit, keeps its size and place on reopening, and
/// **Kembalikan posisi** brings it home.
#[test]
fn a_cloud_moved_and_sized_through_the_app() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = std::env::temp_dir().join(format!("wangungis-geser-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    d.app.cache_dir = Some(dir.join("cache"));
    let source = dir.join("atap.las");
    write_roof_las(&source, Some(32748));
    d.app.import_cloud(source);
    settle_clouds(&mut d);
    // A box beside the roof, out of its way.
    d.app.scene.clouds.snap = false;
    d.letter(K::R, "r");
    d.click([30.0, 30.0, 0.0]);
    d.hover([31.0, 31.0, 0.0]);
    d.value("5;4");
    d.letter(K::P, "p");
    d.click([32.5, 32.0, 0.0]);
    d.value("3");
    d.app.scene.clouds.snap = true;
    d.frame(vec![]);
    let project = dir.join("kota.hew");
    d.app.save_to(&project);
    assert!(!d.app.unsaved);
    let id = d.app.scene.clouds.clouds()[0].id;

    d.letter(K::J, "j");
    assert!(d.app.tool.same_kind(&Tool::cloud_move(0.0)));
    d.click([0.0, 0.0, 12.0]);
    assert!(d.app.tool.busy(), "{:?}", d.app.error);
    assert_eq!(d.app.scene.clouds.moving, Some(id));
    d.hover([35.0, 30.0, 3.0]);
    assert!(!d.app.unsaved, "only on its way");
    d.click([35.0, 30.0, 3.0]);
    assert!(!d.app.tool.busy());
    assert_eq!(d.app.error, None);
    assert!(d.app.unsaved);
    let moved = d.app.scene.clouds.offset_of(id).unwrap();
    assert_ne!(moved, [0.0; 3]);
    assert!((moved[2] - (3.0 - 12.0)).abs() < 0.01, "{moved:?}");
    d.frame(vec![]);
    assert!(green_pixels(&d) > 0, "still in view");

    d.key_with(K::Z, COMMAND);
    assert_eq!(d.app.scene.clouds.offset_of(id), Some([0.0; 3]));
    d.key_with(K::Z, COMMAND | egui::Modifiers::SHIFT);
    assert_eq!(d.app.scene.clouds.offset_of(id), Some(moved));

    // Switching tools in the middle of a move, or undoing, puts it back first.
    d.letter(K::J, "j");
    d.click([5.0, 5.0, 12.0]);
    d.hover([20.0, 20.0, 3.0]);
    assert!(d.app.tool.busy());
    d.letter(K::Space, " ");
    assert_eq!(d.app.scene.clouds.offset_of(id), Some(moved));
    assert_eq!(d.app.scene.clouds.moving, None);

    d.app.scene.clouds.set_point_size(id, 4.0);
    d.app.save_to(&project);
    d.app.new_project();
    d.frame(vec![]);
    d.app.open_path(&project);
    settle_clouds(&mut d);
    assert_eq!(d.app.error, None);
    assert!(!d.app.unsaved);
    let c = &d.app.scene.clouds.clouds()[0];
    assert_eq!((c.point_size, c.offset), (4.0, moved));

    let id = c.id;
    d.app.reset_cloud_offset(id);
    assert_eq!(d.app.scene.clouds.offset_of(id), Some([0.0; 3]));
    assert!(d.app.unsaved);
    d.key_with(K::Z, COMMAND);
    assert_eq!(d.app.scene.clouds.offset_of(id), Some(moved), "one undo");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Saving in the middle of a move saves where the cloud was, not where the pointer
/// had it, and the gesture ends there.
#[test]
fn saving_mid_move_keeps_the_cloud_where_it_was() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = std::env::temp_dir().join(format!("wangungis-simpangeser-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    d.app.cache_dir = Some(dir.join("cache"));
    let source = dir.join("atap.las");
    write_roof_las(&source, Some(32748));
    d.app.import_cloud(source);
    settle_clouds(&mut d);
    let id = d.app.scene.clouds.clouds()[0].id;
    let project = dir.join("kota.hew");

    d.letter(K::J, "j");
    d.click([0.0, 0.0, 12.0]);
    d.hover([30.0, 30.0, 0.0]);
    assert_ne!(
        d.app.scene.clouds.offset_of(id),
        Some([0.0; 3]),
        "on its way"
    );
    d.app.save_to(&project);
    assert!(!d.app.tool.busy());
    assert_eq!(d.app.scene.clouds.offset_of(id), Some([0.0; 3]));
    assert_eq!(d.app.scene.clouds.moving, None);
    let file = wangungis_pointcloud::saved_clouds_path(&project);
    let saved: SavedClouds = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved.clouds[0].offset, [0.0; 3]);

    // A companion file edited to somewhere no move could reach: ignored, with a word.
    let mut far = saved;
    far.clouds[0].offset = [1e308, 0.0, 0.0];
    std::fs::write(&file, serde_json::to_vec(&far).unwrap()).unwrap();
    d.app.open_path(&project);
    settle_clouds(&mut d);
    assert_eq!(d.app.scene.clouds.clouds()[0].offset, [0.0; 3]);
    assert!(
        d.app
            .notice
            .as_deref()
            .is_some_and(|n| n.contains("batas proyek"))
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Two clouds, two sizes, through the frame: one growing leaves the other alone.
#[test]
fn each_cloud_sized_on_its_own_in_the_app() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = std::env::temp_dir().join(format!("wangungis-ukuran-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    d.app.cache_dir = Some(dir.join("cache"));
    for name in ["a.las", "b.las"] {
        let source = dir.join(name);
        write_roof_las(&source, Some(32748));
        d.app.import_cloud(source);
    }
    settle_clouds(&mut d);
    let (a, b) = {
        let c = d.app.scene.clouds.clouds();
        (c[0].id, c[1].id)
    };
    d.app.scene.clouds.set_point_size(a, 6.0);
    d.frame(vec![]);
    let sizes: std::collections::BTreeMap<u32, f32> = d
        .app
        .scene
        .clouds
        .draws()
        .iter()
        .map(|x| (x.id, x.point_size))
        .collect();
    assert_eq!(sizes[&a], 6.0);
    assert_eq!(sizes[&b], 2.0);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A project whose companion file names a LAS that went away still opens, and
/// saving does not forget it.
#[test]
fn a_project_whose_las_went_away() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = std::env::temp_dir().join(format!("wangungis-lashilang-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    d.app.cache_dir = Some(dir.join("cache"));
    let source = dir.join("atap.las");
    write_roof_las(&source, Some(32748));
    d.app.import_cloud(source.clone());
    settle_clouds(&mut d);
    let project = dir.join("kota.hew");
    d.app.save_to(&project);
    assert_eq!(d.app.error, None);

    std::fs::remove_file(&source).unwrap();
    d.app.new_project();
    d.app.open_path(&project);
    settle_clouds(&mut d);
    assert!(d.app.error.is_some(), "says so");
    assert!(d.app.scene.clouds.is_empty());
    assert_eq!(d.app.clouds_missing.len(), 1);

    d.app.error = None;
    d.app.save_to(&project);
    let companion = std::fs::read_to_string(wangungis_pointcloud::saved_clouds_path(&project));
    assert!(companion.unwrap().contains("atap.las"), "not forgotten");

    // A damaged companion file: the project opens anyway.
    std::fs::write(wangungis_pointcloud::saved_clouds_path(&project), "{ rusak").unwrap();
    d.app.open_path(&project);
    settle_clouds(&mut d);
    assert!(d.app.error.is_some());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The class list of a cloud: one box per class present, hiding through the app,
/// kept by the project, kept too when the LAS is gone.
#[test]
fn hidden_las_classes_survive_save_and_reopen() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = std::env::temp_dir().join(format!("wangungis-kelas-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    d.app.cache_dir = Some(dir.join("cache"));
    let source = dir.join("atap.las");
    write_roof_las(&source, Some(32748));
    d.app.import_cloud(source.clone());
    settle_clouds(&mut d);
    assert_eq!(d.app.error, None);
    let id = d.app.scene.clouds.clouds()[0].id;
    let present: Vec<u8> = d.app.scene.clouds.clouds()[0]
        .info
        .classes
        .keys()
        .copied()
        .collect();
    assert_eq!(present, [2, 6, 200]);
    assert_eq!(d.app.scene.clouds.clouds()[0].info.classes[&6], 400);
    assert!(
        present
            .iter()
            .all(|&k| d.app.scene.clouds.class_visible(id, k))
    );

    // Open the class list by its header: one box per class, named, with its count.
    let header = d.texts().into_iter().find(|(l, _)| l == t("cloud.classes"));
    d.click_at(header.expect("the header").1.center());
    let labels = d.texts();
    for want in [
        tf("cloud.class_row", &[&class_name(2), &800]),
        tf("cloud.class_row", &[&class_name(6), &400]),
        tf("cloud.class_row", &[&class_name(200), &400]),
    ] {
        assert!(
            labels.iter().any(|(l, _)| *l == want),
            "{want} not in {labels:?}"
        );
    }
    assert_eq!(class_name(6), t("cloud.class.building"));
    assert_eq!(class_name(200), tf("cloud.class_n", &[&200]));

    // A swatch of each class's colour beside it.
    let fills = d.fills();
    for class in [2, 6, 200] {
        let [r, g, b] = class_color(class);
        assert!(
            fills.contains(&egui::Color32::from_rgb(r, g, b)),
            "no swatch for {class}"
        );
    }

    // The colour mode: per cloud, unsaved, not an undo step.
    let mode = |d: &Driver| d.app.scene.clouds.clouds()[0].color_mode;
    assert_eq!(mode(&d), ColorMode::File);
    d.app.unsaved = false;
    let by_class = labels
        .iter()
        .find(|(l, _)| l == t("cloud.color_class"))
        .expect("the mode buttons")
        .1
        .center();
    d.click_at(by_class);
    assert_eq!(mode(&d), ColorMode::Class);
    assert!(d.app.unsaved);
    assert!(!d.app.scene.can_undo());
    let labels = d.texts();

    // Unticking the building class by its label.
    d.app.unsaved = false;
    let building = tf("cloud.class_row", &[&class_name(6), &400]);
    let at = labels
        .iter()
        .find(|(l, _)| *l == building)
        .unwrap()
        .1
        .center();
    d.click_at(at);
    assert!(!d.app.scene.clouds.class_visible(id, 6), "{labels:?}");
    assert!(d.app.scene.clouds.class_visible(id, 2));
    assert!(d.app.unsaved);
    let project = dir.join("kota.hew");
    d.app.save_to(&project);
    assert_eq!(d.app.error, None);

    d.app.new_project();
    d.frame(vec![]);
    d.app.open_path(&project);
    settle_clouds(&mut d);
    assert_eq!(d.app.error, None);
    assert!(!d.app.unsaved, "restoring changes nothing");
    let id = d.app.scene.clouds.clouds()[0].id;
    assert!(!d.app.scene.clouds.class_visible(id, 6));
    assert!(d.app.scene.clouds.class_visible(id, 2));
    assert!(d.app.scene.clouds.class_visible(id, 200));
    assert_eq!(d.app.scene.clouds.clouds()[0].color_mode, ColorMode::Class);

    // The LAS goes away: the companion file still says what was hidden.
    std::fs::remove_file(&source).unwrap();
    d.app.new_project();
    d.app.open_path(&project);
    settle_clouds(&mut d);
    assert_eq!(d.app.clouds_missing.len(), 1);
    assert_eq!(d.app.clouds_missing[0].hidden_classes, [6]);
    d.app.error = None;
    d.app.save_to(&project);
    let companion = std::fs::read_to_string(wangungis_pointcloud::saved_clouds_path(&project));
    let saved: wangungis_pointcloud::SavedClouds =
        serde_json::from_str(&companion.unwrap()).unwrap();
    assert_eq!(saved.clouds[0].hidden_classes, [6]);
    assert_eq!(saved.clouds[0].color_mode, ColorMode::Class);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The real thing, when a sample is at hand: `WANGUNGIS_LAS_SAMPLE=<file>`. Times the
/// import, the first picture, frames while orbiting and picks, and prints memory.
#[test]
#[ignore]
fn real_las_numbers() {
    use std::time::{Duration, Instant};
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let Some(sample) = std::env::var_os("WANGUNGIS_LAS_SAMPLE") else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("wangungis-lasnyata-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    d.app.cache_dir = Some(dir.clone());
    let rss = || {
        let out = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &std::process::id().to_string()])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse::<u64>()
            .unwrap_or(0)
            / 1024
    };
    println!("rss before: {} MB", rss());

    let t = Instant::now();
    d.app.import_cloud(sample.clone().into());
    while d.app.cloud_import.is_some() {
        d.frame(vec![]);
        std::thread::sleep(Duration::from_millis(5));
    }
    println!(
        "import: {:.2} s, rss {} MB",
        t.elapsed().as_secs_f64(),
        rss()
    );
    assert_eq!(d.app.error, None);
    d.frame(vec![]);
    d.frame(vec![]);

    let t = Instant::now();
    settle_clouds(&mut d);
    println!(
        "first full view settled: {:.2} s",
        t.elapsed().as_secs_f64()
    );
    let drawn = |d: &Driver| {
        d.app
            .scene
            .clouds
            .draws()
            .iter()
            .map(|x| u64::from(x.count))
            .sum::<u64>()
    };
    let held = |d: &Driver| {
        d.app
            .scene
            .clouds
            .clouds()
            .iter()
            .map(|c| c.held_points())
            .sum::<u64>()
    };
    println!(
        "full view: {} drawn, {} held, rss {} MB",
        drawn(&d),
        held(&d),
        rss()
    );
    d.dump("real-1-penuh");

    // Reopening from the cache.
    let source: std::path::PathBuf = sample.into();
    let saved = d.app.scene.clouds.clouds().len();
    let t = Instant::now();
    d.app.new_project();
    d.app.import_cloud(source);
    settle_clouds(&mut d);
    println!("from the cache: {:.2} s", t.elapsed().as_secs_f64());
    assert_eq!(d.app.scene.clouds.clouds().len(), saved);

    // Orbit: frame times with the camera moving, read back so that the GPU's work counts.
    let mut times = Vec::new();
    for i in 0..60 {
        d.app.orbit.yaw += 0.03;
        d.app.camera_moved();
        let t = Instant::now();
        d.frame(vec![]);
        d.pixels();
        times.push(t.elapsed().as_secs_f64() * 1000.0);
        let _ = i;
    }
    times.sort_by(f64::total_cmp);
    println!(
        "orbit full view: median {:.1} ms, worst {:.1} ms, {} drawn",
        times[30],
        times[59],
        drawn(&d)
    );

    // Zoom in on one spot: more points come in, within the budget.
    d.app.orbit.distance /= 12.0;
    d.app.camera_moved();
    settle_clouds(&mut d);
    println!(
        "zoomed in: {} drawn, {} held, rss {} MB",
        drawn(&d),
        held(&d),
        rss()
    );
    d.dump("real-2-dekat");

    let cloud_snap = |d: &mut Driver, count: u32| {
        let mut worst = 0.0f64;
        let mut hits = 0;
        let mut total = 0.0;
        for i in 0..count {
            let f = f64::from(i) / f64::from(count) * 6.0;
            let ray = inference::PickRay {
                origin: Point3::new(
                    d.app.orbit.eye()[0],
                    d.app.orbit.eye()[1],
                    d.app.orbit.eye()[2],
                ),
                direction: {
                    let (_, dir) = d.app.orbit.ray(
                        400.0 + 50.0 * f.sin() as f32,
                        300.0 + 50.0 * f.cos() as f32,
                        800.0,
                        600.0,
                    );
                    Vec3::new(dir[0], dir[1], dir[2])
                },
            };
            let t = Instant::now();
            let hit = d.app.scene.clouds.pick(
                [ray.origin.x, ray.origin.y, ray.origin.z],
                [ray.direction.x, ray.direction.y, ray.direction.z],
                0.008,
            );
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            worst = worst.max(ms);
            total += ms;
            hits += usize::from(hit.is_some());
        }
        (total / f64::from(count), worst, hits)
    };
    let (mean, worst, hits) = cloud_snap(&mut d, 60);
    println!("pick: mean {mean:.2} ms, worst {worst:.2} ms, {hits} of 60 hit");

    // One building's worth, by the box.
    let (lo, hi) = d.app.scene.clouds.bounds().unwrap();
    d.app.scene.clouds.slice = Some(wangungis_pointcloud::Slice {
        min: [-50.0, -50.0, lo[2]],
        max: [50.0, 50.0, hi[2]],
    });
    d.app.scene.clouds.slice_on = true;
    let t = Instant::now();
    d.frame(vec![]);
    println!(
        "slice on, one frame: {:.1} ms",
        t.elapsed().as_secs_f64() * 1000.0
    );
    settle_clouds(&mut d);
    println!("sliced: {} drawn, {} held", drawn(&d), held(&d));
    d.dump("real-3-potong");
    let t = Instant::now();
    d.app.scene.clouds.slice_on = false;
    d.frame(vec![]);
    println!(
        "slice off, one frame: {:.1} ms",
        t.elapsed().as_secs_f64() * 1000.0
    );
    println!("rss end: {} MB", rss());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Uji asap step 18: a guide shows, in its own color, and says so.
#[test]
fn a_guide_is_seen_and_announced() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let guide_pixels = |d: &Driver| {
        let want = theme::of(egui::Theme::Light)
            .guide
            .map(|c| (c * 255.0) as i32);
        let (_, _, px) = d.pixels();
        px.chunks(4)
            .filter(|p| (0..3).all(|k| (i32::from(p[k]) - want[k]).abs() < 50))
            .count()
    };
    draw_a_box(&mut d);
    assert_eq!(guide_pixels(&d), 0);
    d.letter(K::T, "t");
    assert!(d.app.tool.hint().contains("tepi"), "{}", d.app.tool.hint());
    d.click([4.5, 2.0, 0.0]);
    d.hover([9.0, 1.0, 0.0]);
    let m = d.app.tool.measure().unwrap();
    assert!((m - 1.0).abs() < 0.05, "measured square to the edge: {m}");
    d.value("3");
    d.frame(vec![]);
    d.dump("18-guide");
    assert_eq!(d.app.scene.guide_lines().len(), 1);
    assert!(
        d.app
            .notice
            .as_deref()
            .is_some_and(|n| n.contains("Panduan")),
        "{:?}",
        d.app.notice
    );
    assert!(guide_pixels(&d) > 200, "{}", guide_pixels(&d));
}

/// Uji asap step 19: a line straight out of a wall, by the arrow keys and by an
/// angle, and Follow Me along it.
#[test]
fn a_rod_out_of_a_wall() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    draw_a_box(&mut d);
    // Close enough that a click on the wall stays clear of its edges.
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.frame(vec![]);
    d.letter(K::R, "r");
    d.click([4.0, 2.0, 1.0]);
    d.hover([4.5, 2.0, 1.5]);
    d.value("1;1");
    d.letter(K::L, "l");
    d.click([4.5, 2.0, 1.5]);
    d.key(K::ArrowDown);
    assert!(d.app.tool.hint().contains("tegak lurus"));
    d.hover([4.5, 1.0, 1.5]);
    d.value("4");
    d.key(K::Escape);
    d.dump("19-line");
    d.app.switch_tool(Tool::follow_me);
    d.click([4.8, 2.0, 1.8]);
    assert_eq!(d.app.tool.preview().lines.len(), 4, "the square is picked");
    d.click([4.5, -1.0, 1.5]);
    assert_eq!(d.app.error, None);
    d.dump("19-rod");
    let (lo, _) = d.app.bounds().unwrap();
    close(lo, [2.0, -2.0, 0.0]);

    // Up the Z axis, then 30° off X.
    d.app.undo();
    d.letter(K::L, "l");
    d.click([9.0, 9.0, 0.0]);
    d.key(K::ArrowUp);
    d.hover([9.0, 9.0, 1.0]);
    d.value("2");
    d.key(K::Escape);
    d.click([10.0, 9.0, 0.0]);
    d.hover([12.0, 10.0, 0.0]);
    d.value("30d");
    assert!(d.app.tool.hint().contains("30°"), "{}", d.app.tool.hint());
    d.hover([12.0, 10.0, 0.0]);
    d.value("2");
    assert_eq!(d.app.error, None);
}

/// The Roof tool through the app: the letters pick the kind instead of a tool,
/// a click on the top and a typed height make a gable, one undo takes it back.
#[test]
fn roof_tool_makes_a_gable_and_undo_restores() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    draw_a_box(&mut d);
    let roof = |d: &Driver| {
        let doc = &d.app.scene.project().tiles[&TileKey::ORIGIN];
        let o = doc.visible_object_ids()[0];
        doc.attr_get(&kernel::AttrTarget::Entity(kernel::EntityRef::Object(o)))
            .ok()
            .flatten()
            .and_then(|dict| dict.get(wangungis_scene::NS)?.get("roof").cloned())
    };
    let before = d.counts();
    d.app.switch_tool(Tool::roof);
    d.letter(K::H, "h");
    assert_eq!(d.app.tool.roof_kind(), Some(wangungis_tools::RoofKind::Hip));
    d.letter(K::M, "m");
    assert_eq!(
        d.app.tool.roof_kind(),
        Some(wangungis_tools::RoofKind::Mansard)
    );
    d.letter(K::G, "g");
    assert_eq!(
        d.app.tool.roof_kind(),
        Some(wangungis_tools::RoofKind::Gable)
    );
    assert!(
        d.app.tool.hint().contains("Pelana"),
        "{}",
        d.app.tool.hint()
    );
    d.click([4.5, 4.0, 3.0]);
    assert!(d.app.tool.busy(), "the top is picked");
    d.value("2");
    assert_eq!(solids(&d), 1);
    assert_eq!(roof(&d), Some(kernel::AttrValue::Text("gable".into())));
    d.dump("roof-gable");
    d.app.undo();
    assert_eq!(roof(&d), None);
    assert_eq!(d.counts(), before);
}

/// The Window tool through the app: taken from the toolbar, a click on a wall
/// and a typed size make one window, which CityJSON says; a door beside it; each
/// size is remembered when the tool is taken again.
#[test]
fn a_window_through_the_app() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    draw_a_box(&mut d);
    let before = d.counts();
    let button = d.button(t("toolbar.window")).center();
    d.click_at(button);
    assert!(d.app.tool.same_kind(&Tool::window(0.0)));
    d.click([3.5, 2.0, 1.5]);
    assert_eq!(d.app.error, None);
    d.value("0,8;1,2;0,9;0,15");
    let typed = d.app.tool.opening_spec().unwrap();
    assert_eq!((typed.width, typed.depth), (0.8, 0.15));

    let dir = temp_dir("jendela");
    let target = dir.join("m.city.json");
    d.app.export_to(&target);
    assert_eq!(d.app.error, None);
    let city: serde_json::Value = serde_json::from_slice(&std::fs::read(&target).unwrap()).unwrap();
    let windows = city["CityObjects"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|o| o["geometry"].as_array().into_iter().flatten())
        .flat_map(|g| g["semantics"]["surfaces"].as_array().into_iter().flatten())
        .filter(|s| s["type"] == "Window")
        .count();
    assert_eq!(windows, 1, "{city}");

    d.app.switch_tool(Tool::door);
    let door = d.app.tool.opening_spec().unwrap();
    assert_eq!((door.width, door.depth), (0.9, 0.1), "the door has its own");
    d.click([6.0, 2.0, 1.0]);
    d.value("0,8;2,0");
    assert_eq!(d.app.error, None);
    let leaf = d.app.tool.opening_spec();
    assert_eq!(leaf.map(|o| (o.width, o.height)), Some((0.8, 2.0)));
    d.app.switch_tool(Tool::window);
    assert_eq!(d.app.tool.opening_spec(), Some(typed));
    d.app.switch_tool(Tool::door);
    assert_eq!(d.app.tool.opening_spec(), leaf);
    d.app.switch_tool(Tool::window);
    assert_eq!(d.app.tool.opening_spec(), Some(typed));
    d.hover([4.75, 2.0, 1.5]);
    assert_eq!(d.app.tool.preview().lines.len(), 4, "{}", d.app.tool.hint());
    d.dump("openings");
    d.shot("openings", SCREEN);
    d.app.undo();
    d.app.undo();
    assert_eq!(d.counts(), before);
}

/// The Facade and component library tools through the app: both from the
/// toolbar, a preset, the outlines under the pointer, a click, undo; frames in
/// every window, a balcony, a column on the ground.
#[test]
fn a_facade_and_components_through_the_app() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    d.letter(K::R, "r");
    d.click([2.0, 2.0, 0.0]);
    d.hover([3.0, 3.0, 0.0]);
    d.value("8;4");
    d.letter(K::P, "p");
    d.click([5.0, 4.0, 0.0]);
    d.value("3");
    let plain = d.counts();
    assert_eq!(plain, (1, 12));

    let button = d.button(t("toolbar.facade")).center();
    d.click_at(button);
    assert!(d.app.tool.same_kind(&facade::facade_tool(0.0)));
    d.frame(vec![]);
    let button = d.button(t("facade.office")).center();
    d.click_at(button);
    assert_eq!(
        d.app.tool.facade_settings(),
        Some((facade::preset(1), false))
    );
    let button = d.button(t("facade.house")).center();
    d.click_at(button);
    assert_eq!(
        d.app.tool.facade_settings(),
        Some((facade::preset(0), false))
    );
    d.hover([4.0, 2.0, 1.0]);
    // Three columns, the middle one behind the door.
    assert_eq!(
        d.app.tool.preview().lines.len(),
        12,
        "{}",
        d.app.tool.hint()
    );
    assert_eq!(
        d.app.tool.hint(),
        tf("tool.hint.facade_plan", &[&1, &3, &1])
    );
    assert_eq!(d.counts(), plain, "hovering changes nothing");
    d.dump("facade-plan");
    d.click([4.0, 2.0, 1.0]);
    assert_eq!(d.app.error, None);
    assert_eq!(d.app.notice, Some(tf("status.facade_made", &[&3, &1])));
    let fronted = d.counts();
    assert!(fronted.1 > plain.1);
    d.app.undo();
    assert_eq!(d.counts(), plain);
    d.app.redo();
    assert_eq!(d.counts(), fronted);

    let button = d.button(t("toolbar.parts")).center();
    d.click_at(button);
    assert!(d.app.tool.same_kind(&facade::parts_tool(0.0)));
    // A frame wants a window, not the bare wall.
    d.hover([4.7, 2.0, 1.5]);
    assert!(d.app.tool.preview().lines.is_empty());
    assert_eq!(
        d.app.tool.hint(),
        tf("error.unsupported", &[&t("error.part_needs_window")])
    );
    d.app.parts.all_openings = true;
    d.app.settings_changed();
    let instances = |d: &Driver| {
        let docs = d.app.scene.project().tiles.values();
        docs.map(|doc| doc.instance_ids().len()).sum::<usize>()
    };
    d.hover([3.4, 2.0, 1.5]);
    assert!(
        !d.app.tool.preview().lines.is_empty(),
        "{}",
        d.app.tool.hint()
    );
    d.click([3.4, 2.0, 1.5]);
    assert_eq!(d.app.error, None);
    assert_eq!(d.app.notice, Some(tf("status.parts_fitted", &[&2])));
    assert_eq!(instances(&d), 2);

    d.app.parts.picked = 2;
    d.app.settings_changed();
    d.hover([4.7, 2.0, 2.6]);
    assert!(
        !d.app.tool.preview().lines.is_empty(),
        "{}",
        d.app.tool.hint()
    );
    d.click([4.7, 2.0, 2.6]);
    assert_eq!(d.app.error, None);
    assert_eq!(instances(&d), 3);

    d.app.parts.picked = 6;
    d.app.settings_changed();
    d.hover([11.0, 1.0, 0.0]);
    assert!(
        !d.app.tool.preview().lines.is_empty(),
        "{}",
        d.app.tool.hint()
    );
    d.click([11.0, 1.0, 0.0]);
    assert_eq!(d.app.error, None);
    assert_eq!(instances(&d), 4);
    let names: Vec<String> = d.app.outline_rows.iter().map(|r| r.name.clone()).collect();
    assert!(names.iter().any(|n| n == t("part.column")), "{names:?}");
    d.dump("components");
    d.shot("components", SCREEN);

    // What was set is there when the tool is taken again.
    d.app.switch_tool(facade::parts_tool);
    assert_eq!(
        d.app.tool.component_settings().unwrap().0.as_str(),
        "column"
    );
    for _ in 0..3 {
        d.app.undo();
    }
    assert_eq!(instances(&d), 0);
    assert_eq!(d.counts(), fronted);
}

/// Entity Info's LOD row and button, and the View menu (smoke step for LODs).
#[test]
fn lower_lods_through_the_app() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    d.letter(K::R, "r");
    d.click([2.0, 2.0, 0.0]);
    d.hover([3.0, 3.0, 0.0]);
    d.value("8;4");
    d.letter(K::P, "p");
    d.click([5.0, 4.0, 0.0]);
    d.value("3");
    d.letter(K::Space, " ");
    d.click([5.0, 2.0, 3.0]);
    d.frame(vec![]);
    d.frame(vec![]);
    assert!(d.text.contains(t("info.lod")), "{}", d.text);
    let lods = |d: &Driver| {
        let (tile, nodes) = d.app.tool.picked_nodes().expect("a building picked");
        d.app.scene.building_lods(tile, nodes[0]).expect("levels")
    };
    assert_eq!(lods(&d).present, [true, false, false], "a box is LOD 1");

    // Nothing below LOD 1: a message, and no change.
    let button = shown_button(&mut d, t("info.make_lods"));
    d.click_at(button);
    assert_eq!(
        d.app.error,
        Some(tf("error.unsupported", &[&t("error.lod_nothing")]))
    );
    assert_eq!(d.counts(), (1, 12));

    let button = d.button(t("toolbar.facade")).center();
    d.click_at(button);
    d.click([4.0, 2.0, 1.0]);
    assert_eq!(d.app.error, None);
    let detailed = d.counts();
    d.letter(K::Space, " ");
    d.click([5.0, 2.0, 3.0]);
    d.frame(vec![]);
    d.frame(vec![]);
    let button = shown_button(&mut d, t("info.make_lods"));
    d.click_at(button);
    assert_eq!(d.app.error, None);
    assert_eq!(d.app.notice, Some(t("status.lods_made").to_owned()));
    assert_eq!(lods(&d).present, [true; 3]);
    assert_eq!(lods(&d).shown, 3);
    assert_eq!(d.counts(), detailed, "one building in sight");
    d.frame(vec![]);
    d.dump("lods");

    let one = shown_button(&mut d, "1");
    d.click_at(one);
    assert_eq!(d.app.error, None);
    assert_eq!(d.app.notice, Some(tf("status.lod_shown", &[&1])));
    assert_eq!(lods(&d).shown, 1);
    assert_eq!(d.counts(), (1, 12), "the block");

    let ctx = d.ctx.clone();
    d.app.apply(&ctx, Action::ShowLod(2));
    d.frame(vec![]);
    assert_eq!(d.counts(), (1, 12));
    assert_eq!(d.app.notice, Some(tf("status.lod_shown", &[&2])));
    d.app.apply(&ctx, Action::ShowLod(0));
    d.frame(vec![]);
    assert_eq!(d.counts(), detailed);
    assert_eq!(d.app.notice, Some(t("status.lod_highest").to_owned()));

    // One step: the box with its windows is left, also from LOD 1.
    d.app.apply(&ctx, Action::ShowLod(1));
    d.app.undo();
    d.frame(vec![]);
    assert_eq!(d.counts(), detailed);
}

/// Where the button named `label` is now: the window it is in moves as its
/// rows change.
fn shown_button(d: &mut Driver, label: &str) -> egui::Pos2 {
    d.buttons.clear();
    d.frame(vec![]);
    d.button(label).center()
}

#[test]
fn delete_a_window_through_the_app() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    draw_a_box(&mut d);
    let plain = d.counts();
    let button = d.button(t("toolbar.window")).center();
    d.click_at(button);
    d.click([3.5, 2.0, 1.5]);
    assert_eq!(d.app.error, None);
    let cut = d.counts();
    assert!(cut.1 > plain.1);

    d.letter(K::Space, " ");
    d.click([3.5, 2.0, 1.5]);
    assert!(d.app.tool.selected_opening().is_some());
    let rows = d.app.entity_rows().unwrap();
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0].1, t("toolbar.window"));
    assert_eq!(rows[1].1, "1.200 m");
    d.key(K::Delete);
    assert_eq!(d.app.error, None);
    assert_eq!(d.counts(), plain);
    assert!(d.app.tool.selected_opening().is_none());
    d.key_with(K::Z, COMMAND);
    assert_eq!(d.counts(), cut);

    // Undo while it is picked lets go of it.
    d.click([3.5, 2.0, 1.5]);
    assert!(d.app.tool.selected_opening().is_some());
    d.key_with(K::Z, COMMAND);
    assert!(d.app.tool.selected_opening().is_none());
    d.key(K::Delete);
    assert_eq!(d.app.error, None);
    assert_eq!(d.counts(), plain);
}

/// The Boolean tool through the app: the letters pick the operation, two clicks
/// join two boxes into one solid, one undo gives both boxes back.
#[test]
fn boolean_tool_joins_two_boxes_and_undo_restores() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    draw_a_box(&mut d);
    // A second box against the east wall of the first.
    d.letter(K::R, "r");
    d.click([7.0, 2.0, 0.0]);
    d.hover([9.0, 4.0, 0.0]);
    d.value("4;4");
    d.letter(K::P, "p");
    d.click([9.0, 4.0, 0.0]);
    d.value("3");
    assert_eq!(solids(&d), 2);
    let before = d.counts();
    d.app.switch_tool(Tool::boolean);
    d.letter(K::S, "s");
    assert_eq!(
        d.app.tool.boolean_op(),
        Some(wangungis_tools::BooleanOp::Subtract)
    );
    d.letter(K::U, "u");
    assert_eq!(
        d.app.tool.boolean_op(),
        Some(wangungis_tools::BooleanOp::Union)
    );
    assert!(
        d.app.tool.hint().contains("gabung"),
        "{}",
        d.app.tool.hint()
    );
    d.click([4.5, 4.0, 3.0]);
    assert!(d.app.tool.busy(), "the first solid is picked");
    d.click([9.0, 4.0, 3.0]);
    assert_eq!(d.app.error, None);
    assert!(!d.app.tool.busy());
    assert_eq!(solids(&d), 1);
    d.dump("boolean-union");
    d.app.undo();
    assert_eq!(d.counts(), before);
}

/// Uji asap step 20 without a big file: a long rectangle, and one past the border
/// of its tile.
#[test]
fn a_second_tile_from_an_empty_project() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    d.letter(K::R, "r");
    d.click([1.0, 1.0, 0.0]);
    d.hover([2.0, 2.0, 0.0]);
    d.value("800;10");
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.frame(vec![]);
    assert_eq!(d.app.tile_count(), 1);
    d.click([790.0, 40.0, 0.0]);
    d.hover([795.0, 45.0, 0.0]);
    d.value("10;10");
    d.frame(vec![]);
    d.dump("20-two-tiles");
    assert_eq!(d.app.tile_count(), 2);
    // A line from the second snaps to a corner of the first, in the other tile.
    d.letter(K::L, "l");
    d.click([790.0, 40.0, 0.0]);
    d.hover([801.0, 11.0, 0.0]);
    let hit = d.app.tool.preview().snap.expect("the corner next door");
    assert_eq!(hit.snap.kind, SnapKind::Endpoint);
}

#[test]
fn the_split_label_counts_what_the_status_bar_counts() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };

    // An edit undone in a new tile leaves an empty document behind.
    d.app.new_project();
    let far = TileKey { i: 3, j: 0 };
    let ground =
        kernel::Plane::from_point_normal(Point3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0))
            .unwrap();
    let c = far.center();
    let (a, b) = (
        Point3::new(c[0], c[1], 0.0),
        Point3::new(c[0] + 5.0, c[1], 0.0),
    );
    d.app.scene.draw(Some(far), ground, &[(a, b)]).unwrap();
    d.frame(vec![]);
    d.app.undo();
    d.frame(vec![]);
    assert_eq!(d.app.stats.len(), 2, "the renderer still knows the tile");
    assert_eq!(d.app.tile_count(), 1);
}

#[test]
fn select_delete_and_group_through_the_app() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    use egui::Key as K;
    draw_a_box(&mut d);
    // A second box, by copying.
    d.letter(K::M, "m");
    d.click([4.5, 4.0, 3.0]);
    d.letter(K::C, "c");
    d.key(K::ArrowRight);
    d.hover([10.0, 4.0, 3.0]);
    d.value("7");
    assert_eq!(d.counts().0, 2);

    // Space, click, Shift + click: both picked.
    d.key(K::Space);
    d.click([4.5, 4.0, 3.0]);
    d.hold(egui::Modifiers::SHIFT);
    d.click([11.5, 4.0, 3.0]);
    d.hold(egui::Modifiers::NONE);
    assert_eq!(d.app.tool.picked_nodes().unwrap().1.len(), 2);

    d.app.on_picked(|s, t, n| s.group(t, n).map(Some));
    assert_eq!(d.app.error, None);
    assert_eq!(d.counts().0, 2, "two solids in one group");

    // The group goes with one Delete, and comes back.
    d.click([4.5, 4.0, 3.0]);
    d.key(K::Delete);
    assert_eq!(d.counts(), (0, 0));
    d.key_with(K::Z, COMMAND);
    assert_eq!(d.counts().0, 2);

    // With a value typed, Backspace edits it instead of deleting.
    d.click([4.5, 4.0, 3.0]);
    d.frame(vec![egui::Event::Text("5".into())]);
    d.key(K::Backspace);
    assert!(d.app.typed.is_empty());
    assert_eq!(d.counts().0, 2);
}

#[test]
fn tag_visibility_through_the_app() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    use egui::Key as K;
    draw_a_box(&mut d);
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.frame(vec![]);
    let shown = d.model_pixels();
    assert!(shown > 1000);

    d.key(K::Space);
    d.click([4.5, 4.0, 3.0]);
    d.app.tag_picked("Bangunan");
    assert_eq!(d.app.error, None);
    assert_eq!(d.counts(), (1, 12));
    assert_eq!(d.app.tag_rows, vec![("Bangunan".to_string(), false, None)]);

    d.app.set_tag_visible("Bangunan", false);
    d.frame(vec![]);
    assert_eq!(d.counts(), (0, 0));
    assert_eq!(d.app.tag_rows, vec![("Bangunan".to_string(), true, None)]);
    assert!(d.model_pixels() < shown / 10);

    d.app.set_tag_visible("Bangunan", true);
    d.frame(vec![]);
    assert_eq!(d.counts(), (1, 12));
    assert!(d.model_pixels() > 1000);
    d.app.undo();
    let (&tile, doc) = d.app.scene.project().tiles.iter().next().unwrap();
    let node = doc.top_level_nodes()[0];
    assert!(
        d.app.scene.project().tiles[&tile]
            .node_tags(node)
            .is_empty()
    );
    assert_eq!(d.counts(), (1, 12));
}

/// The Outliner lists, picks, opens, hides and names, on the same app state.
#[test]
fn outliner_through_the_app() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    draw_a_box(&mut d);
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.frame(vec![]);
    assert_eq!(d.app.outline_rows.len(), 1);
    assert_eq!(d.app.outline_rows[0].kind, "Objek");

    d.key(K::Space);
    d.click([4.5, 4.0, 3.0]);
    d.app.on_picked(|s, t, n| s.group(t, n).map(Some));
    assert_eq!(d.app.outline_rows.len(), 1, "a collapsed group");
    let group = d.app.outline_rows[0].clone();
    assert_eq!((group.kind, group.has_children), ("Grup", true));

    d.app.outline_toggle(group.tile, group.node);
    assert_eq!(d.app.outline_rows.len(), 2);
    let member = d.app.outline_rows[1].clone();
    assert_eq!((member.depth, member.top), (1, group.node));

    // A line inside picks what it sits in, and a double click opens that.
    d.app.outline_pick(member.tile, member.top);
    assert_eq!(
        d.app.tool.picked_nodes(),
        Some((group.tile, vec![group.node]))
    );
    d.app.rename_picked("Rumah");
    assert_eq!(d.app.error, None);
    assert_eq!(d.app.outline_rows[0].name, "Rumah");

    d.app.outline_open(group.tile, group.node);
    assert_eq!(d.app.error, None);
    // Hew reads no name from a group while it is open, so the label is generic.
    assert_eq!(d.app.session_label().as_deref(), Some("Mengedit: Grup"));
    d.app.leave_session();
    assert_eq!(d.app.session_label(), None);

    // Hide and show, in the view too.
    d.frame(vec![]);
    let shown = d.model_pixels();
    assert!(shown > 1000);
    d.app.set_node_visible(group.tile, group.node, false);
    d.frame(vec![]);
    assert!(d.model_pixels() < shown / 10);
    assert!(d.app.outline_rows[0].hidden);
    d.app.set_node_visible(group.tile, group.node, true);
    d.frame(vec![]);
    assert!(d.model_pixels() > 1000);

    // Undo the close, the open, then the name.
    for _ in 0..3 {
        d.app.undo();
    }
    assert_eq!(d.app.outline_rows[0].name, "Grup");
}

/// Puts Indonesian back when the English test ends, panic or not.
struct BackToIndonesian;

impl Drop for BackToIndonesian {
    fn drop(&mut self) {
        wangungis_i18n::set(wangungis_i18n::Lang::Id);
    }
}

/// The hint line follows the language: a rectangle and a Push/Pull in English.
#[test]
fn the_hint_line_reads_english_when_english_is_set() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let _reset = BackToIndonesian;
    use egui::Key as K;

    d.letter(K::R, "r");
    assert!(d.app.tool.hint().contains("Klik sudut pertama"));
    wangungis_i18n::set(wangungis_i18n::Lang::En);
    assert_eq!(d.app.tool.hint(), "Click the first corner.");
    d.click([2.0, 2.0, 0.0]);
    d.hover([3.0, 3.0, 0.0]);
    assert!(d.app.tool.hint().contains("opposite corner"));
    d.value("5;4");
    d.letter(K::P, "p");
    assert!(d.app.tool.hint().starts_with("Click a region or face"));
    d.click([3.5, 3.0, 0.0]);
    assert!(d.app.tool.hint().contains("Click a height"));
    d.value("3");
    assert_eq!(d.counts(), (1, 12));
    // A refused input is worded in English too.
    d.letter(K::P, "p");
    d.app.feed(Input::Typed("3".into()));
    assert_eq!(
        d.app.error.as_deref(),
        Some("Not supported yet: click a face or region first")
    );
    // The picked preset paint follows a switch from the menu, both ways.
    d.app.set_lang(wangungis_i18n::Lang::Id);
    assert_eq!(d.app.paint.as_ref().map(|p| p.name.as_str()), Some("Beton"));
    d.app.set_lang(wangungis_i18n::Lang::En);
    assert_eq!(
        d.app.paint.as_ref().map(|p| p.name.as_str()),
        Some("Concrete")
    );
}

#[test]
fn opening_a_cached_cloud_marks_its_cache_as_recently_used() {
    let dir = std::env::temp_dir().join(format!("wangungis-lru-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("atap.las");
    write_roof_las(&source, None);
    let progress = wangungis_pointcloud::Progress::default();
    let cache = wangungis_pointcloud::cache_path(&source, &dir, None).unwrap();
    super::open_or_import_cloud(&source, &dir, None, &progress).unwrap();

    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(10 * 24 * 3600);
    let f = std::fs::File::options().write(true).open(&cache).unwrap();
    f.set_modified(old).unwrap();
    drop(f);
    super::open_or_import_cloud(&source, &dir, None, &progress).unwrap();

    let modified = std::fs::metadata(&cache).unwrap().modified().unwrap();
    assert!(modified > old + std::time::Duration::from_secs(24 * 3600));
    std::fs::remove_dir_all(dir).unwrap();
}

/// M2: a new project gets its CRS and origin through the dialog, and the status bar
/// reads in them.
#[test]
fn the_crs_dialog_sets_the_origin_of_a_new_project() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    assert_eq!(d.app.scene.project().origin, None);
    d.app.open_crs_dialog();
    d.frame(vec![]);
    let dialog = d.app.crs_dialog.as_mut().expect("the window opened");
    assert!(matches!(dialog.kind, crs::Kind::Edit));
    dialog.set_query("32749");
    dialog.mode = crs::Mode::LatLon;
    dialog.a = "-7.80".into();
    dialog.b = "110.36".into();
    d.frame(vec![]);
    d.app.crs_ok();
    d.frame(vec![]);
    assert!(d.app.crs_dialog.is_none());
    let origin = d.app.scene.project().origin.expect("the origin was set");
    assert_eq!(origin.epsg, 32749);
    assert!((4.0e5..4.8e5).contains(&origin.origin[0]), "{origin:?}");
    assert!(d.text.contains("EPSG:32749"), "{}", d.text);

    // A corner under the pointer reads in E, N, Z and in latitude and longitude.
    d.letter(K::R, "r");
    d.click([2.0, 2.0, 0.0]);
    d.hover([3.0, 3.0, 0.0]);
    d.value("5;4");
    d.hover([2.0, 2.0, 0.0]);
    d.frame(vec![]);
    let want = format!(
        "E {:.3}  N {:.3}  Z 0.000",
        origin.origin[0] + 2.0,
        origin.origin[1] + 2.0
    );
    assert!(d.text.contains(&want), "{want} not in {}", d.text);
    assert!(d.text.contains("°, "), "{}", d.text);

    // Until it is saved, the window can still change it; then it only shows.
    d.app.open_crs_dialog();
    assert!(matches!(
        d.app.crs_dialog.as_ref().map(|c| &c.kind),
        Some(crs::Kind::Edit)
    ));
    d.app.crs_dialog = None;
    let dir = temp_dir("crs-new");
    d.app.save_to(&dir.join("kota.hew"));
    assert_eq!(d.app.error, None);
    assert!(shows_only(&mut d));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Whether the coordinate system window, opened now, only shows.
fn shows_only(d: &mut Driver) -> bool {
    d.app.open_crs_dialog();
    let dialog = d.app.crs_dialog.take().expect("the window opened");
    matches!(dialog.kind, crs::Kind::Show(_))
}

/// Opens the window, chooses `epsg` with `e`, `n` and says OK.
fn give_crs(d: &mut Driver, epsg: u32, e: &str, n: &str) {
    d.app.open_crs_dialog();
    let dialog = d.app.crs_dialog.as_mut().expect("the window opened");
    assert!(matches!(dialog.kind, crs::Kind::Edit));
    dialog.set_query(&epsg.to_string());
    dialog.mode = crs::Mode::EastNorth;
    dialog.a = e.into();
    dialog.b = n.into();
    d.app.crs_ok();
    assert!(d.app.crs_dialog.is_none(), "refused");
    d.frame(vec![]);
}

/// The vertices of tile (0, 0), project-local.
fn points(d: &Driver) -> Vec<[f64; 3]> {
    let doc = &d.app.scene.project().tiles[&TileKey::ORIGIN];
    doc.top_level_nodes()
        .into_iter()
        .flat_map(|n| wangungis_scene::project::node_points(doc, n))
        .map(|p| [p.x, p.y, p.z])
        .collect()
}

/// Without an origin the readout is local metres. A project with work in it takes a
/// CRS from the menu: nothing moves, the status bar reads world coordinates, and the
/// window changes or removes it.
#[test]
fn a_project_with_work_takes_a_crs_and_nothing_moves() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    draw_a_box(&mut d);
    let was = points(&d);
    d.app.unsaved = false;
    d.letter(K::Space, " ");
    d.hover([2.0, 2.0, 0.0]);
    d.frame(vec![]);
    d.letter(K::R, "r");
    d.hover([2.0, 2.0, 0.0]);
    d.frame(vec![]);
    assert!(d.text.contains("x 2.000  y 2.000  z 0.000"), "{}", d.text);

    d.app.open_crs_dialog();
    // A window is laid out on its first frame and drawn on the next.
    d.frame(vec![]);
    d.frame(vec![]);
    assert!(d.text.contains(t("crs.keeps_model")), "{}", d.text);
    assert!(!d.text.contains(t("crs.remove")), "nothing to remove yet");
    d.app.crs_dialog = None;

    give_crs(&mut d, 32749, "434000", "9138000");
    let origin = d.app.scene.project().origin.expect("set");
    assert_eq!(
        (origin.epsg, origin.origin),
        (32749, [434_000.0, 9_138_000.0, 0.0])
    );
    assert_eq!(points(&d), was, "nothing moved");
    assert!(d.app.unsaved);
    d.hover([2.0, 2.0, 0.0]);
    d.frame(vec![]);
    let want = "E 434002.000  N 9138002.000  Z 0.000";
    assert!(d.text.contains(want), "{}", d.text);

    // Change: the window starts with what is set.
    d.app.open_crs_dialog();
    d.frame(vec![]);
    d.frame(vec![]);
    assert!(d.text.contains(t("crs.remove")), "{}", d.text);
    let dialog = d.app.crs_dialog.take().unwrap();
    assert_eq!(
        (dialog.selected, dialog.a.as_str()),
        (Some(32749), "434000")
    );
    give_crs(&mut d, 32748, "710000", "9316000");
    assert_eq!(d.app.scene.project().origin.unwrap().epsg, 32748);

    // Remove, and set again.
    d.app.open_crs_dialog();
    d.frame(vec![]);
    press_button(&mut d, t("crs.remove"));
    assert!(d.app.crs_dialog.is_none());
    assert_eq!(d.app.scene.project().origin, None);
    assert!(d.text.contains(t("status.no_origin")), "{}", d.text);
    give_crs(&mut d, 32749, "434000", "9138000");

    // Undo and redo go on as before, and neither touches the CRS.
    d.app.undo();
    d.app.undo();
    assert_eq!(d.counts(), (0, 0));
    assert_eq!(d.app.scene.project().origin, Some(origin));
    d.app.redo();
    d.app.redo();
    assert_eq!(points(&d), was);
}

/// Saving closes the window to changes, and so does opening a file that has a CRS.
/// Autosave does not, and what it keeps has the CRS.
#[test]
fn a_saved_crs_is_only_shown() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("crs-saved");
    let auto = dir.join("data").join("autosave.bin");
    d.app.autosave = Some(auto.clone());
    draw_a_box(&mut d);
    give_crs(&mut d, 32749, "434000", "9138000");
    let origin = d.app.scene.project().origin;
    d.time += AUTOSAVE_S;
    d.frame(vec![]);
    assert!(auto.exists());
    assert!(!shows_only(&mut d), "an autosave is no save");

    let mut next = Driver::start().expect("a GPU, as before");
    next.app.autosave = Some(auto.clone());
    next.app.recovery = true;
    next.app.recover();
    assert_eq!(next.app.scene.project().origin, origin);
    assert!(shows_only(&mut next));

    let file = dir.join("kota.hew");
    d.app.save_to(&file);
    assert_eq!(d.app.error, None);
    assert!(shows_only(&mut d));
    d.app.new_project();
    d.app.open_path(&file);
    assert_eq!(d.app.scene.project().origin, origin);
    assert!(shows_only(&mut d));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Once data has come in with the CRS, it is only shown: buildings, a layer, a DEM.
#[test]
fn an_import_after_the_crs_closes_it() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("crs-import");
    let footprints = dir.join("bangunan.geojson");
    write_geojson(&footprints);
    let dem = dir.join("medan.tif");
    write_utm_dem(&dem, Some((3072, 32749)));
    for what in ["solids", "layer", "dem"] {
        d.app.new_project();
        draw_a_box(&mut d);
        // Refused before the CRS is there.
        if what == "dem" {
            pick_dem(&mut d, &dem);
            d.app.dem_ok();
        } else {
            pick_footprints(&mut d, &footprints);
            d.app.footprint_ok();
        }
        let e = d.app.error.clone().unwrap_or_default();
        assert!(e.contains("Sistem koordinat proyek"), "{what}: {e}");
        give_crs(&mut d, 32749, "434000", "9138000");
        assert!(!shows_only(&mut d), "{what}: nothing came in yet");
        match what {
            "dem" => {
                pick_dem(&mut d, &dem);
                d.app.dem_ok();
            }
            _ => {
                pick_footprints(&mut d, &footprints);
                let dialog = d.app.footprint_dialog.as_mut().unwrap();
                if what == "layer" {
                    dialog.layer = true;
                }
                d.app.footprint_ok();
            }
        }
        assert_eq!(d.app.error, None, "{what}");
        assert!(shows_only(&mut d), "{what}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Clouds in a project without a CRS kept their coordinates, so they say where the zero
/// point lies: only the CRS is chosen, theirs, and nothing moves, also after reopening.
#[test]
fn a_crs_over_point_clouds_takes_their_zero_point() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("crs-cloud");
    d.app.cache_dir = Some(dir.join("cache"));
    // With a CRS in the LAS, and without one.
    for (name, wkt) in [("utm", Some(32748)), ("bare", None)] {
        d.app.new_project();
        draw_a_box(&mut d);
        let source = dir.join(format!("{name}.las"));
        write_roof_las(&source, wkt);
        d.app.import_cloud(source);
        // Still being read: nothing to choose yet.
        d.app.open_crs_dialog();
        d.frame(vec![]);
        d.frame(vec![]);
        assert!(d.text.contains(t("crs.wait_cloud")), "{}", d.text);
        d.app.crs_dialog = None;
        settle_clouds(&mut d);
        assert_eq!(d.app.error, None, "{name}");
        let frame = d.app.scene.clouds.frame;
        assert_eq!(frame, [710_020.0, 9_316_020.0, 0.0]);
        let was = d.app.scene.clouds.bounds().expect("points");

        d.app.open_crs_dialog();
        d.frame(vec![]);
        d.frame(vec![]);
        assert!(d.text.contains(t("crs.origin_from_clouds")), "{}", d.text);
        let dialog = d.app.crs_dialog.as_mut().unwrap();
        assert_eq!(dialog.fixed, Some([frame[0], frame[1]]));
        assert_eq!(dialog.selected, wkt);
        // Fields typed all the same change nothing.
        dialog.a = "1".into();
        dialog.b = "2".into();
        if wkt.is_some() {
            dialog.set_query("32749");
            assert!(dialog.resolve().is_err(), "another CRS would move them");
            d.frame(vec![]);
            assert!(
                d.text.contains(&tf("crs.err_cloud", &[&32748])),
                "{}",
                d.text
            );
        }
        d.app.crs_dialog.as_mut().unwrap().set_query("32748");
        d.app.crs_ok();
        d.frame(vec![]);
        let origin = d.app.scene.project().origin.expect("set");
        assert_eq!((origin.epsg, origin.origin), (32748, frame));
        assert_eq!(d.app.scene.clouds.bounds(), Some(was), "{name}");

        let project = dir.join(format!("{name}.hew"));
        d.app.save_to(&project);
        assert_eq!(d.app.error, None);
        d.app.new_project();
        d.app.open_path(&project);
        settle_clouds(&mut d);
        assert_eq!(d.app.error, None);
        assert_eq!(d.app.scene.project().origin, Some(origin));
        assert_eq!(d.app.scene.clouds.frame, frame);
        assert_eq!(d.app.scene.clouds.bounds(), Some(was), "{name}: reopened");
    }
    // A cloud that comes while the window is open waits for it, then takes its CRS.
    d.app.new_project();
    draw_a_box(&mut d);
    d.app.open_crs_dialog();
    d.app.import_cloud(dir.join("utm.las"));
    assert!(d.app.cloud_import.is_none() && d.app.cloud_queue.len() == 1);
    let dialog = d.app.crs_dialog.as_mut().unwrap();
    dialog.set_query("32749");
    dialog.mode = crs::Mode::EastNorth;
    dialog.a = "100000".into();
    dialog.b = "9316000".into();
    d.app.crs_ok();
    settle_clouds(&mut d);
    assert_eq!(d.app.error, None);
    assert_eq!(d.app.scene.project().origin.unwrap().epsg, 32749);
    assert_eq!(d.app.scene.clouds.clouds()[0].info.epsg, Some(32749));

    // A window answered after something came in that it does not know of.
    d.app.new_project();
    draw_a_box(&mut d);
    d.app.import_cloud(dir.join("bare.las"));
    settle_clouds(&mut d);
    d.app.open_crs_dialog();
    let mut early = d.app.crs_dialog.take().unwrap();
    early.set_query("32748");
    let asked = early.resolve().unwrap();
    d.app.import_cloud(dir.join("utm.las"));
    settle_clouds(&mut d);
    d.app.accept_crs(early, asked);
    assert_eq!(d.app.scene.project().origin, None, "the window was stale");
    let now = d.app.crs_dialog.take().expect("as things stand now");
    assert_eq!(now.required, Some(32748));
    // A cloud whose file is gone does not say what it is in.
    let project = dir.join("hilang.hew");
    d.app.save_to(&project);
    std::fs::remove_file(dir.join("bare.las")).unwrap();
    d.app.open_path(&project);
    settle_clouds(&mut d);
    assert_eq!(d.app.clouds_missing.len(), 1);
    d.app.open_crs_dialog();
    d.frame(vec![]);
    d.frame(vec![]);
    assert!(d.text.contains(t("crs.cloud_missing")), "{}", d.text);

    // A cloud that comes in after the CRS closes it.
    d.app.new_project();
    draw_a_box(&mut d);
    give_crs(&mut d, 32748, "710000", "9316000");
    let source = dir.join("utm.las");
    d.app.import_cloud(source);
    settle_clouds(&mut d);
    assert_eq!(d.app.error, None);
    assert!(shows_only(&mut d));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A first LAS no longer makes the origin silently: it asks, holding the cloud.
#[test]
fn a_first_las_asks_for_the_crs() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = std::env::temp_dir().join(format!("wangungis-crs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    d.app.cache_dir = Some(dir.join("cache"));
    let wait = |d: &mut Driver| {
        let start = std::time::Instant::now();
        while d.app.crs_dialog.is_none() {
            d.frame(vec![]);
            assert!(start.elapsed().as_secs() < 60, "no dialog");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        d.frame(vec![]);
    };

    let source = dir.join("atap.las");
    write_roof_las(&source, Some(32748));
    d.app.import_cloud(source.clone());
    wait(&mut d);
    assert_eq!(d.app.scene.project().origin, None);
    assert!(d.app.scene.clouds.is_empty(), "held back");
    {
        let dialog = d.app.crs_dialog.as_ref().unwrap();
        assert_eq!(dialog.selected, Some(32748));
        assert_eq!(
            (dialog.a.as_str(), dialog.b.as_str()),
            ("710020", "9316020")
        );
        assert_eq!(dialog.mode, crs::Mode::EastNorth);
    }
    // The LAS's own: the project begins there and the cloud comes in.
    d.app.crs_dialog.as_mut().unwrap().selected = Some(32748);
    d.app.crs_ok();
    settle_clouds(&mut d);
    let origin = d.app.scene.project().origin.unwrap();
    assert_eq!(origin.epsg, 32748);
    assert_eq!(origin.origin, [710_020.0, 9_316_020.0, 0.0]);
    assert_eq!(d.app.scene.clouds.clouds().len(), 1);
    assert_eq!(d.app.scene.clouds.frame, origin.origin);

    // Cancel: nothing comes in, and a notice says so.
    d.app.new_project();
    d.app.import_cloud(source.clone());
    wait(&mut d);
    let dialog = d.app.crs_dialog.take().unwrap();
    d.app.cancel_crs(&dialog);
    assert!(d.app.scene.clouds.is_empty());
    assert_eq!(d.app.scene.project().origin, None);
    assert!(d.app.notice.is_some());

    // A LAS without a CRS: nothing chosen, and OK has nothing to take.
    d.app.new_project();
    let bare = dir.join("bare.las");
    write_roof_las(&bare, None);
    d.app.import_cloud(bare);
    wait(&mut d);
    assert_eq!(d.app.crs_dialog.as_ref().unwrap().selected, None);
    d.app.crs_ok();
    assert!(d.app.crs_dialog.is_some());
    d.app.crs_dialog.as_mut().unwrap().set_query("32748");
    d.app.crs_ok();
    settle_clouds(&mut d);
    assert_eq!(d.app.scene.project().origin.unwrap().epsg, 32748);
    assert_eq!(d.app.scene.clouds.clouds().len(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A LAS whose CRS cannot be built is refused before any window opens, with the
/// reason. Geographic and feet ones are not: they are reprojected.
#[test]
fn a_las_with_an_unusable_crs_is_refused_up_front() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = std::env::temp_dir().join(format!("wangungis-crsno-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    d.app.cache_dir = Some(dir.join("cache"));
    let source = dir.join("e65000.las");
    write_roof_las(&source, Some(65_000));
    d.app.import_cloud(source);
    settle_clouds(&mut d);
    assert!(d.app.crs_dialog.is_none(), "no dead end");
    let e = d.app.error.as_deref().unwrap_or_default();
    assert!(e.contains("e65000.las"), "{e:?}");
    assert!(d.app.scene.clouds.is_empty());
    assert_eq!(d.app.scene.project().origin, None);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A LAS of 40 x 40 points, 2.7 m apart, at 12 m, in longitude and latitude around
/// Yogyakarta (110.36 E, 7.81 S).
fn write_geo_las(path: &std::path::Path) {
    use las::{Builder, Color, Point, Writer, point::Format};
    let mut b = Builder::from((1, 4));
    b.point_format = Format::new(7).unwrap();
    b.transforms.x.scale = 1e-7;
    b.transforms.y.scale = 1e-7;
    b.transforms.z.scale = 0.001;
    b.transforms.x.offset = 110.0;
    b.transforms.y.offset = -8.0;
    let mut header = b.into_header().unwrap();
    let wkt = "GEOGCS[\"WGS 84\",DATUM[\"WGS_1984\",SPHEROID[\"WGS 84\",6378137,298.257223563]],PRIMEM[\"Greenwich\",0],UNIT[\"degree\",0.0174532925199433],AUTHORITY[\"EPSG\",\"4326\"]]";
    header.set_wkt_crs(wkt.as_bytes().to_vec()).unwrap();
    let mut w = Writer::from_path(path, header).unwrap();
    for j in 0..40 {
        for i in 0..40 {
            w.write_point(Point {
                x: 110.36 + f64::from(i) * 2.5e-5,
                y: -7.81 + f64::from(j) * 2.5e-5,
                z: 12.0,
                gps_time: Some(0.0),
                color: Some(Color::new(0, 60000, 0)),
                ..Default::default()
            })
            .unwrap();
        }
    }
    w.close().unwrap();
}

/// M3: a LAS in degrees begins a project in UTM, and its points land where they belong.
#[test]
fn a_geographic_las_begins_a_utm_project() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = std::env::temp_dir().join(format!("wangungis-geo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    d.app.cache_dir = Some(dir.join("cache"));
    let source = dir.join("yogya.las");
    write_geo_las(&source);
    d.app.import_cloud(source);
    let start = std::time::Instant::now();
    while d.app.crs_dialog.is_none() {
        d.frame(vec![]);
        assert!(start.elapsed().as_secs() < 60, "no dialog");
    }
    d.frame(vec![]);
    assert_eq!(d.app.error, None);
    assert!(d.app.scene.clouds.is_empty(), "held back");
    {
        let dialog = d.app.crs_dialog.as_ref().unwrap();
        assert_eq!(dialog.selected, Some(32749));
        assert_eq!(dialog.mode, crs::Mode::LatLon);
    }
    d.app.crs_ok();
    settle_clouds(&mut d);
    assert_eq!(d.app.error, None);
    let origin = d.app.scene.project().origin.expect("begun by the dialog");
    assert_eq!(origin.epsg, 32749);
    assert_eq!(d.app.scene.clouds.clouds().len(), 1);
    let info = &d.app.scene.clouds.clouds()[0].info;
    assert_eq!((info.epsg, info.source_epsg), (Some(32749), Some(4326)));
    let notice = d.app.notice.clone().unwrap_or_default();
    assert!(
        notice.contains("4326") && notice.contains("32749"),
        "{notice}"
    );

    // The point of the 21st column and 21st row, looked at from straight above.
    let mut want = [[110.36 + 20.0 * 2.5e-5, -7.81 + 20.0 * 2.5e-5]];
    wangungis_geo::Transformer::new(
        &wangungis_geo::Crs::wgs84(),
        &wangungis_geo::Crs::from_epsg(32749).unwrap(),
    )
    .transform(&mut want)
    .unwrap();
    let local = [want[0][0] - origin.origin[0], want[0][1] - origin.origin[1]];
    let (_, hit) = d
        .app
        .scene
        .clouds
        .pick([local[0], local[1], 100.0], [0.0, 0.0, -1.0], 0.01)
        .expect("a point under the ray");
    let miss = (hit[0] - local[0]).hypot(hit[1] - local[1]);
    assert!(miss < 0.05, "{miss} m off: {hit:?} vs {local:?}");
    assert!(
        (hit[2] - 12.0).abs() < 0.05,
        "heights are unchanged: {hit:?}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// M3: a project with an origin takes a LAS in another CRS, reprojected, and one with
/// work but no origin has no CRS to reproject to, so a LAS in degrees is refused.
#[test]
fn a_las_in_another_crs_is_reprojected_or_refused_by_the_project() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = std::env::temp_dir().join(format!("wangungis-reproj-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    d.app.cache_dir = Some(dir.join("cache"));

    // Origin in zone 48, LAS in zone 49: no refusal, and the notice names both.
    let begun = ProjectOrigin {
        epsg: 32748,
        origin: [500_000.0, 9_300_000.0, 0.0],
    };
    d.app.adopt(Scene::new(Project::new(Some(begun)).unwrap()));
    let source = dir.join("atap.las");
    write_roof_las(&source, Some(32749));
    d.app.import_cloud(source);
    settle_clouds(&mut d);
    assert_eq!(d.app.error, None);
    assert!(d.app.crs_dialog.is_none());
    assert_eq!(d.app.scene.clouds.clouds().len(), 1);
    let info = &d.app.scene.clouds.clouds()[0].info;
    assert_eq!((info.epsg, info.source_epsg), (Some(32748), Some(32749)));
    let notice = d.app.notice.clone().unwrap_or_default();
    assert!(
        notice.contains("32749") && notice.contains("32748"),
        "{notice}"
    );
    assert_eq!(d.app.scene.project().origin, Some(begun));

    // Work but no origin: degrees cannot be taken for metres.
    d.app.new_project();
    d.letter(K::R, "r");
    d.click([2.0, 2.0, 0.0]);
    d.hover([3.0, 3.0, 0.0]);
    d.value("5;4");
    let geo = dir.join("yogya.las");
    write_geo_las(&geo);
    d.app.import_cloud(geo);
    settle_clouds(&mut d);
    assert!(d.app.crs_dialog.is_none());
    assert!(d.app.scene.clouds.is_empty());
    let e = d.app.error.as_deref().unwrap_or_default();
    assert!(e.contains("EPSG:4326") && e.contains("yogya.las"), "{e:?}");
    // The same project takes one in metres as before.
    d.app.error = None;
    let bare = dir.join("bare.las");
    write_roof_las(&bare, None);
    d.app.import_cloud(bare);
    settle_clouds(&mut d);
    assert_eq!(d.app.error, None);
    assert_eq!(d.app.scene.clouds.clouds().len(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A queued LAS that cannot start (here: no cache folder) is reported and does not
/// stall the ones behind it; restoring ones are remembered as missing.
#[test]
fn a_cloud_that_cannot_start_does_not_stall_the_queue() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = std::env::temp_dir().join(format!("wangungis-stall-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    d.app.cache_dir = None;
    for name in ["a.las", "b.las"] {
        let source = dir.join(name);
        write_roof_las(&source, None);
        d.app.cloud_queue.push(QueuedCloud {
            source,
            visible: true,
            restoring: true,
            point_size: 2.0,
            offset: [0.0; 3],
            hidden_classes: Vec::new(),
            color_mode: ColorMode::File,
        });
    }
    d.app.next_cloud_import();
    assert!(d.app.cloud_queue.is_empty(), "the queue drained");
    assert!(d.app.cloud_import.is_none());
    assert_eq!(d.app.clouds_missing.len(), 2);
    assert!(d.app.error.is_some());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// One window at a time, and the import queue waits for it and then goes on.
#[test]
fn the_crs_window_holds_the_queue_and_is_not_replaced() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = std::env::temp_dir().join(format!("wangungis-crsq-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    d.app.cache_dir = Some(dir.join("cache"));
    let source = dir.join("atap.las");
    write_roof_las(&source, Some(32748));

    // A window from the menu: a second open does not replace it, imports wait.
    d.app.open_crs_dialog();
    d.app.crs_dialog.as_mut().unwrap().a = "keep".into();
    d.app.open_crs_dialog();
    assert_eq!(d.app.crs_dialog.as_ref().unwrap().a, "keep");
    d.app.import_cloud(source.clone());
    d.frame(vec![]);
    assert!(d.app.cloud_import.is_none() && d.app.cloud_queue.len() == 1);
    // Cancel: the queue goes on, and the LAS asks in its turn.
    let dialog = d.app.crs_dialog.take().unwrap();
    d.app.cancel_crs(&dialog);
    // Nothing is read before the CRS is known: the LAS asks first.
    assert!(d.app.cloud_import.is_none() && d.app.cloud_queue.is_empty());
    assert!(
        d.app.crs_dialog.as_ref().unwrap().pending.is_some(),
        "resumed"
    );
    settle_clouds(&mut d);
    assert_eq!(d.app.scene.project().origin.unwrap().epsg, 32748);
    assert_eq!(d.app.scene.clouds.clouds().len(), 1);

    // While a LAS waits for its answer, the menu cannot open another window.
    d.app.new_project();
    d.app.import_cloud(source);
    let start = std::time::Instant::now();
    while d.app.crs_dialog.is_none() {
        d.frame(vec![]);
        assert!(start.elapsed().as_secs() < 60, "no dialog");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(!d.app.blank_project());
    d.app.open_crs_dialog();
    assert!(d.app.crs_dialog.as_ref().unwrap().pending.is_some());
    std::fs::remove_dir_all(&dir).unwrap();
}

// ------------------------------------------------------------ footprints

/// UTM 49S (EPSG:32749), as QGIS writes it in a `.prj`.
const PRJ_UTM49S: &str = r#"PROJCS["WGS 84 / UTM zone 49S",GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563,AUTHORITY["EPSG","7030"]],AUTHORITY["EPSG","6326"]],PRIMEM["Greenwich",0,AUTHORITY["EPSG","8901"]],UNIT["degree",0.0174532925199433,AUTHORITY["EPSG","9122"]],AUTHORITY["EPSG","4326"]],PROJECTION["Transverse_Mercator"],PARAMETER["latitude_of_origin",0],PARAMETER["central_meridian",111],PARAMETER["scale_factor",0.9996],PARAMETER["false_easting",500000],PARAMETER["false_northing",10000000],UNIT["metre",1,AUTHORITY["EPSG","9001"]],AUTHORITY["EPSG","32749"]]"#;

/// Three squares near Yogyakarta, in WGS 84 (no `crs` member), one of them without a
/// height, and a point that is no building.
fn write_geojson(path: &Path) {
    let square = |lon: f64, lat: f64, props: &str| {
        let d = 0.0002;
        format!(
            r#"{{"type":"Feature","properties":{props},"geometry":{{"type":"Polygon","coordinates":[[[{lon},{lat}],[{},{lat}],[{},{}],[{lon},{}],[{lon},{lat}]]]}}}}"#,
            lon + d,
            lon + d,
            lat + d,
            lat + d
        )
    };
    let text = format!(
        r#"{{"type":"FeatureCollection","features":[{},{},{},{{"type":"Feature","properties":{{}},"geometry":{{"type":"Point","coordinates":[110.37,-7.8]}}}}]}}"#,
        square(
            110.3700,
            -7.8000,
            r#"{"height":9.5,"id":"B1","name":"Balai"}"#
        ),
        square(110.3705, -7.8000, r#"{"height":6,"id":"B2","name":"Pos"}"#),
        square(110.3710, -7.8000, r#"{"id":"B3","name":"Gudang"}"#),
    );
    std::fs::write(path, text).unwrap();
}

/// Corners of the two shapefile buildings, in UTM 49S, clockwise as ESRI wants.
fn shp_squares() -> [[[f64; 2]; 4]; 2] {
    let sq = |x: f64, y: f64, s: f64| [[x, y], [x, y + s], [x + s, y + s], [x + s, y]];
    [
        sq(430_000.0, 9_137_000.0, 20.0),
        sq(430_060.0, 9_137_010.0, 10.0),
    ]
}

/// A shapefile of `shp_squares()` with a `.dbf` (HEIGHT 12 and 6.5, NAME) and, if
/// asked, the `.prj` of UTM 49S. Written by hand: the `shapefile` crate is not a
/// dependency of this one.
fn write_shapefile(dir: &Path, prj: bool) -> PathBuf {
    let squares = shp_squares();
    let be = |v: i32| v.to_be_bytes();
    let le = |v: i32| v.to_le_bytes();
    let mut records = Vec::new();
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for (i, sq) in squares.iter().enumerate() {
        let mut ring: Vec<[f64; 2]> = sq.to_vec();
        ring.push(sq[0]);
        let (mut a, mut b) = ([f64::MAX; 2], [f64::MIN; 2]);
        for p in &ring {
            for k in 0..2 {
                a[k] = a[k].min(p[k]);
                b[k] = b[k].max(p[k]);
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        let mut content = Vec::new();
        content.extend(le(5));
        for v in [a[0], a[1], b[0], b[1]] {
            content.extend(v.to_le_bytes());
        }
        content.extend(le(1));
        content.extend(le(ring.len() as i32));
        content.extend(le(0));
        for p in &ring {
            content.extend(p[0].to_le_bytes());
            content.extend(p[1].to_le_bytes());
        }
        records.extend(be(i as i32 + 1));
        records.extend(be((content.len() / 2) as i32));
        records.extend(content);
    }
    let mut shp = Vec::new();
    shp.extend(be(9994));
    shp.extend([0u8; 20]);
    shp.extend(be(((100 + records.len()) / 2) as i32));
    shp.extend(le(1000));
    shp.extend(le(5));
    for v in [lo[0], lo[1], hi[0], hi[1], 0.0, 0.0, 0.0, 0.0] {
        shp.extend(v.to_le_bytes());
    }
    shp.extend(records);
    let path = dir.join("bangunan.shp");
    std::fs::write(&path, shp).unwrap();

    // HEIGHT numeric (8, 2), NAME character (12).
    let fields = [("HEIGHT", b'N', 8u8, 2u8), ("NAME", b'C', 12, 0)];
    let record_len = 1 + fields.iter().map(|f| usize::from(f.2)).sum::<usize>();
    let mut dbf = vec![0x03, 26, 12, 7];
    dbf.extend((squares.len() as u32).to_le_bytes());
    dbf.extend((32 + 32 * fields.len() as u16 + 1).to_le_bytes());
    dbf.extend((record_len as u16).to_le_bytes());
    dbf.extend([0u8; 20]);
    for (name, kind, len, dec) in fields {
        let mut field = [0u8; 32];
        field[..name.len()].copy_from_slice(name.as_bytes());
        field[11] = kind;
        field[16] = len;
        field[17] = dec;
        dbf.extend(field);
    }
    dbf.push(0x0D);
    for (height, name) in [("   12.00", "Balai"), ("    6.50", "Pos")] {
        dbf.push(b' ');
        dbf.extend(&height.as_bytes()[height.len() - 8..]);
        dbf.extend(format!("{name:<12}").bytes());
    }
    dbf.push(0x1A);
    std::fs::write(dir.join("bangunan.dbf"), dbf).unwrap();
    if prj {
        std::fs::write(dir.join("bangunan.prj"), PRJ_UTM49S).unwrap();
    }
    path
}

/// The menu's route: the file window answers `path`.
fn pick_footprints(d: &mut Driver, path: &Path) {
    d.app.dialog = Some(Dialog::ImportFootprints);
    d.answer_dialog(Some(path));
}

fn solids(d: &Driver) -> usize {
    d.counts().0
}

/// A blank project, a GeoJSON in WGS 84: the window shows what the file holds, the CRS
/// window suggests the UTM zone, and one undo takes every building away.
#[test]
fn geojson_footprints_into_a_blank_project() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("fp-geojson");
    let file = dir.join("bangunan.geojson");
    write_geojson(&file);

    pick_footprints(&mut d, &file);
    assert_eq!(d.app.error, None);
    // A new window takes a frame to measure itself.
    for _ in 0..3 {
        d.frame(vec![]);
    }
    assert!(d.text.contains("bangunan.geojson"), "{}", d.text);
    assert!(d.text.contains("3 poligon bisa diimpor, 1 dilewati"));
    assert!(d.text.contains("EPSG:4326"), "{}", d.text);
    let dialog = d.app.footprint_dialog.as_ref().unwrap();
    assert_eq!(dialog.height_field.as_deref(), Some("height"));
    assert_eq!(dialog.id_field.as_deref(), Some("id"));
    assert!(d.app.modal());
    // Nothing is in the project yet.
    assert_eq!(solids(&d), 0);

    d.app.footprint_ok();
    assert!(d.app.footprint_dialog.is_none());
    // A blank project asks for its CRS first, with the UTM zone of the place.
    let asking = d.app.crs_dialog.as_ref().expect("the CRS window");
    assert!(matches!(asking.pending, Some(crs::Pending::Footprints(_))));
    assert_eq!(asking.selected, Some(32749));
    assert_eq!(asking.mode, crs::Mode::LatLon);
    assert_eq!(solids(&d), 0);
    assert!(d.app.scene.project().origin.is_none());
    for _ in 0..3 {
        d.frame(vec![]);
    }
    assert!(d.text.contains("bangunan.geojson"), "{}", d.text);

    d.app.crs_ok();
    assert!(d.app.crs_dialog.is_none());
    assert_eq!(d.app.error, None);
    let origin = d.app.scene.project().origin.expect("the origin is set");
    assert_eq!(origin.epsg, 32749);
    assert_eq!(origin.origin[2], 0.0);
    assert!(origin.origin[..2].iter().all(|v| v.fract() == 0.0));
    // The middle of the three squares, to the metre.
    let mut mid = [[110.3705 + 0.0001, -7.8 + 0.0001]];
    wangungis_geo::Transformer::new(&Crs::wgs84(), &Crs::from_epsg(32749).unwrap())
        .transform(&mut mid)
        .unwrap();
    // Within the metre the dialog rounds to (its latitude and longitude carry 1e-7 degree).
    assert!(
        (origin.origin[0] - mid[0][0]).abs() <= 1.0,
        "{origin:?} {mid:?}"
    );
    assert!(
        (origin.origin[1] - mid[0][1]).abs() <= 1.0,
        "{origin:?} {mid:?}"
    );
    assert_eq!(solids(&d), 3);
    let said = d.app.notice.clone().unwrap_or_default();
    assert!(
        said.contains("3 bangunan ditambahkan, 1 dilewati"),
        "{said}"
    );
    assert!(said.contains("1 memakai tinggi bawaan"), "{said}");
    assert!(said.contains("1 bukan poligon"), "{said}");
    assert!(d.app.unsaved);
    // Zoom extents on the next frame: every building shows.
    d.frame(vec![]);
    assert!(d.model_pixels() > 200);

    // One step takes all of them away, one redo brings them back.
    d.app.undo();
    d.frame(vec![]);
    assert_eq!(solids(&d), 0);
    d.app.redo();
    d.frame(vec![]);
    assert_eq!(solids(&d), 3);
    // The buildings were placed with it: it only shows.
    d.app.new_project();
    pick_footprints(&mut d, &dir.join("bangunan.geojson"));
    d.app.footprint_ok();
    d.app.crs_ok();
    assert!(shows_only(&mut d));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A project with a CRS takes a shapefile in another CRS without asking, and the
/// buildings land where an independent transform puts them. Entity Info lists what
/// the file said about the one that is selected.
#[test]
fn shapefile_footprints_in_another_crs_and_entity_info() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("fp-shp");
    let file = write_shapefile(&dir, true);

    // The project is in UTM 48S, the file in 49S.
    let utm49 = Crs::from_epsg(32749).unwrap();
    let utm48 = Crs::from_epsg(32748).unwrap();
    let to48 = wangungis_geo::Transformer::new(&utm49, &utm48);
    let squares = shp_squares();
    let mut all: Vec<[f64; 2]> = squares.iter().flatten().copied().collect();
    to48.transform(&mut all).unwrap();
    let centre = [all[0][0].round(), all[0][1].round()];
    let origin = ProjectOrigin {
        epsg: 32748,
        origin: [centre[0], centre[1], 0.0],
    };
    d.app.adopt(Scene::new(Project::new(Some(origin)).unwrap()));

    pick_footprints(&mut d, &file);
    assert_eq!(d.app.error, None);
    for _ in 0..3 {
        d.frame(vec![]);
    }
    assert!(d.text.contains("2 poligon bisa diimpor, 0 dilewati"));
    assert!(d.text.contains("EPSG:32749"), "{}", d.text);
    let dialog = d.app.footprint_dialog.as_mut().unwrap();
    assert_eq!(dialog.height_field.as_deref(), Some("HEIGHT"));
    dialog.id_field = Some("NAME".into());
    d.app.footprint_ok();
    // The project has its CRS: nothing to ask.
    assert!(d.app.crs_dialog.is_none());
    assert_eq!(d.app.error, None);
    assert_eq!(solids(&d), 2);
    assert_eq!(d.app.scene.project().origin, Some(origin));
    let said = d.app.notice.clone().unwrap_or_default();
    assert!(
        said.contains("2 bangunan ditambahkan, 0 dilewati"),
        "{said}"
    );
    d.frame(vec![]);

    // Where they are: the corners moved to 48S by a transform of our own, minus the origin.
    let local: Vec<[f64; 2]> = all
        .iter()
        .map(|p| [p[0] - origin.origin[0], p[1] - origin.origin[1]])
        .collect();
    let (lo, hi) = d.app.bounds().expect("buildings are drawn");
    for k in 0..2 {
        let want_lo = local.iter().map(|p| p[k]).fold(f64::MAX, f64::min);
        let want_hi = local.iter().map(|p| p[k]).fold(f64::MIN, f64::max);
        assert!((lo[k] - want_lo).abs() <= 1e-3, "{k}: {} {want_lo}", lo[k]);
        assert!((hi[k] - want_hi).abs() <= 1e-3, "{k}: {} {want_hi}", hi[k]);
    }
    assert!(
        lo[2].abs() <= 1e-3 && (hi[2] - 12.0).abs() <= 1e-3,
        "{lo:?} {hi:?}"
    );

    // Nothing selected: no panel.
    d.frame(vec![]);
    assert!(!d.text.contains("Info entitas"), "{}", d.text);
    // Select the first building by its roof.
    let roof = [
        local[..4].iter().map(|p| p[0]).sum::<f64>() / 4.0,
        local[..4].iter().map(|p| p[1]).sum::<f64>() / 4.0,
        12.0,
    ];
    d.letter(K::Space, " ");
    d.click(roof);
    assert_eq!(d.app.tool.picked_nodes().map(|p| p.1.len()), Some(1));
    for _ in 0..3 {
        d.frame(vec![]);
    }
    assert!(d.text.contains("Info entitas"), "{}", d.text);
    let rows = d.app.entity_rows().unwrap();
    let row = |k: &str| rows.iter().find(|r| r.0 == k).map(|r| r.1.as_str());
    assert_eq!(row("attr.NAME"), Some("Balai"));
    assert_eq!(row("attr.HEIGHT"), Some("12"));
    assert_eq!(row("id"), Some("Balai"));
    assert_eq!(row("class"), Some("Building"));
    assert_eq!(row("lod"), Some("1"));
    assert_eq!(row("height_m"), Some("12"));
    assert_eq!(row("Permukaan"), Some("1 alas, 4 dinding, 1 atap"));
    assert!(d.text.contains("attr.NAME") && d.text.contains("Balai"));
    // Read-only: looking at it changes nothing.
    assert!(!d.app.scene.can_redo());
    // Two selected: no panel.
    d.hold(egui::Modifiers::SHIFT);
    let second = [
        local[4..].iter().map(|p| p[0]).sum::<f64>() / 4.0,
        local[4..].iter().map(|p| p[1]).sum::<f64>() / 4.0,
        6.5,
    ];
    d.click(second);
    d.hold(egui::Modifiers::NONE);
    assert_eq!(d.app.tool.picked_nodes().map(|p| p.1.len()), Some(2));
    d.frame(vec![]);
    assert!(!d.text.contains("Info entitas"), "{}", d.text);
    assert!(d.app.entity_rows().is_none());
    // Looking and selecting added no step: one undo still takes every building away.
    d.app.undo();
    d.frame(vec![]);
    assert_eq!(solids(&d), 0);
    assert!(!d.app.scene.can_undo());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A shapefile without `.prj`: the window does not let go until an EPSG is chosen, and
/// the origin is the middle of the data in that CRS, to the metre.
#[test]
fn a_shapefile_without_a_crs_waits_for_an_epsg() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("fp-noprj");
    let file = write_shapefile(&dir, false);

    pick_footprints(&mut d, &file);
    assert_eq!(d.app.error, None);
    for _ in 0..3 {
        d.frame(vec![]);
    }
    assert!(d.text.contains("Berkas tidak menyebut CRS"), "{}", d.text);
    // OK does nothing yet: the window stays.
    d.app.footprint_ok();
    assert!(d.app.footprint_dialog.is_some());
    assert!(d.app.crs_dialog.is_none());
    assert_eq!(
        d.app.footprint_dialog.as_ref().unwrap().validate().err(),
        Some(footprint::Problem::Crs)
    );
    // A bad height blocks it too.
    let dialog = d.app.footprint_dialog.as_mut().unwrap();
    dialog.set_query("EPSG:32749");
    assert_eq!(dialog.selected, Some(32749));
    dialog.height_field = None;
    dialog.height_text = "0".into();
    d.app.footprint_ok();
    assert!(d.app.footprint_dialog.is_some());
    // The comma of Indonesian is a decimal mark, and the height is fixed for both.
    let dialog = d.app.footprint_dialog.as_mut().unwrap();
    dialog.height_text = "2,5".into();
    d.app.footprint_ok();
    assert!(d.app.footprint_dialog.is_none());
    d.app.crs_ok();
    assert_eq!(d.app.error, None);
    let origin = d.app.scene.project().origin.unwrap();
    assert_eq!(origin.epsg, 32749);
    // Data from 430000 to 430070 east, 9137000 to 9137020 north.
    assert_eq!(origin.origin, [430_035.0, 9_137_010.0, 0.0]);
    assert_eq!(solids(&d), 2);
    d.frame(vec![]);
    let (_, hi) = d.app.bounds().unwrap();
    assert!((hi[2] - 2.5).abs() <= 1e-3, "{hi:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A DXF in millimeters, without a CRS: the unit is prefilled from the file, the window
/// waits for an EPSG, and the buildings come out scaled to meters.
#[test]
fn dxf_footprints_in_millimeters() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("fp-dxf");
    let file = dir.join("denah.dxf");
    // One closed LWPOLYLINE of 20 m x 10 m, drawn in millimeters, and a LINE.
    let text = "0\nSECTION\n2\nHEADER\n9\n$INSUNITS\n70\n4\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n\
        0\nLWPOLYLINE\n8\nGEDUNG\n90\n4\n70\n1\n10\n430000000\n20\n9137000000\n10\n430020000\n20\n9137000000\n\
        10\n430020000\n20\n9137010000\n10\n430000000\n20\n9137010000\n\
        0\nLINE\n8\n0\n10\n0\n20\n0\n11\n1\n21\n1\n0\nENDSEC\n0\nEOF\n";
    std::fs::write(&file, text).unwrap();

    pick_footprints(&mut d, &file);
    assert_eq!(d.app.error, None);
    for _ in 0..3 {
        d.frame(vec![]);
    }
    assert!(
        d.text.contains("1 poligon bisa diimpor, 1 dilewati"),
        "{}",
        d.text
    );
    assert!(d.text.contains("Berkas tidak menyebut CRS"), "{}", d.text);
    let dialog = d.app.footprint_dialog.as_mut().unwrap();
    assert_eq!(dialog.unit_m, Some(0.001));
    dialog.set_query("EPSG:32749");
    d.app.footprint_ok();
    d.app.crs_ok();
    assert_eq!(d.app.error, None);
    assert_eq!(solids(&d), 1);
    d.frame(vec![]);
    let (lo, hi) = d.app.bounds().unwrap();
    assert!((hi[0] - lo[0] - 20.0).abs() <= 1e-3, "{lo:?} {hi:?}");
    assert!((hi[1] - lo[1] - 10.0).abs() <= 1e-3, "{lo:?} {hi:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The CRS of a first import goes with its undo and comes back with its redo. A CRS
/// that was there before stays, and so does one that other data was converted to.
#[test]
fn undoing_the_first_import_takes_its_crs_out() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("fp-undo-crs");
    let file = dir.join("bangunan.geojson");
    write_geojson(&file);
    let import = |d: &mut Driver| {
        pick_footprints(d, &file);
        d.app.footprint_ok();
    };
    let origin = |d: &Driver| d.app.scene.project().origin;

    import(&mut d);
    d.app.crs_ok();
    assert_eq!(d.app.error, None);
    let (first, made) = (origin(&d).expect("from the file"), solids(&d));
    assert!(made > 0);
    d.app.undo();
    assert_eq!((origin(&d), solids(&d)), (None, 0));
    // One undo too many changes nothing.
    d.app.undo();
    d.app.redo();
    assert_eq!((origin(&d), solids(&d)), (Some(first), made));
    d.app.undo();
    // As empty as a new project: the next import asks again, and brings its own CRS.
    // The undone one cannot come back into it.
    import(&mut d);
    let mut dialog = d.app.crs_dialog.take().expect("asks for the CRS");
    dialog.a = "430000".into();
    dialog.b = "9137000".into();
    dialog.mode = crs::Mode::EastNorth;
    d.app.crs_dialog = Some(dialog);
    d.app.crs_ok();
    let second = origin(&d).expect("from the window");
    assert_ne!(second, first);
    assert_eq!(solids(&d), made);
    assert!(!d.app.scene.can_redo());

    // Also after a save. While the window asks, redo waits; cancelled, it works.
    d.app.save_to(&dir.join("kota.hew"));
    d.app.undo();
    import(&mut d);
    d.app.redo();
    assert_eq!((origin(&d), solids(&d)), (None, 0));
    let asking = d.app.crs_dialog.take().expect("asks for the CRS");
    d.app.cancel_crs(&asking);
    d.app.redo();
    assert_eq!((origin(&d), solids(&d)), (Some(second), made));

    // Work after the undo takes the place of the import: redo brings no CRS.
    d.app.undo();
    draw_a_box(&mut d);
    while d.app.scene.can_undo() {
        d.app.undo();
    }
    while d.app.scene.can_redo() {
        d.app.redo();
    }
    assert_eq!(origin(&d), None);

    // Set in the window first: it is the project's own.
    d.app.new_project();
    give_crs(&mut d, 32749, "430000", "9137000");
    let own = origin(&d);
    import(&mut d);
    assert_eq!(solids(&d), made);
    d.app.undo();
    assert_eq!((origin(&d), solids(&d)), (own, 0));

    // A layer that came in later was converted to the CRS of the first import.
    d.app.new_project();
    import(&mut d);
    d.app.crs_ok();
    pick_footprints(&mut d, &file);
    d.app.footprint_dialog.as_mut().unwrap().layer = true;
    d.app.footprint_ok();
    assert_eq!(d.app.layers.len(), 1);
    d.app.undo();
    assert_eq!((origin(&d), solids(&d)), (Some(first), 0));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Work but no CRS: refused with the reason, nothing added. The same file goes into an
/// empty project. Cancel at the CRS window imports nothing.
#[test]
fn footprints_are_refused_without_a_crs_and_cancel_imports_nothing() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("fp-refuse");
    let file = dir.join("bangunan.geojson");
    write_geojson(&file);

    // (d) Something drawn, no origin.
    d.letter(K::R, "r");
    d.click([2.0, 2.0, 0.0]);
    d.hover([3.0, 3.0, 0.0]);
    d.value("5;4");
    let before = solids(&d);
    pick_footprints(&mut d, &file);
    d.app.footprint_ok();
    assert!(d.app.crs_dialog.is_none() && d.app.footprint_dialog.is_none());
    let e = d.app.error.clone().unwrap_or_default();
    assert!(
        e.contains("bangunan.geojson") && e.contains("belum punya CRS"),
        "{e}"
    );
    assert_eq!(solids(&d), before);
    assert!(d.app.scene.project().origin.is_none());

    // (f) A blank project: cancel at the CRS window.
    d.app.new_project();
    pick_footprints(&mut d, &file);
    d.app.footprint_ok();
    let asking = d.app.crs_dialog.take().expect("the CRS window");
    d.app.cancel_crs(&asking);
    assert!(d.app.crs_dialog.is_none());
    assert_eq!(d.app.notice.as_deref(), Some("Impor dibatalkan."));
    assert_eq!(solids(&d), 0);
    assert!(d.app.scene.project().origin.is_none());
    assert!(!d.app.scene.can_undo() && !d.app.unsaved);
    // Cancel in the footprint window itself, by the path its button takes.
    d.app.notice = None;
    pick_footprints(&mut d, &file);
    assert!(d.app.footprint_dialog.is_some());
    d.app.footprint_cancel();
    assert!(d.app.footprint_dialog.is_none() && d.app.crs_dialog.is_none());
    assert_eq!(d.app.notice.as_deref(), Some("Impor dibatalkan."));
    assert_eq!(solids(&d), 0);
    assert!(d.app.scene.project().origin.is_none());
    // A window at a time: a second file does not replace the first.
    pick_footprints(&mut d, &file);
    let first = d.app.footprint_dialog.as_ref().unwrap().height_text.clone();
    d.app.footprint_dialog.as_mut().unwrap().height_text = "7".into();
    pick_footprints(&mut d, &file);
    assert_ne!(d.app.footprint_dialog.as_ref().unwrap().height_text, first);

    // A file that is not there, or not GeoJSON, is reported and opens nothing.
    d.app.footprint_dialog = None;
    pick_footprints(&mut d, &dir.join("tidak-ada.geojson"));
    assert!(d.app.footprint_dialog.is_none());
    let e = d.app.error.clone().unwrap_or_default();
    assert!(
        e.contains("tidak-ada.geojson") && e.contains("tidak terbaca"),
        "{e}"
    );
    let junk = dir.join("rusak.geojson");
    std::fs::write(&junk, "bukan json").unwrap();
    pick_footprints(&mut d, &junk);
    assert!(d.app.footprint_dialog.is_none());
    let e = d.app.error.clone().unwrap_or_default();
    assert!(
        e.contains("rusak.geojson") && e.contains("bukan GeoJSON"),
        "{e}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The words after an import, in the language of the moment.
#[test]
fn the_footprint_report_counts_by_reason() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _reset = BackToIndonesian;
    assert_eq!(
        footprint::report(5, &[], 0),
        "5 bangunan ditambahkan, 0 dilewati."
    );
    let some = footprint::report(
        2,
        &[
            "footprint.skip_empty",
            "footprint.skip_refused",
            "footprint.skip_empty",
        ],
        1,
    );
    assert!(some.starts_with("2 bangunan ditambahkan, 3 dilewati. 1 memakai tinggi bawaan."));
    assert!(some.contains("2 kosong; 1 ditolak saat dibangun"), "{some}");
    wangungis_i18n::set(wangungis_i18n::Lang::En);
    assert_eq!(
        footprint::report(5, &[], 0),
        "5 buildings added, 0 skipped."
    );
}

/// A LAS queued while the footprint window is open waits for it, so it cannot give the
/// blank project its CRS first; Cancel lets it go on, and OK on a project with a CRS too.
#[test]
fn a_las_waits_for_the_footprint_window() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("fp-las");
    d.app.cache_dir = Some(dir.join("cache"));
    let file = dir.join("bangunan.geojson");
    write_geojson(&file);
    let las = dir.join("atap.las");
    write_roof_las(&las, Some(32748));

    pick_footprints(&mut d, &file);
    d.app.import_cloud(las.clone());
    d.frame(vec![]);
    assert!(d.app.cloud_import.is_none() && d.app.crs_dialog.is_none());
    assert_eq!(d.app.cloud_queue.len(), 1, "held back");
    assert!(d.app.scene.project().origin.is_none());
    // Cancel: the LAS goes on and asks for its CRS in its turn.
    d.app.footprint_cancel();
    assert!(d.app.cloud_queue.is_empty());
    assert!(matches!(
        d.app.crs_dialog.as_ref().and_then(|c| c.pending.as_ref()),
        Some(crs::Pending::Cloud(_))
    ));
    settle_clouds(&mut d);
    assert_eq!(d.app.scene.project().origin.unwrap().epsg, 32748);

    // OK on a project that has its CRS: the footprints go in, the queue goes on.
    d.app.new_project();
    pick_footprints(&mut d, &file);
    d.app.footprint_ok();
    d.app.crs_ok();
    assert_eq!(solids(&d), 3);
    pick_footprints(&mut d, &file);
    d.app.import_cloud(las);
    assert_eq!(d.app.cloud_queue.len(), 1);
    d.app.footprint_ok();
    assert!(d.app.cloud_queue.is_empty(), "the LAS started");
    settle_clouds(&mut d);
    assert_eq!(solids(&d), 6);
    assert_eq!(d.app.scene.clouds.clouds().len(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

// ------------------------------------------------------------ DEM

/// A single-band f32 GeoTIFF of `w` x `h` pixels of `pixel` metres (or degrees), its
/// top-left corner at `corner`, with the given GeoKey (key, value) when there is one.
fn write_dem(
    path: &Path,
    (w, h): (u32, u32),
    pixel: f64,
    corner: [f64; 2],
    key: Option<(u16, u16)>,
    z: impl Fn(u32, u32) -> f32,
) {
    use tiff::encoder::{TiffEncoder, colortype::Gray32Float};
    use tiff::tags::Tag;
    let data: Vec<f32> = (0..h)
        .flat_map(|r| (0..w).map(move |c| (c, r)))
        .map(|(c, r)| z(c, r))
        .collect();
    let mut file = std::fs::File::create(path).unwrap();
    let mut enc = TiffEncoder::new(&mut file).unwrap();
    let mut img = enc.new_image::<Gray32Float>(w, h).unwrap();
    let dir = img.encoder();
    dir.write_tag(Tag::ModelPixelScaleTag, &[pixel, pixel, 0.0][..])
        .unwrap();
    dir.write_tag(
        Tag::ModelTiepointTag,
        &[0.0, 0.0, 0.0, corner[0], corner[1], 0.0][..],
    )
    .unwrap();
    if let Some((k, v)) = key {
        // PixelIsArea, then the CRS key.
        let keys = [1u16, 1, 0, 2, 1025, 0, 1, 1, k, 0, 1, v];
        dir.write_tag(Tag::GeoKeyDirectoryTag, &keys[..]).unwrap();
    }
    img.write_data(&data).unwrap();
}

/// 40 x 30 pixels of 2 m in UTM 49S, rising 0.5 m per column: pixel centres run
/// 430001..430079 east and 9137001..9137059 north.
fn write_utm_dem(path: &Path, key: Option<(u16, u16)>) {
    write_dem(
        path,
        (40, 30),
        2.0,
        [430_000.0, 9_137_060.0],
        key,
        |c, _| 0.5 * c as f32,
    );
}

fn pick_dem(d: &mut Driver, path: &Path) {
    d.app.dialog = Some(Dialog::ImportDem);
    d.answer_dialog(Some(path));
}

/// A blank project, a GeoTIFF in UTM 49S: the window shows the file, the CRS window
/// suggests its code and the middle of the DEM, the terrain lands where the file says,
/// is selectable as Terrain, and one undo takes it away.
#[test]
fn dem_into_a_blank_project() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("dem-blank");
    let file = dir.join("medan.tif");
    write_utm_dem(&file, Some((3072, 32749)));

    pick_dem(&mut d, &file);
    assert_eq!(d.app.error, None);
    for _ in 0..3 {
        d.frame(vec![]);
    }
    assert!(d.text.contains("medan.tif"), "{}", d.text);
    assert!(d.text.contains("40 × 30 piksel"), "{}", d.text);
    assert!(d.text.contains("EPSG:32749"), "{}", d.text);
    // 39 x 29 cells, two triangles each, and a point every 2 m.
    assert!(d.text.contains("Perkiraan 2262 segitiga"), "{}", d.text);
    assert!(d.text.contains("sekitar 2 m"), "{}", d.text);
    assert!(d.app.modal());
    assert_eq!(solids(&d), 0);

    d.app.dem_ok();
    assert!(d.app.dem_dialog.is_none());
    let asking = d.app.crs_dialog.as_ref().expect("the CRS window");
    assert!(matches!(asking.pending, Some(crs::Pending::Dem(_))));
    assert_eq!(asking.selected, Some(32749));
    assert_eq!(asking.mode, crs::Mode::EastNorth);
    assert_eq!(
        (asking.a.as_str(), asking.b.as_str()),
        ("430040", "9137030")
    );
    assert_eq!(solids(&d), 0);
    d.app.crs_ok();
    assert_eq!(d.app.error, None);
    let origin = d.app.scene.project().origin.unwrap();
    assert_eq!(origin.origin, [430_040.0, 9_137_030.0, 0.0]);
    let said = d.app.notice.clone().unwrap_or_default();
    assert!(said.contains("2262 segitiga, 0 bagian ditolak"), "{said}");
    assert_eq!(d.counts().1, 2262);
    d.frame(vec![]);
    assert!(d.model_pixels() > 200);
    let (lo, hi) = d.app.bounds().unwrap();
    for (got, want) in [lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]]
        .into_iter()
        .zip([-39.0, -29.0, 0.0, 39.0, 29.0, 19.5])
    {
        assert!((got - want).abs() <= 1e-3, "{lo:?} {hi:?}");
    }

    // Select it by a vertex (column 20, row 15): Entity Info says Terrain.
    d.letter(K::Space, " ");
    d.click([1.0, -1.0, 10.0]);
    assert_eq!(d.app.tool.picked_nodes().map(|p| p.1.len()), Some(1));
    let rows = d.app.entity_rows().unwrap();
    assert!(rows.iter().any(|r| r.0 == "class" && r.1 == "Terrain"));

    d.app.undo();
    d.frame(vec![]);
    assert_eq!(solids(&d), 0);
    d.app.redo();
    d.frame(vec![]);
    assert_eq!(solids(&d), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A project in UTM 48S takes a DEM in 49S without asking, thinned by the step typed.
/// A file without a CRS waits for an EPSG, and a step that is not a number.
#[test]
fn dem_in_a_project_with_a_crs_and_its_checks() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("dem-crs");
    let utm49 = dir.join("a.TIF");
    write_utm_dem(&utm49, Some((3072, 32749)));
    let bare = dir.join("b.tif");
    write_utm_dem(&bare, None);

    d.app.open_crs_dialog();
    d.app.crs_dialog.as_mut().unwrap().set_query("32748");
    // The place of the DEM in 48S, to the metre.
    let mut place = [[430_040.0, 9_137_030.0]];
    wangungis_geo::Transformer::new(
        &Crs::from_epsg(32749).unwrap(),
        &Crs::from_epsg(32748).unwrap(),
    )
    .transform(&mut place)
    .unwrap();
    d.app.crs_dialog.as_mut().unwrap().a = place[0][0].round().to_string();
    d.app.crs_dialog.as_mut().unwrap().b = place[0][1].round().to_string();
    d.app.crs_ok();
    assert_eq!(d.app.scene.project().origin.unwrap().epsg, 32748);

    pick_dem(&mut d, &utm49);
    d.app.dem_dialog.as_mut().unwrap().step_text = "x".into();
    d.app.dem_ok();
    assert!(d.app.dem_dialog.is_some(), "a bad step keeps the window");
    d.app.dem_dialog.as_mut().unwrap().step_text = "2".into();
    d.app.dem_ok();
    assert!(d.app.dem_dialog.is_none() && d.app.crs_dialog.is_none());
    assert_eq!(d.app.error, None);
    // 20 x 15 cells.
    assert_eq!(d.counts().1, 600);
    let said = d.app.notice.clone().unwrap_or_default();
    assert!(said.contains("600 segitiga"), "{said}");
    d.app.undo();
    assert_eq!(solids(&d), 0);

    // No CRS in the file: the project's is offered, and a code that is not chosen blocks.
    pick_dem(&mut d, &bare);
    assert_eq!(d.app.dem_dialog.as_ref().unwrap().selected, Some(32748));
    d.app.dem_dialog.as_mut().unwrap().selected = None;
    for _ in 0..3 {
        d.frame(vec![]);
    }
    assert!(d.text.contains("Berkas tidak menyebut CRS"), "{}", d.text);
    d.app.dem_ok();
    assert!(d.app.dem_dialog.is_some());
    d.app.dem_dialog.as_mut().unwrap().set_query("32749");
    d.app.dem_ok();
    assert_eq!(d.app.error, None);
    assert_eq!(d.counts().1, 2262);

    // A file that is no GeoTIFF: a red error with the name, no window.
    let junk = dir.join("c.tif");
    std::fs::write(&junk, b"not a tiff").unwrap();
    pick_dem(&mut d, &junk);
    assert!(d.app.dem_dialog.is_none());
    let e = d.app.error.clone().unwrap_or_default();
    assert!(e.contains("c.tif") && e.contains("tidak diimpor"), "{e}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Work but no CRS: refused with the reason. Cancel at either window imports nothing and
/// the LAS that waited goes on.
#[test]
fn dem_is_refused_without_a_crs_and_cancel_imports_nothing() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("dem-refuse");
    let file = dir.join("medan.tif");
    write_utm_dem(&file, Some((3072, 32749)));

    d.letter(K::R, "r");
    d.click([2.0, 2.0, 0.0]);
    d.hover([3.0, 3.0, 0.0]);
    d.value("5;4");
    let before = solids(&d);
    pick_dem(&mut d, &file);
    d.app.dem_ok();
    assert!(d.app.crs_dialog.is_none() && d.app.dem_dialog.is_none());
    let e = d.app.error.clone().unwrap_or_default();
    assert!(
        e.contains("medan.tif") && e.contains("belum punya CRS"),
        "{e}"
    );
    assert_eq!(solids(&d), before);

    // Cancel at the CRS window.
    d.app.new_project();
    pick_dem(&mut d, &file);
    d.app.dem_ok();
    let asking = d.app.crs_dialog.take().expect("the CRS window");
    d.app.cancel_crs(&asking);
    assert_eq!(d.app.notice.as_deref(), Some("Impor dibatalkan."));
    assert!(d.app.scene.project().origin.is_none() && !d.app.unsaved);
    // Cancel in the DEM window; a second file does not replace the window; a LAS waits.
    d.app.notice = None;
    pick_dem(&mut d, &file);
    d.app.dem_dialog.as_mut().unwrap().step_text = "7".into();
    pick_dem(&mut d, &file);
    assert_eq!(d.app.dem_dialog.as_ref().unwrap().step_text, "7");
    let las = dir.join("atap.las");
    write_roof_las(&las, Some(32748));
    d.app.import_cloud(las);
    assert_eq!(d.app.cloud_queue.len(), 1, "held back");
    d.app.dem_cancel();
    assert_eq!(d.app.notice.as_deref(), Some("Impor dibatalkan."));
    assert!(d.app.cloud_queue.is_empty(), "the LAS went on");
    assert!(d.app.dem_dialog.is_none());
    assert_eq!(solids(&d), 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A terrain at the budget (about 500 thousand triangles) renders. The frame time is
/// printed, not asserted: run with
/// `WANGUNGIS_REQUIRE_GPU=1 cargo test --release -p wangungis dem_render -- --ignored --nocapture`.
#[test]
#[ignore = "measurement"]
fn dem_render_cost_at_the_budget() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("dem-big");
    let file = dir.join("besar.tif");
    // 501 x 501 pixels of 1 m: 500 x 500 cells, 500 thousand triangles at step 1.
    write_dem(
        &file,
        (501, 501),
        1.0,
        [430_000.0, 9_137_500.0],
        Some((3072, 32749)),
        |c, r| 20.0 * ((c as f32 / 40.0).sin() + (r as f32 / 55.0).cos()),
    );
    // The read blocks the window: time it on a 4000 x 4000 file (16 million pixels).
    let large = dir.join("luas.tif");
    write_dem(
        &large,
        (4000, 4000),
        1.0,
        [430_000.0, 9_141_000.0],
        None,
        |c, r| (c ^ r) as f32 * 0.01,
    );
    let t = std::time::Instant::now();
    wangungis_io::read_geotiff(&large).unwrap();
    eprintln!("read 4000 x 4000: {:?}", t.elapsed());
    pick_dem(&mut d, &file);
    assert_eq!(d.app.dem_dialog.as_ref().unwrap().step(), Some(1));
    let t = std::time::Instant::now();
    d.app.dem_ok();
    d.app.crs_ok();
    eprintln!("place (terrain + ingest + sync): {:?}", t.elapsed());
    assert_eq!(d.app.error, None);
    assert_eq!(d.counts().1, 500_000);
    let t = std::time::Instant::now();
    d.frame(vec![]);
    eprintln!("first frame with it: {:?}", t.elapsed());
    for _ in 0..3 {
        d.frame(vec![]);
    }
    let t = std::time::Instant::now();
    let n = 20;
    for _ in 0..n {
        d.frame(vec![]);
        d.model_pixels();
    }
    eprintln!("frame + GPU readback, mean of {n}: {:?}", t.elapsed() / n);
    assert!(d.model_pixels() > 200);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Menu actions go through `App::apply` to the same code as the keys and buttons.
#[test]
fn menu_actions_run_the_app_functions() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let _reset = BackToIndonesian;
    let ctx = d.ctx.clone();

    // The egui menu bar is the one drawn without a native menu.
    assert!(!d.app.bar.native());
    assert!(d.text.contains(t("menu.file")) && d.text.contains(t("menu.tools")));
    assert_eq!(d.app.title, "Proyek baru \u{2014} WangunGIS");

    draw_a_box(&mut d);
    d.frame(vec![]);
    assert_eq!(d.app.title, "Proyek baru \u{2022} \u{2014} WangunGIS");
    d.app.apply(&ctx, Action::Undo);
    d.frame(vec![]);
    assert_eq!(
        d.counts(),
        (0, 4),
        "the push/pull is undone, the rectangle stays"
    );
    d.app.apply(&ctx, Action::Redo);
    d.frame(vec![]);
    assert_eq!(d.counts(), (1, 12));

    let line = TOOLS.iter().position(|t| t.0 == "toolbar.line").unwrap();
    d.app.apply(&ctx, Action::Tool(line));
    assert!(d.app.tool.same_kind(&Tool::line(0.0)));

    d.app.apply(&ctx, Action::View(1));
    assert_eq!(
        (d.app.orbit.yaw, d.app.orbit.pitch),
        (camera::VIEWS[1].1, camera::VIEWS[1].2)
    );

    d.app.apply(&ctx, Action::SetLang(wangungis_i18n::Lang::En));
    assert_eq!(wangungis_i18n::current(), wangungis_i18n::Lang::En);

    d.app.apply(&ctx, Action::ProjectCrs);
    assert!(d.app.crs_dialog.is_some());
    // A window that asks something holds the rest back, but not Language or Quit.
    d.app.apply(&ctx, Action::Undo);
    assert_eq!(d.counts(), (1, 12));
    d.app.apply(&ctx, Action::SetLang(wangungis_i18n::Lang::Id));
    assert_eq!(wangungis_i18n::current(), wangungis_i18n::Lang::Id);
}

#[test]
fn new_and_the_cmd_n_key_ask_before_losing_work() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let ctx = d.ctx.clone();
    d.app.apply(&ctx, Action::New);
    assert_eq!(d.app.leaving, None, "a clean project starts over at once");
    draw_a_box(&mut d);
    // Without a native menu the key reaches egui, and goes to the same action.
    d.key_with(egui::Key::N, COMMAND);
    assert_eq!(d.app.leaving, Some(Leaving::New));
    assert_eq!(d.counts(), (1, 12));
    d.app.leaving = None;
    d.app.apply(&ctx, Action::New);
    assert_eq!(d.app.leaving, Some(Leaving::New));
}

/// The OS menu takes Cmd+Z from a text box: Undo must reach the box, not the model.
#[test]
fn a_menu_undo_goes_to_the_focused_text_box() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let ctx = d.ctx.clone();
    draw_a_box(&mut d);
    ctx.memory_mut(|m| m.request_focus(tag_name_id()));
    d.frame(vec![]);
    assert!(ctx.text_edit_focused());
    d.frame(vec![egui::Event::Text("abc".into())]);
    assert_eq!(d.app.tag_name, "abc");
    // Let the box's own history settle on "abc".
    for _ in 0..40 {
        d.frame(vec![]);
    }
    assert!(d.app.menu_state(&ctx).undo && d.app.menu_state(&ctx).redo);
    assert!(!d.app.menu_state(&ctx).delete);
    d.app.apply(&ctx, Action::Undo);
    assert_eq!(d.app.forward.len(), 1);
    d.frame(vec![]);
    assert_eq!(d.app.tag_name, "", "the text box undid");
    assert_eq!(d.counts(), (1, 12), "the model did not");
    assert!(d.app.scene.can_undo());
    d.app.apply(&ctx, Action::Redo);
    d.frame(vec![]);
    assert_eq!(d.app.tag_name, "abc");
    assert_eq!(d.counts(), (1, 12));
    // Cut, Copy and Select All work on the box; Paste asks egui to read the clipboard.
    d.app.apply(&ctx, Action::SelectAll);
    d.app.apply(&ctx, Action::Cut);
    d.frame(vec![]);
    assert_eq!(d.app.tag_name, "");
    // Without a focused box they do nothing to the project.
    ctx.memory_mut(|m| m.surrender_focus(tag_name_id()));
    d.frame(vec![]);
    d.app.apply(&ctx, Action::Cut);
    d.app.apply(&ctx, Action::SelectAll);
    assert!(d.app.forward.is_empty());
    assert_eq!(d.counts(), (1, 12));
}

/// Quit asks like closing the window does, and is the one action a question allows.
#[test]
fn quit_asks_before_losing_work() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let ctx = d.ctx.clone();
    d.app.apply(&ctx, Action::Quit);
    assert!(d.app.closing, "a clean project closes at once");
    d.app.closing = false;

    draw_a_box(&mut d);
    d.app.apply(&ctx, Action::Quit);
    assert!(!d.app.closing);
    assert_eq!(d.app.leaving, Some(Leaving::Close));
    // Quit while that question is open asks again, and does not run anything else.
    d.app.apply(&ctx, Action::Undo);
    assert_eq!(d.counts(), (1, 12));
    d.app.apply(&ctx, Action::Quit);
    assert_eq!(d.app.leaving, Some(Leaving::Close));
    assert!(!d.app.menu_state(&ctx).save && !d.app.menu_state(&ctx).undo);

    // A clean project with a modal window open still quits.
    let mut d2 = Driver::start().unwrap();
    d2.app.apply(&ctx, Action::ProjectCrs);
    assert!(d2.app.modal());
    d2.app.apply(&d2.ctx.clone(), Action::Quit);
    assert!(d2.app.closing);
}

#[test]
fn delete_about_and_the_toolbar_undo_with_a_text_box() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let ctx = d.ctx.clone();
    draw_a_box(&mut d);
    assert!(!d.app.menu_state(&ctx).delete, "nothing picked yet");
    d.key(egui::Key::Space);
    d.click([4.5, 4.0, 3.0]);
    assert!(d.app.menu_state(&ctx).delete);
    d.app.apply(&ctx, Action::Delete);
    d.frame(vec![]);
    assert_eq!(d.counts(), (0, 0));

    d.app.apply(&ctx, Action::About);
    // A window sizes itself on its first frame, and shows on the next.
    for _ in 0..3 {
        d.frame(vec![]);
    }
    assert!(d.app.about_open);
    assert!(d.text.contains(env!("CARGO_PKG_VERSION")), "{}", d.text);
    assert!(d.text.contains("AGPL-3.0-only"));

    // The toolbar's Undo button: a text box has the keyboard, the click takes it
    // away, and the project is what gets undone.
    draw_a_box(&mut d);
    ctx.memory_mut(|m| m.request_focus(tag_name_id()));
    d.frame(vec![]);
    assert!(ctx.text_edit_focused());
    d.click_at(d.button(t("toolbar.undo")).center());
    assert_eq!(d.counts(), (0, 4), "the push/pull is undone");
}

#[test]
fn copy_and_paste_reach_the_focused_text_box() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let ctx = d.ctx.clone();
    ctx.memory_mut(|m| m.request_focus(tag_name_id()));
    d.frame(vec![]);
    d.frame(vec![egui::Event::Text("abc".into())]);
    d.app.apply(&ctx, Action::SelectAll);
    d.app.apply(&ctx, Action::Copy);
    d.frame(vec![]);
    assert_eq!(d.copied, ["abc"], "the box's text went to the clipboard");
    assert_eq!(d.app.tag_name, "abc");
    d.app.apply(&ctx, Action::Paste);
    d.frame(vec![]);
    assert!(
        d.commands.iter().any(|c| c.contains("RequestPaste")),
        "{:?}",
        d.commands
    );
}

/// A gate with the test key and a store in a temp dir. `left`: seconds the stored
/// licence still has (negative: it ran out); `None`: nobody signed in.
fn gated_account(name: &str, left: Option<i64>) -> account::Account {
    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
    use ed25519_dalek::{Signer, SigningKey};
    let sk = SigningKey::from_bytes(&[7u8; 32]);
    let pubkey = B64.encode(sk.verifying_key().to_bytes());
    // Nothing listens on port 9: no test reaches a real server.
    let cfg =
        wangungis_account::Config::parse("http://127.0.0.1:9", &format!("k1:{pubkey}")).unwrap();
    let store = wangungis_account::Store::open_with_file_secrets(temp_dir(name)).unwrap();
    if let Some(left) = left {
        let now = wangungis_account::unix_now() as i64;
        let payload = format!(
            r#"{{"v":1,"kid":"k1","sub":"acc1","dev":"{}","plan":"free","iat":{},"exp":{}}}"#,
            store.device_id().unwrap(),
            now - 60,
            now + left
        );
        let sig = sk.sign(payload.as_bytes()).to_bytes();
        let token = format!("{}.{}", B64.encode(&payload), B64.encode(sig));
        store.set_licence(&token).unwrap();
    }
    account::Account::new(Some(cfg), Ok(store))
}

#[test]
fn without_account_settings_the_app_runs_as_before() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let ctx = d.ctx.clone();
    assert!(!d.text.contains(t("account.lock_title")));
    draw_a_box(&mut d);
    assert_eq!(
        d.app.scene.project().occupied().count(),
        1,
        "modelling works"
    );
    // Help > Account says there is no service.
    d.app.apply(&ctx, Action::Account);
    // A new window shows itself on the second frame.
    d.frame(vec![]);
    d.frame(vec![]);
    assert!(d.app.account.window_open());
    assert!(d.text.contains(t("account.not_configured")), "{}", d.text);
    assert!(!d.text.contains(t("account.lock_title")));
}

#[test]
fn a_missing_or_expired_licence_locks_but_the_project_can_be_saved() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for (name, left) in [("lock-none", None), ("lock-expired", Some(-10))] {
        let Some(mut d) = Driver::start_with(gated_account(name, left)) else {
            return;
        };
        let ctx = d.ctx.clone();
        assert!(d.app.account.locked(), "{name}");
        assert!(
            d.text.contains(t("account.lock_title")),
            "{name}: {}",
            d.text
        );
        assert!(d.text.contains(t("account.consent")), "{name}");
        assert!(d.text.contains(t("account.sign_google")), "{name}");
        assert!(d.text.contains(t("account.sign_github")), "{name}");
        // Nothing to save in an empty project: no footer.
        assert!(!d.text.contains(t("account.keep_data")), "{name}");
        // Modelling is blocked: the tool key and the clicks do nothing.
        d.letter(egui::Key::R, "r");
        d.click([2.0, 2.0, 0.0]);
        assert!(!d.app.tool.busy(), "{name}: no drawing while locked");
        d.app.apply(&ctx, Action::Tool(2));
        assert!(!d.app.tool.same_kind(&Tool::rectangle(0.0)), "{name}");
        d.app.apply(&ctx, Action::Account);
        assert!(!d.app.account.window_open(), "{name}");
        // Saving and exporting still go through, the same way as from the File menu.
        d.app.apply(&ctx, Action::Save);
        assert_eq!(d.app.dialog.take(), Some(Dialog::SaveAs), "{name}");
        d.app.apply(&ctx, Action::Export);
        d.frame(vec![]);
        d.frame(vec![]);
        let at = center_of(&mut d, "glTF (.glb)");
        d.click_at(at);
        assert_eq!(d.app.dialog.take(), Some(Dialog::Export("glb")), "{name}");
        // Esc closes it and leaves the lock.
        d.app.apply(&ctx, Action::Export);
        d.frame(vec![]);
        d.key(egui::Key::Escape);
        d.frame(vec![]);
        assert!(!d.app.export_open && d.app.dialog.is_none(), "{name}");
        assert!(d.app.account.locked(), "{name}");
        // And the account window stays closed under the lock.
        assert!(!d.app.account.window_open(), "{name}");
    }
}

/// The lock screen of a licence that has run out, after a box was drawn.
fn locked_with_a_box(name: &str) -> Option<Driver> {
    let mut d = Driver::start_with(gated_account(name, Some(7 * 86400)))?;
    draw_a_box(&mut d);
    d.app.account.sign_out();
    d.frame(vec![]);
    d.frame(vec![]);
    assert!(d.app.account.locked());
    Some(d)
}

/// The centre of the text `s` on screen.
fn center_of(d: &mut Driver, s: &str) -> egui::Pos2 {
    let all = d.texts();
    all.iter()
        .rev()
        .find(|(t, _)| t == s)
        .unwrap_or_else(|| panic!("no text {s:?} in {all:?}"))
        .1
        .center()
}

#[test]
fn the_lock_footer_shows_when_there_is_work_to_save() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = locked_with_a_box("lock-work") else {
        return;
    };
    for key in ["account.keep_data", "menu.save", "menu.export"] {
        assert!(d.text.contains(t(key)), "{key}: {}", d.text);
    }
    // Save through the real widget.
    let at = center_of(&mut d, t("menu.save"));
    d.click_at(at);
    assert_eq!(d.app.dialog.take(), Some(Dialog::SaveAs));
    let at = center_of(&mut d, t("menu.export"));
    d.click_at(at);
    d.frame(vec![]);
    let at = center_of(&mut d, "CityJSON (.city.json)");
    d.click_at(at);
    assert_eq!(d.app.dialog.take(), Some(Dialog::Export("city.json")));
}

#[test]
fn sign_in_waits_for_the_consent_box() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start_with(gated_account("lock-consent", None)) else {
        return;
    };
    let enabled = |d: &Driver| {
        let find = |label: &str| {
            let hit: Vec<_> = d.buttons.values().filter(|b| b.0 == label).collect();
            assert_eq!(hit.len(), 1, "one button named {label:?}: {:?}", d.buttons);
            hit[0].1
        };
        (
            find(t("account.sign_google")),
            find(t("account.sign_github")),
        )
    };
    assert_eq!(enabled(&d), (false, false), "starts unticked");
    let at = center_of(&mut d, t("account.consent"));
    d.click_at(at);
    d.frame(vec![]);
    assert_eq!(enabled(&d), (true, true), "ticked");
    let at = center_of(&mut d, t("account.consent"));
    d.click_at(at);
    d.frame(vec![]);
    assert_eq!(enabled(&d), (false, false), "unticked again");
}

/// With `WANGUNGIS_UI_SHOT=dir`: the lock screen as PPM pictures, to look at by eye.
#[test]
fn lock_screen_pictures() {
    use wangungis_i18n::Lang;
    if std::env::var_os("WANGUNGIS_UI_SHOT").is_none() {
        return;
    }
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start_with(gated_account("lock-shots", None)) else {
        return;
    };
    let tick = |d: &mut Driver| {
        d.frame(vec![]);
        d.frame(vec![]);
        let at = center_of(d, t("account.consent"));
        d.click_at(at);
    };
    let big = egui::vec2(640.0, 760.0);
    let light = |d: &Driver, on: bool| {
        d.ctx.set_theme(if on {
            egui::Theme::Light
        } else {
            egui::Theme::Dark
        });
    };
    for on in [false, true] {
        let n = if on { "light" } else { "dark" };
        light(&d, on);
        d.shot(&format!("{n}-unticked"), big);
        tick(&mut d);
        d.shot(&format!("{n}-ticked"), big);
        tick(&mut d);
    }
    light(&d, false);
    tick(&mut d);
    d.app.account.fake(true, None);
    d.shot("dark-waiting", big);
    // A failed login over a project with a box in it: the footer shows.
    let Some(mut d) = locked_with_a_box("lock-shots-work") else {
        return;
    };
    d.app.account.fake(
        false,
        Some("Tidak bisa menghubungi server. Coba lagi nanti."),
    );
    d.shot("dark-error-footer", big);
    wangungis_i18n::set(Lang::De);
    d.shot("dark-german", big);
    d.shot("dark-small", egui::vec2(480.0, 420.0));
    wangungis_i18n::set(Lang::Id);
}

#[test]
fn a_device_signed_out_elsewhere_sees_why() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start_with(gated_account("lock-revoked", Some(7 * 86400))) else {
        return;
    };
    assert!(!d.app.account.locked());
    d.app.account.set_status(wangungis_account::Status::Revoked);
    d.frame(vec![]);
    d.frame(vec![]);
    assert!(d.app.account.locked());
    assert!(d.text.contains(t("account.lock_revoked")), "{}", d.text);
}

#[test]
fn a_valid_licence_shows_no_lock_and_the_account_window_has_its_rows() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start_with(gated_account("valid", Some(7 * 86400))) else {
        return;
    };
    let ctx = d.ctx.clone();
    assert_eq!(d.app.account.gate(), account::Gate::Open);
    assert!(!d.text.contains(t("account.lock_title")));
    assert!(!d.text.contains("2 hari"), "no warning");
    draw_a_box(&mut d);
    assert_eq!(d.app.scene.project().occupied().count(), 1);
    d.app.apply(&ctx, Action::Account);
    // A new window shows itself on the second frame.
    d.frame(vec![]);
    d.frame(vec![]);
    for key in [
        "account.plan",
        "account.valid_until",
        "account.devices",
        "account.signout",
    ] {
        assert!(d.text.contains(t(key)), "{key}: {}", d.text);
    }
    assert!(d.text.contains(t("account.export")));
    assert!(d.text.contains(t("account.delete_confirm")));
    // Sign out: the lock screen comes, the window goes.
    d.app.account.sign_out();
    d.frame(vec![]);
    d.frame(vec![]);
    assert!(d.app.account.locked());
    assert!(d.text.contains(t("account.lock_title")));
    assert!(!d.app.account.window_open());
}

#[test]
fn under_two_days_left_warns_in_the_status_bar() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start_with(gated_account("warn", Some(86400 + 3600))) else {
        return;
    };
    assert_eq!(d.app.account.gate(), account::Gate::Warn(2));
    assert!(!d.app.account.locked());
    d.frame(vec![]);
    assert!(
        d.text.contains(&tf("account.expiry_warning", &[&2])),
        "{}",
        d.text
    );
    assert!(!d.text.contains(t("account.lock_title")));
}

#[test]
fn account_data_goes_to_the_file_the_user_picked() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("account-data");
    d.app.account_data = Some(r#"{"email":"a@b.c"}"#.into());
    d.app.dialog = Some(Dialog::AccountData);
    d.answer_dialog(Some(&dir.join("data.json")));
    assert_eq!(d.app.error, None);
    assert_eq!(
        std::fs::read_to_string(dir.join("data.json")).unwrap(),
        r#"{"email":"a@b.c"}"#
    );
    // Cancelled: nothing is kept.
    d.app.account_data = Some("x".into());
    d.app.dialog = Some(Dialog::AccountData);
    d.answer_dialog(None);
    assert_eq!(d.app.account_data, None);
}

/// The toolbar is one row: what does not fit is reached with a mouse wheel.
#[test]
fn a_narrow_window_scrolls_the_toolbar() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Height of the row plus what is above the view, at a width where all fits.
    let view_top = |width: f32| {
        let mut d = Driver::start()?;
        d.screen = egui::vec2(width, 800.0);
        for _ in 0..10 {
            d.frame(vec![]);
        }
        Some(d.app.view_rect.min.y)
    };
    let Some(fitting) = view_top(2000.0) else {
        return;
    };
    for screen in [egui::vec2(500.0, 600.0), SCREEN] {
        let Some(mut d) = Driver::start() else { return };
        d.screen = screen;
        for _ in 0..10 {
            d.frame(vec![]);
        }
        let first = d.button(&with_key(tool_action("toolbar.select"), "toolbar.select"));
        let last = d.button(t("view.iso"));
        assert!(
            last.min.x >= screen.x,
            "{screen}: {last} starts out of sight"
        );
        assert_eq!(first.min.y, last.min.y, "{screen}: one row");
        // The scrollbar takes room of its own, under the buttons.
        assert!(
            d.app.view_rect.min.y >= fitting + 6.0,
            "{screen}: no room for a scrollbar, view at {}",
            d.app.view_rect.min.y
        );
        assert!(d.app.view_rect.min.y < fitting + 20.0, "{screen}: one row");

        d.frame(vec![egui::Event::PointerMoved(egui::pos2(
            250.0,
            first.center().y,
        ))]);
        for _ in 0..5 {
            d.frame(vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -400.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
        for _ in 0..40 {
            d.frame(vec![]);
        }
        let last = d.button(t("view.iso"));
        assert!(
            last.min.x >= 0.0 && last.max.x <= screen.x,
            "{screen}: {last} scrolled into sight"
        );
        d.app.orbit.yaw = 0.0;
        d.click_at(last.center());
        let iso = camera::VIEWS.iter().find(|v| v.0 == "view.iso").unwrap();
        assert_eq!(d.app.orbit.yaw, iso.1, "{screen}: the click lands");
        d.shot(&format!("toolbar-{}", screen.x), screen);
    }
}

/// Presses on the grip of `g` and drags to `to`, without letting go.
fn drag_grip(d: &mut Driver, g: toolbar::Group, to: egui::Pos2) {
    let from = grip(d, g).center();
    d.frame(vec![egui::Event::PointerMoved(from)]);
    d.frame(vec![pointer(from, egui::PointerButton::Primary, true)]);
    d.frame(vec![egui::Event::PointerMoved(
        from + egui::vec2(20.0, 4.0),
    )]);
    d.frame(vec![egui::Event::PointerMoved(to)]);
    d.frame(vec![]);
}

fn drop_at(d: &mut Driver, at: egui::Pos2) {
    d.frame(vec![pointer(at, egui::PointerButton::Primary, false)]);
    // The release draws the old rows; rects of the new ones are read a frame later.
    d.frame(vec![]);
    d.frame(vec![]);
}

fn pointer(pos: egui::Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

fn grip(d: &Driver, g: toolbar::Group) -> egui::Rect {
    d.ctx
        .read_response(toolbar::grip_id(g))
        .expect("the grip is drawn")
        .rect
}

/// Where the "new row" strip is; only while a group is dragged.
fn new_row(d: &Driver) -> egui::Rect {
    d.ctx
        .read_response(toolbar::new_row_id())
        .expect("the new row strip is drawn")
        .rect
}

fn grip_menu(d: &mut Driver, g: toolbar::Group) {
    // The frame after a move still reports the old rects.
    d.frame(vec![]);
    let at = grip(d, g).center();
    d.frame(vec![egui::Event::PointerMoved(at)]);
    d.frame(vec![pointer(at, egui::PointerButton::Secondary, true)]);
    d.frame(vec![pointer(at, egui::PointerButton::Secondary, false)]);
    d.frame(vec![]);
}

fn dragging(d: &Driver) -> bool {
    egui::DragAndDrop::has_any_payload(&d.ctx)
}

#[test]
fn a_toolbar_group_moves_to_a_new_row() {
    use toolbar::Group as G;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("toolbar");
    let file = dir.join("data").join("toolbar");
    d.app.toolbar_file = Some(file.clone());
    // Wide enough for one row to end inside the window.
    d.screen = egui::vec2(2000.0, 800.0);
    d.frame(vec![]);
    d.frame(vec![]);

    // In front of the first group, then back to the end.
    let first = grip(&d, G::Select);
    drag_grip(&mut d, G::View, first.center());
    drop_at(&mut d, first.center());
    assert_eq!(d.app.toolbar.rows()[0][..2], [G::View, G::Select]);
    let end = egui::pos2(d.screen.x - 2.0, first.center().y);
    drag_grip(&mut d, G::View, end);
    drop_at(&mut d, end);
    assert_eq!(d.app.toolbar, toolbar::Layout::default());

    let yaw = d.app.orbit.yaw;
    drag_grip(&mut d, G::View, egui::pos2(600.0, 500.0));
    assert!(dragging(&d));
    let strip = new_row(&d).center();
    d.frame(vec![egui::Event::PointerMoved(strip)]);
    drop_at(&mut d, strip);
    assert!(!dragging(&d), "nothing is left over");
    assert_eq!(d.app.orbit.yaw, yaw, "the drag stays out of the view");
    assert_eq!(d.app.error, None);
    assert_eq!(d.app.toolbar.rows().len(), 2);
    assert_eq!(d.app.toolbar.rows()[1], [G::View]);
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        d.app.toolbar.to_text()
    );
    assert!(grip(&d, G::View).min.y >= grip(&d, G::Select).max.y);

    // Alone in the last row, a new row would change nothing: no strip for it.
    drag_grip(&mut d, G::View, egui::pos2(600.0, 500.0));
    assert!(d.ctx.read_response(toolbar::new_row_id()).is_none());
    drop_at(&mut d, egui::pos2(600.0, 500.0));

    // The grips are not mistaken for the controls named like their groups.
    d.button(&with_key(Action::Group, "toolbar.group"));
    d.button(t("menu.view"));

    // Into the second row, after what is there.
    let beside = egui::pos2(d.screen.x - 2.0, grip(&d, G::View).center().y);
    drag_grip(&mut d, G::Group, beside);
    drop_at(&mut d, beside);
    assert_eq!(d.app.toolbar.rows()[1], [G::View, G::Group]);

    // What a restart reads.
    {
        let Some(mut again) = Driver::start() else {
            return;
        };
        again.app.toolbar = toolbar::read(&file);
        again.frame(vec![]);
        again.frame(vec![]);
        assert_eq!(again.app.toolbar, d.app.toolbar);
        assert!(grip(&again, G::View).min.y >= grip(&again, G::Select).max.y);
    }

    grip_menu(&mut d, G::View);
    let reset = d.button(t("toolbar.reset"));
    d.click_at(reset.center());
    d.frame(vec![]);
    assert_eq!(d.app.toolbar, toolbar::Layout::default());
    assert_eq!(toolbar::read(&file), toolbar::Layout::default());

    // Two rows, with company in this one: every row is to be had.
    d.app.toolbar = toolbar::Layout::parse("draw select\nmodify building cloud history group view");
    d.frame(vec![]);
    d.frame(vec![]);
    d.buttons.clear();
    grip_menu(&mut d, G::Draw);
    let labels = [1, 2, 3].map(|r| tf("toolbar.to_row", &[&r]));
    let offered = labels.map(|l| d.buttons.values().find(|b| b.0 == l).unwrap().1);
    assert_eq!(offered, [true, true, true]);
    d.key(egui::Key::Escape);
    d.app.toolbar = toolbar::Layout::default();
    d.frame(vec![]);
    d.frame(vec![]);

    // One row: row 2 is the next new one, row 3 is not to be had.
    d.buttons.clear();
    grip_menu(&mut d, G::Draw);
    let enabled = |d: &Driver, row: usize| {
        let label = tf("toolbar.to_row", &[&row]);
        d.buttons.values().find(|b| b.0 == label).unwrap().1
    };
    assert_eq!([1, 2, 3].map(|r| enabled(&d, r)), [true, true, false]);
    let second = d.button(&tf("toolbar.to_row", &[&2]));
    d.click_at(second.center());
    d.frame(vec![]);
    assert_eq!(d.app.toolbar.rows()[1], [G::Draw]);

    // Alone in the last row: row 3 would only be row 2 again.
    d.buttons.clear();
    grip_menu(&mut d, G::Draw);
    assert_eq!([1, 2, 3].map(|r| enabled(&d, r)), [true, true, false]);
    d.key(egui::Key::Escape);
    d.frame(vec![]);

    // Alone in an earlier row: no new row by menu, but the strip reorders the rows.
    d.app.toolbar = toolbar::Layout::parse("draw\nselect modify building cloud history group view");
    d.frame(vec![]);
    d.frame(vec![]);
    d.buttons.clear();
    grip_menu(&mut d, G::Draw);
    assert_eq!([1, 2, 3].map(|r| enabled(&d, r)), [true, true, false]);
    d.key(egui::Key::Escape);
    d.frame(vec![]);
    drag_grip(&mut d, G::Draw, egui::pos2(600.0, 500.0));
    let strip = new_row(&d).center();
    d.frame(vec![egui::Event::PointerMoved(strip)]);
    drop_at(&mut d, strip);
    assert_eq!(d.app.toolbar.rows()[1], [G::Draw]);

    let ctx = d.ctx.clone();
    d.app.apply(&ctx, Action::ResetToolbar);
    assert_eq!(toolbar::read(&file), toolbar::Layout::default());

    // A file that cannot be written is said so.
    d.app.toolbar_file = Some(file.join("below-a-file"));
    d.app.apply(&ctx, Action::ResetToolbar);
    assert!(d.app.error.is_some());

    d.app.error = None;
    d.app.toolbar =
        toolbar::Layout::parse("select draw modify\nbuilding cloud history\ngroup view");
    d.shot("toolbar-three-rows", SCREEN);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_toolbar_drag_dropped_outside_changes_nothing() {
    use toolbar::Group as G;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("toolbar-outside");
    let file = dir.join("toolbar");
    d.app.toolbar_file = Some(file.clone());
    let (yaw, pitch) = (d.app.orbit.yaw, d.app.orbit.pitch);

    // Over the view, then outside the window on every side.
    for out in [
        d.app.view_rect.center(),
        egui::pos2(-50.0, 20.0),
        egui::pos2(600.0, -50.0),
        egui::pos2(2000.0, 40.0),
        egui::pos2(600.0, 2000.0),
    ] {
        drag_grip(&mut d, G::Draw, out);
        assert!(dragging(&d), "{out}");
        drop_at(&mut d, out);
        assert!(!dragging(&d), "{out}");
        assert_eq!(d.app.toolbar, toolbar::Layout::default(), "{out}");
    }

    // Esc, then letting go where it would have landed.
    drag_grip(&mut d, G::Draw, egui::pos2(600.0, 500.0));
    let strip = new_row(&d).center();
    d.frame(vec![egui::Event::PointerMoved(strip)]);
    d.key(egui::Key::Escape);
    assert!(!dragging(&d));
    drop_at(&mut d, strip);
    assert_eq!(d.app.toolbar, toolbar::Layout::default());

    assert!(!file.exists(), "nothing was saved");
    assert_eq!((d.app.orbit.yaw, d.app.orbit.pitch), (yaw, pitch));

    drag_grip(&mut d, G::Draw, egui::pos2(600.0, 500.0));
    let strip = new_row(&d).center();
    d.frame(vec![egui::Event::PointerMoved(strip)]);
    d.shot("toolbar-dragging", SCREEN);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The screen rectangle that holds the whole box `lo`..`hi`, with a margin.
fn around(d: &Driver, lo: [f64; 3], hi: [f64; 3]) -> egui::Rect {
    let mut r = egui::Rect::NOTHING;
    for i in 0..8 {
        r.extend_with(d.pixel(std::array::from_fn(|k| {
            if i >> k & 1 == 0 { lo[k] } else { hi[k] }
        })));
    }
    let r = r.expand(8.0);
    assert!(
        d.app.view_rect.contains_rect(r),
        "{r} in {}",
        d.app.view_rect
    );
    r
}

/// The two boxes of `two_boxes`.
fn around_a(d: &Driver) -> egui::Rect {
    around(d, [2.0, 2.0, 0.0], [7.0, 6.0, 3.0])
}

fn around_b(d: &Driver) -> egui::Rect {
    around(d, [12.0, 2.0, 0.0], [17.0, 6.0, 6.0])
}

/// All of A and the near half of B.
fn a_and_half_of_b(d: &Driver) -> egui::Rect {
    let (a, b) = (around_a(d), around_b(d));
    assert!(a.right() < b.left(), "{a} apart from {b}");
    egui::Rect::from_min_max(
        a.min.min(b.min),
        egui::pos2(b.center().x, a.max.y.max(b.max.y)),
    )
}

/// Presses at `from` and drags to `to`, without letting go.
fn drag_to(d: &mut Driver, from: egui::Pos2, to: egui::Pos2) {
    // Later than a double click reaches.
    d.time += 1.0;
    d.frame(vec![egui::Event::PointerMoved(from)]);
    d.frame(vec![pointer(from, egui::PointerButton::Primary, true)]);
    d.frame(vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
    d.frame(vec![egui::Event::PointerMoved(to)]);
}

fn release(d: &mut Driver, at: egui::Pos2) {
    d.frame(vec![pointer(at, egui::PointerButton::Primary, false)]);
    d.frame(vec![]);
}

/// Left to right: what is wholly inside `r`.
fn window_box(d: &mut Driver, r: egui::Rect) {
    drag_to(d, r.min, r.max);
    release(d, r.max);
}

/// Right to left: what `r` touches.
fn crossing_box(d: &mut Driver, r: egui::Rect) {
    drag_to(d, r.right_top(), r.left_bottom());
    release(d, r.left_bottom());
}

fn picked(d: &Driver) -> Vec<kernel::NodeId> {
    d.app.tool.picked_nodes().map_or_else(Vec::new, |p| p.1)
}

#[test]
fn box_select_group_and_move() {
    use egui::Key as K;
    use kernel::NodeId as N;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let ctx = d.ctx.clone();
    two_boxes(&mut d);
    d.letter(K::Space, " ");
    let both = around_a(&d).union(around_b(&d));

    if std::env::var_os("WANGUNGIS_UI_SHOT").is_some() {
        for (name, from, to) in [
            ("box-window", both.min, both.max),
            ("box-crossing", both.max, both.min),
        ] {
            drag_to(&mut d, from, to);
            d.shot(name, SCREEN);
            d.key(K::Escape);
            release(&mut d, to);
        }
    }
    window_box(&mut d, both);
    assert_eq!(picked(&d).len(), 2);
    assert_eq!(d.app.error, None);

    d.key_with(K::G, COMMAND);
    assert_eq!(d.app.error, None);
    assert!(matches!(picked(&d)[..], [N::Group(_)]), "{:?}", picked(&d));
    assert_eq!(d.counts().0, 2);

    d.key_with(K::G, COMMAND | egui::Modifiers::SHIFT);
    assert_eq!(d.app.error, None);
    window_box(&mut d, both);
    assert!(
        matches!(picked(&d)[..], [N::Object(_), N::Object(_)]),
        "{:?}",
        picked(&d)
    );

    // The menu's Component does the same, and hands back the instance.
    d.app.apply(&ctx, Action::MakeComponent);
    d.frame(vec![]);
    assert_eq!(d.app.error, None);
    assert!(
        matches!(picked(&d)[..], [N::Instance(_)]),
        "{:?}",
        picked(&d)
    );
    d.app.apply(&ctx, Action::Undo);

    // The toolbar buttons do too, and what they make moves as one.
    window_box(&mut d, both);
    // Wide enough for the whole toolbar row, to click its group button.
    let narrow = d.screen;
    d.screen = egui::vec2(1920.0, 1080.0);
    d.frame(vec![]);
    // The outliner of the undone group is still on record.
    d.buttons.clear();
    d.frame(vec![]);
    d.click_at(d.button(&with_key(Action::Group, "toolbar.group")).center());
    d.screen = narrow;
    d.frame(vec![]);
    assert!(matches!(picked(&d)[..], [N::Group(_)]), "{:?}", picked(&d));
    d.letter(K::M, "m");
    d.click([4.5, 4.0, 3.0]);
    d.key(K::ArrowRight);
    d.hover([8.0, 4.0, 3.0]);
    d.value("1");
    let (lo, _) = d.app.bounds().unwrap();
    close(lo, [3.0, 2.0, 0.0]);
    close(d.extents(), [15.0, 4.0, 6.0]);
}

#[test]
fn box_direction_and_modifiers() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let ctx = d.ctx.clone();
    two_boxes(&mut d);
    d.letter(K::Space, " ");
    let partial = a_and_half_of_b(&d);
    let (a, b) = (around_a(&d), around_b(&d));
    let both = a.union(b);

    window_box(&mut d, partial);
    let only_a = picked(&d);
    assert_eq!(only_a.len(), 1, "B is only partly inside");
    crossing_box(&mut d, partial);
    assert_eq!(picked(&d).len(), 2);

    // Shift, read at the release, adds.
    window_box(&mut d, a);
    assert_eq!(picked(&d), only_a);
    drag_to(&mut d, b.min, b.max);
    d.hold(egui::Modifiers::SHIFT);
    release(&mut d, b.max);
    d.hold(egui::Modifiers::NONE);
    assert_eq!(picked(&d).len(), 2);
    window_box(&mut d, b);
    let only_b = picked(&d);
    assert_eq!(only_b.len(), 1);
    assert_ne!(only_a, only_b);

    // A click is still a click.
    d.click([4.5, 4.0, 3.0]);
    assert_eq!(picked(&d), only_a);
    // A box without width or height takes nothing and changes nothing.
    for to in [
        egui::pos2(b.left(), b.bottom()),
        egui::pos2(b.right(), b.top()),
    ] {
        drag_to(&mut d, b.min, to);
        release(&mut d, to);
        assert_eq!(picked(&d), only_a, "{to}");
    }

    // A shaky click is a click, however slow: no box from that little.
    let on_b = d.pixel([14.5, 4.0, 6.0]);
    for jitter in [egui::vec2(2.0, 2.0), egui::vec2(-2.0, -2.0)] {
        for slow in [false, true] {
            window_box(&mut d, a);
            d.time += 1.0;
            d.frame(vec![egui::Event::PointerMoved(on_b)]);
            d.frame(vec![pointer(on_b, egui::PointerButton::Primary, true)]);
            d.frame(vec![egui::Event::PointerMoved(on_b + jitter)]);
            if slow {
                d.time += 1.0;
                d.frame(vec![]);
            }
            release(&mut d, on_b + jitter);
            let want = if slow { &only_a } else { &only_b };
            assert_eq!(&picked(&d), want, "{jitter} slow: {slow}");
            assert_eq!(d.app.error, None);
            assert_eq!(d.app.notice, None);
        }
    }
    window_box(&mut d, a);

    // Alt + drag orbits and picks nothing, also when Alt goes up mid-drag.
    let view = d.app.orbit;
    d.hold(egui::Modifiers::ALT);
    drag_to(&mut d, both.min, both.center());
    d.hold(egui::Modifiers::NONE);
    d.frame(vec![egui::Event::PointerMoved(both.max)]);
    release(&mut d, both.max);
    assert_ne!(d.app.orbit.yaw, view.yaw);
    assert_eq!(picked(&d), only_a);
    d.app.orbit = view;
    d.frame(vec![]);
    // Alt held only after the box started does not turn the camera under it.
    drag_to(&mut d, b.min, b.center());
    d.hold(egui::Modifiers::ALT);
    d.frame(vec![egui::Event::PointerMoved(b.max)]);
    release(&mut d, b.max);
    d.hold(egui::Modifiers::NONE);
    assert_eq!(d.app.orbit, view);
    assert_eq!(picked(&d), only_b);
    window_box(&mut d, a);
    assert_eq!(picked(&d), only_a);

    // Esc, then moving on and letting go.
    drag_to(&mut d, b.min, b.center());
    d.key(K::Escape);
    d.frame(vec![egui::Event::PointerMoved(b.max)]);
    release(&mut d, b.max);
    assert_eq!(picked(&d), only_a);
    d.click([14.5, 4.0, 6.0]);
    assert_eq!(picked(&d), only_b);
    window_box(&mut d, a);
    assert_eq!(picked(&d), only_a);

    // Let go outside the window, or over a panel.
    for out in [
        egui::pos2(-50.0, 300.0),
        egui::pos2(2000.0, 300.0),
        egui::pos2(600.0, -50.0),
        egui::pos2(600.0, 2000.0),
        egui::pos2(d.screen.x - 20.0, 400.0),
    ] {
        assert!(!d.app.view_rect.contains(out), "{out}");
        drag_to(&mut d, b.min, out);
        release(&mut d, out);
        assert_eq!(picked(&d), only_a, "{out}");
        d.click([14.5, 4.0, 6.0]);
        assert_eq!(picked(&d), only_b, "{out}");
        window_box(&mut d, a);
        assert_eq!(picked(&d), only_a, "{out}");
    }
    // The pointer leaves and comes back: that box is over.
    drag_to(&mut d, b.min, b.center());
    d.frame(vec![egui::Event::PointerGone]);
    d.frame(vec![egui::Event::PointerMoved(b.max)]);
    release(&mut d, b.max);
    assert_eq!(picked(&d), only_a);
    window_box(&mut d, b);
    assert_eq!(picked(&d), only_b);

    // A tool key mid-drag: the fresh Select holds nothing, and takes nothing.
    drag_to(&mut d, both.min, both.center());
    d.key(K::Space);
    d.frame(vec![egui::Event::PointerMoved(both.max)]);
    release(&mut d, both.max);
    assert_eq!(picked(&d), []);
    window_box(&mut d, a);
    assert_eq!(picked(&d), only_a);

    // A window that asks something opens mid-drag.
    drag_to(&mut d, b.min, b.center());
    d.app.apply(&ctx, Action::Quit);
    assert!(d.app.leaving.is_some());
    d.frame(vec![egui::Event::PointerMoved(b.max)]);
    d.app.leaving = None;
    release(&mut d, b.max);
    assert_eq!(picked(&d), only_a);
    window_box(&mut d, b);
    assert_eq!(picked(&d), only_b);

    // Undo mid-drag.
    drag_to(&mut d, both.min, both.center());
    d.key_with(K::Z, COMMAND);
    d.frame(vec![egui::Event::PointerMoved(both.max)]);
    release(&mut d, both.max);
    assert_eq!(picked(&d), []);
    d.key_with(K::Z, COMMAND | egui::Modifiers::SHIFT);
    window_box(&mut d, a);
    assert_eq!(picked(&d).len(), 1);

    // No box with another tool.
    d.letter(K::T, "t");
    window_box(&mut d, both);
    assert!(d.app.boxing.is_none());
    d.letter(K::Space, " ");
    assert_eq!(picked(&d), []);

    // From another side the screen box still takes what is under it.
    d.app.apply(&ctx, Action::View(0));
    d.frame(vec![]);
    let (a, b) = (around_a(&d), around_b(&d));
    window_box(&mut d, a);
    let top_a = picked(&d);
    assert_eq!(top_a.len(), 1);
    d.app.orbit.yaw = 0.7;
    d.app.orbit.pitch = 1.0;
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.frame(vec![]);
    let (a, b2) = (around_a(&d), around_b(&d));
    assert_ne!(b, b2);
    window_box(&mut d, b2);
    let turned_b = picked(&d);
    assert_eq!(turned_b.len(), 1);
    assert_ne!(turned_b, top_a);
    crossing_box(&mut d, a.union(b2));
    assert_eq!(picked(&d).len(), 2);
}

#[test]
fn a_box_over_two_tiles_says_what_stayed_out() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    d.letter(K::R, "r");
    d.click([1.0, 1.0, 0.0]);
    d.hover([2.0, 2.0, 0.0]);
    d.value("800;10");
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.frame(vec![]);
    d.click([790.0, 40.0, 0.0]);
    d.hover([795.0, 45.0, 0.0]);
    d.value("10;10");
    assert_eq!(d.app.tile_count(), 2);
    for at in [[400.0, 6.0, 0.0], [795.0, 45.0, 0.0]] {
        d.letter(K::P, "p");
        d.click(at);
        d.value("3");
    }
    assert_eq!(d.counts().0, 2);
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.frame(vec![]);
    d.letter(K::Space, " ");
    let all = d.app.view_rect.shrink(4.0);
    crossing_box(&mut d, all);
    assert_eq!(picked(&d).len(), 1);
    assert_eq!(d.app.notice.as_deref(), Some(t("status.box_one_tile")));
    assert_eq!(d.app.error, None);
    assert!(d.text.contains(t("status.box_one_tile")));
}

#[test]
fn grouping_a_drawing_says_why() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    // Wide enough for the whole toolbar row, to click its group buttons.
    d.screen = egui::vec2(1920.0, 1080.0);
    d.frame(vec![]);
    d.frame(vec![]);
    let ctx = d.ctx.clone();
    d.letter(K::R, "r");
    d.click([2.0, 2.0, 0.0]);
    d.hover([3.0, 3.0, 0.0]);
    d.value("5;4");
    d.letter(K::Space, " ");
    assert!(!d.app.menu_state(&ctx).group, "nothing picked");
    d.click([4.5, 4.0, 0.0]);
    assert!(matches!(
        d.app.tool.selected(),
        Some(wangungis_tools::tool::Target::Region { .. })
    ));
    // The menu offers it, to say why not.
    assert!(d.app.menu_state(&ctx).group);
    assert!(!d.app.menu_state(&ctx).delete);

    let why = Some(t("error.group_drawing").to_owned());
    for (action, label) in [
        (Action::Group, "toolbar.group"),
        (Action::MakeComponent, "toolbar.component"),
    ] {
        d.app.error = None;
        d.click_at(d.button(&with_key(action, label)).center());
        assert_eq!(d.app.error, why, "{label}");
    }
    d.app.error = None;
    d.key_with(K::G, COMMAND);
    assert_eq!(d.app.error, why);
    d.app.error = None;
    d.app.apply(&ctx, Action::MakeComponent);
    assert_eq!(d.app.error, why);
}

/// A text box has the keyboard: the grouping keys leave the model alone.
#[test]
fn grouping_keys_stay_out_of_a_text_box() {
    use egui::Key as K;
    use kernel::NodeId as N;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let ctx = d.ctx.clone();
    two_boxes(&mut d);
    d.letter(K::Space, " ");
    let both = around_a(&d).union(around_b(&d));
    window_box(&mut d, both);
    ctx.memory_mut(|m| m.request_focus(tag_name_id()));
    d.frame(vec![]);
    assert!(ctx.text_edit_focused());
    assert!(!d.app.menu_state(&ctx).group);
    d.key_with(K::G, COMMAND);
    assert!(matches!(picked(&d)[..], [N::Object(_), N::Object(_)]));
}

#[test]
fn move_a_drawn_corner_through_the_app() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    d.letter(K::R, "r");
    d.click([2.0, 2.0, 0.0]);
    d.hover([6.0, 5.0, 0.0]);
    d.value("4;3");
    let drawn = d.app.scene.project().save();
    d.letter(K::M, "m");
    d.hover([6.0, 5.0, 0.0]);
    assert_eq!(d.app.tool.hint(), t("tool.hint.move_point"));
    d.click([6.0, 5.0, 0.0]);
    d.click([7.0, 6.0, 0.0]);
    assert_eq!(d.app.error, None);
    assert!(!d.app.tool.busy());
    let [w, h, _] = d.extents();
    assert!((w - 5.0).abs() < 0.1 && (h - 4.0).abs() < 0.1, "{w} {h}");
    d.key_with(K::Z, COMMAND);
    assert_eq!(d.app.scene.project().save(), drawn);
}

#[test]
fn box_selected_solids_move_together() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    two_boxes(&mut d);
    d.letter(K::Space, " ");
    let both = around_a(&d).union(around_b(&d));
    window_box(&mut d, both);
    assert_eq!(picked(&d).len(), 2);
    let (lo, hi) = d.app.bounds().unwrap();
    let before = d.app.scene.project().save();
    d.letter(K::M, "m");
    d.click([0.0, 0.0, 0.0]);
    d.key(K::ArrowRight);
    d.hover([8.0, 0.0, 0.0]);
    d.value("2");
    let (to_lo, to_hi) = d.app.bounds().unwrap();
    close(to_lo, [lo[0] + 2.0, lo[1], lo[2]]);
    close(to_hi, [hi[0] + 2.0, hi[1], hi[2]]);
    d.key_with(K::Z, COMMAND);
    assert_eq!(d.app.scene.project().save(), before, "one step for both");
}

/// The corners of every solid, project-local, to the millimetre and in order.
fn corners_mm(d: &Driver) -> Vec<[i64; 3]> {
    let mut all = Vec::new();
    for (key, doc) in &d.app.scene.project().tiles {
        let c = key.center();
        for o in doc.visible_object_ids() {
            for v in doc.object(o).unwrap().vertices().values() {
                let p = v.position;
                all.push([p.x + c[0], p.y + c[1], p.z].map(|v| (v * 1000.0).round() as i64));
            }
        }
    }
    all.sort();
    all
}

fn assert_closed_solids(d: &Driver, want: usize) {
    let checked = wangungis_io::validate_project(d.app.scene.project());
    assert_eq!(checked.checked, want);
    assert!(checked.problems.is_empty(), "{:?}", checked.problems);
}

/// Move lifts an edge of a solid: typed up 1 m, back with undo, and again with
/// the ids the first move made.
#[test]
fn move_an_edge_through_the_app() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    draw_a_box(&mut d);
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.frame(vec![]);
    let start = corners_mm(&d);

    d.letter(K::M, "m");
    d.click([4.5, 2.0, 3.0]);
    assert_eq!(d.app.tool.hint(), t("tool.hint.move_edge"));
    d.key(K::ArrowUp);
    // A click is no direction until the pointer moves.
    d.hover([4.5, 2.0, 5.0]);
    d.value("1");
    close(d.extents(), [5.0, 4.0, 4.0]);
    assert_closed_solids(&d, 1);

    // Straight after a move, with no undo or tool change to clear old ids: the
    // same edge where it is now, and back down.
    d.click([4.5, 2.0, 4.0]);
    assert_eq!(d.app.tool.hint(), t("tool.hint.move_edge"));
    d.key(K::ArrowUp);
    d.hover([4.5, 2.0, 0.0]);
    d.value("1");
    assert_eq!(corners_mm(&d), start);
    // And the outliner lists the solid that is there now.
    assert_eq!(d.app.outline_rows.len(), 1);
    let row = d.app.outline_rows[0].clone();
    d.app.outline_pick(row.tile, row.top);
    d.app.rename_picked("Rumah");
    assert_eq!(d.app.error, None);
    assert_eq!(d.app.outline_rows[0].name, "Rumah");
    // Off the name and the second move, up again.
    d.key_with(K::Z, COMMAND);
    d.key_with(K::Z, COMMAND);
    close(d.extents(), [5.0, 4.0, 4.0]);
    d.key_with(K::Z, COMMAND);
    assert_eq!(corners_mm(&d), start, "one undo");
    d.key_with(K::Z, COMMAND | egui::Modifiers::SHIFT);
    close(d.extents(), [5.0, 4.0, 4.0]);

    // Undo with the edge in hand drops it.
    d.letter(K::M, "m");
    d.click([4.5, 2.0, 4.0]);
    assert!(d.app.tool.busy());
    d.key_with(K::Z, COMMAND);
    assert!(!d.app.tool.busy());
    assert_eq!(corners_mm(&d), start);
    assert_eq!(d.app.error, None);
}

/// A line across the top of a box, raised 1 m: a gable house.
#[test]
fn a_top_line_raised_through_the_app_is_a_gable_house() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    draw_a_box(&mut d);
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.frame(vec![]);
    d.letter(K::L, "l");
    d.click([4.5, 2.0, 3.0]);
    d.click([4.5, 6.0, 3.0]);
    d.key(K::Escape);
    assert_eq!(d.app.error, None);

    d.letter(K::M, "m");
    d.click([4.5, 3.0, 3.0]);
    assert_eq!(d.app.tool.hint(), t("tool.hint.move_edge"));
    d.key(K::ArrowUp);
    d.hover([4.5, 3.0, 4.0]);
    d.shot("gable-held", SCREEN);
    d.value("1");
    pointer_away(&mut d);
    d.shot("gable-after", SCREEN);

    close(d.extents(), [5.0, 4.0, 4.0]);
    let corners = corners_mm(&d);
    let ridge: Vec<_> = corners.iter().filter(|c| c[2] == 4000).collect();
    assert_eq!(ridge, [&[4500, 2000, 4000], &[4500, 6000, 4000]]);
    assert_eq!(corners.len(), 10);
    assert_closed_solids(&d, 1);
    let dir = temp_dir("gable");
    d.app.export_to(&dir.join("g.city.json"));
    assert_eq!(d.app.error, None);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Box select, Cmd+G, M, click, click: both solids go as one group.
#[test]
fn a_boxed_group_moves_by_two_clicks() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    two_boxes(&mut d);
    d.letter(K::Space, " ");
    let both = around_a(&d).union(around_b(&d));
    window_box(&mut d, both);
    d.key_with(K::G, COMMAND);
    let was = corners_mm(&d);
    d.letter(K::M, "m");
    assert_eq!(d.app.tool.hint(), t("tool.hint.move_picked"));
    d.click([2.0, 2.0, 0.0]);
    d.click([4.0, 0.0, 0.0]);
    assert_eq!(d.app.error, None);
    let moved: Vec<_> = was
        .iter()
        .map(|c| [c[0] + 2000, c[1] - 2000, c[2]])
        .collect();
    assert_eq!(corners_mm(&d), moved);
    let tops: Vec<_> = d
        .app
        .scene
        .project()
        .tiles
        .values()
        .flat_map(|doc| doc.top_level_nodes())
        .collect();
    assert!(matches!(tops[..], [kernel::NodeId::Group(_)]), "{tops:?}");
}

#[test]
fn a_texture_is_picked_painted_placed_saved_and_exported() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("tekstur");
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(8, 4, image::Rgba([200, 60, 30, 255]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    // By content, not by name. A preset's name must not turn it back into a color.
    let file = dir.join(format!("{}.jpg", t("paint.wood")));
    std::fs::write(&file, png.into_inner()).unwrap();
    let damaged = dir.join("rusak.png");
    std::fs::write(&damaged, b"\x89PNG\r\n\x1a\n").unwrap();

    draw_a_box(&mut d);
    d.letter(K::B, "b");
    let before = d.app.paint.clone();
    d.click_at(d.button(t("paint.texture")).center());
    assert!(matches!(d.app.dialog, Some(Dialog::ImportTexture)));
    d.answer_dialog(Some(&damaged));
    let said = d.app.error.clone().unwrap_or_default();
    assert!(said.contains(t("error.texture_broken")), "{said}");
    assert_eq!(d.app.paint, before);
    d.app.dialog = Some(Dialog::ImportTexture);
    d.answer_dialog(Some(&dir.join("tidak-ada.png")));
    assert!(d.app.error.is_some());
    assert_eq!(d.app.paint, before);

    d.app.set_texture_size([2.0, 1.0]);
    d.app.dialog = Some(Dialog::ImportTexture);
    d.answer_dialog(Some(&file));
    assert_eq!(d.app.error, None);
    let size = |d: &Driver| {
        d.app
            .paint
            .as_ref()
            .unwrap()
            .texture
            .as_ref()
            .unwrap()
            .world_size
    };
    assert_eq!(size(&d), [2.0, 1.0]);
    d.app.set_texture_size([4.0, 2.0]);
    d.app.set_texture_size([f64::NAN, 2.0]);
    assert_eq!(size(&d), [4.0, 2.0]);
    d.app.set_lang(wangungis_i18n::current());
    assert!(d.app.paint.as_ref().unwrap().texture.is_some());
    d.frame(vec![]);

    d.click([4.5, 4.0, 3.0]);
    assert_eq!(d.app.error, None);
    assert_eq!(d.app.renderer.image_count(), 1);
    d.shot("tekstur-cat", SCREEN);
    d.letter(K::Space, " ");
    d.click([4.5, 4.0, 3.0]);
    d.frame(vec![]);
    assert!(d.text.contains(t("paint.texture_position")), "{}", d.text);
    let to = wangungis_tools::TexturePosition {
        shift: [0.5, 0.25],
        rotation_deg: 30.0,
        scale: 2.0,
    };
    d.app.place_texture(to);
    assert_eq!(d.app.error, None);
    let saved = d.app.scene.project().save();
    // The row showing it is not itself an edit.
    for _ in 0..3 {
        d.frame(vec![]);
    }
    assert_eq!(d.app.scene.project().save(), saved);
    assert_eq!(
        d.app.renderer.images_decoded(),
        1,
        "one upload, however often"
    );

    let project = dir.join("t.hew");
    d.app.save_to(&project);
    d.app.export_to(&dir.join("t.glb"));
    d.app.export_to(&dir.join("t.obj"));
    assert_eq!(d.app.error, None);
    let glb = std::fs::read(dir.join("t.glb")).unwrap();
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let json: serde_json::Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
    assert_eq!(json["images"][0]["mimeType"], "image/png");
    assert!(json.to_string().contains("TEXCOORD_0"));
    // Our OBJ carries no materials, textured or not.
    let obj = std::fs::read_to_string(dir.join("t.obj")).unwrap();
    assert!(!obj.contains("\nvt ") && !obj.contains("usemtl"));

    d.key_with(K::Z, COMMAND);
    d.key_with(K::Z, COMMAND);
    d.frame(vec![]);
    assert_eq!(d.app.renderer.image_count(), 0, "undone: nothing shows it");
    d.app.open_path(&project);
    d.frame(vec![]);
    assert_eq!(d.app.error, None);
    assert_eq!(d.app.scene.project().save(), saved);
    assert_eq!(d.app.renderer.image_count(), 1);
    d.letter(K::Space, " ");
    d.click([4.5, 4.0, 3.0]);
    d.shot("tekstur-posisi", SCREEN);
    let _ = std::fs::remove_dir_all(dir);
}

// ------------------------------------------------------------ roof from points

/// Height of a gable roof (eave 6 m, ridge 2 m above it) over a 12 x 8 m
/// footprint, `y` across it from 0 to 8.
fn gable(y: f64) -> f64 {
    6.0 + 2.0 * (1.0 - (y - 4.0).abs() / 4.0)
}

/// The south-west corner of the building, UTM 48S.
const HOUSE: [f64; 2] = [710_010.0, 9_316_010.0];

/// Ground all around and the gable roof over the house, points 0.25 m apart.
fn write_house_las(path: &std::path::Path) {
    write_points_las(path, [64, 48], |x, y| {
        ((0.0..12.0).contains(&x) && (0.0..8.0).contains(&y)).then(|| gable(y))
    });
}

/// Points 0.25 m apart from 4 m before [`HOUSE`] to `end` steps east and north
/// of it: the roof where `height` gives one, else ground.
fn write_points_las(
    path: &std::path::Path,
    end: [i32; 2],
    height: impl Fn(f64, f64) -> Option<f64>,
) {
    use las::{Builder, Point, Writer, point::Format};
    let mut b = Builder::from((1, 4));
    b.point_format = Format::new(6).unwrap();
    for t in [
        &mut b.transforms.x,
        &mut b.transforms.y,
        &mut b.transforms.z,
    ] {
        t.scale = 0.001;
    }
    b.transforms.x.offset = HOUSE[0];
    b.transforms.y.offset = HOUSE[1];
    let mut header = b.into_header().unwrap();
    header
        .set_wkt_crs(b"PROJCS[\"uji\",AUTHORITY[\"EPSG\",\"32748\"]]".to_vec())
        .unwrap();
    let mut w = Writer::from_path(path, header).unwrap();
    for j in -16..end[1] {
        for i in -16..end[0] {
            let (x, y) = (f64::from(i) * 0.25 + 0.1, f64::from(j) * 0.25 + 0.1);
            let roof = height(x, y);
            w.write_point(Point {
                x: HOUSE[0] + x,
                y: HOUSE[1] + y,
                z: roof.unwrap_or(0.0),
                gps_time: Some(0.0),
                classification: las::point::Classification::new(if roof.is_some() { 6 } else { 2 })
                    .unwrap(),
                ..Default::default()
            })
            .unwrap();
        }
    }
    w.close().unwrap();
}

/// Frames until the fit under way has answered.
fn settle_roof_fit(d: &mut Driver) {
    let start = std::time::Instant::now();
    while matches!(d.app.roof_fit, Some(roof::State::Running(..))) {
        assert!(start.elapsed().as_secs() < 60, "the fit never ended");
        std::thread::sleep(std::time::Duration::from_millis(2));
        d.frame(vec![]);
    }
    d.frame(vec![]);
}

/// Lowest and highest corner of every solid in the project.
fn z_span(d: &Driver) -> (f64, f64) {
    d.app
        .scene
        .project()
        .tiles
        .values()
        .flat_map(|doc| {
            doc.visible_object_ids()
                .into_iter()
                .filter_map(|o| doc.object(o))
        })
        .flat_map(|o| {
            o.faces()
                .values()
                .flat_map(|f| o.loop_positions(f.outer_loop))
        })
        .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.z), b.max(p.z)))
}

fn press(d: &mut Driver, key: &str) {
    // The row wraps as its text grows: where the button is now.
    let at = shown_button(d, t(key));
    d.click_at(at);
}

/// The Roof tool's "From points" row, from the panel to the solid: a cloud,
/// then a DSM; a fit that is stale by Apply is refused.
#[test]
fn a_roof_from_points_through_the_panel() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("roof-fit");
    d.app.cache_dir = Some(dir.join("cache"));
    let las = dir.join("rumah.las");
    write_house_las(&las);
    d.app.import_cloud(las);
    settle_clouds(&mut d);
    let origin = d.app.scene.project().origin.expect("taken from the cloud");
    let at = |x: f64, y: f64| {
        [
            HOUSE[0] - origin.origin[0] + x,
            HOUSE[1] - origin.origin[1] + y,
        ]
    };
    d.app
        .scene
        .add_footprints(&[wangungis_tools::Prism {
            outer: vec![at(0.0, 0.0), at(12.0, 0.0), at(12.0, 8.0), at(0.0, 8.0)],
            holes: vec![],
            height: 4.0,
            attrs: vec![],
        }])
        .unwrap();
    d.app.sync_edits();

    // The Roof tool with nothing picked says what to do.
    d.app.switch_tool(Tool::roof);
    d.frame(vec![]);
    press(&mut d, "rooffit.cloud");
    assert_eq!(d.app.error.as_deref(), Some(t("rooffit.pick_first")));
    assert!(d.app.roof_fit.is_none());

    // Pick the box with Select, without points to snap to, then fit.
    d.app.switch_tool(Tool::select);
    d.app.scene.clouds.snap = false;
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.frame(vec![]);
    // A point on the top away from its centre and corners.
    let top = at(8.0, 3.0);
    d.app.scene.clouds.set_visible(0, false);
    d.click([top[0], top[1], 4.0]);
    d.app.scene.clouds.set_visible(0, true);
    d.app.switch_tool(Tool::roof);
    d.frame(vec![]);
    assert!(d.app.tool.roof_target().is_some(), "carried from Select");
    let flat = d.counts();
    press(&mut d, "rooffit.cloud");
    assert_eq!(d.app.error, None);
    settle_roof_fit(&mut d);
    assert_eq!(d.app.error, None);
    assert_eq!(d.counts(), flat, "nothing changes before Apply");
    assert!(!d.app.roof_ghost().is_empty());
    assert!(d.text.contains(t("roof.gable")), "{}", d.text);
    press(&mut d, "rooffit.apply");
    assert_eq!(d.app.error, None);
    assert!(d.app.roof_fit.is_none() && d.app.roof_ghost().is_empty());
    let (lo, hi) = z_span(&d);
    assert!(lo.abs() < 1e-9 && (hi - 8.0).abs() < 0.05, "{lo} {hi}");

    // One undo, and the box is back.
    d.key_with(K::Z, COMMAND);
    assert_eq!(z_span(&d), (0.0, 4.0));
    assert_eq!(d.counts(), flat);

    // A DSM, with holes of nodata; then the solid is moved before Apply.
    let dsm = dir.join("dsm.tif");
    write_dem(
        &dsm,
        (64, 48),
        0.25,
        [HOUSE[0] - 2.0, HOUSE[1] + 10.0],
        Some((3072, 32748)),
        |c, r| {
            let (x, y) = (
                f64::from(c) * 0.25 - 1.875,
                10.0 - (f64::from(r) + 0.5) * 0.25,
            );
            if (c + r) % 7 == 0 {
                f32::NAN
            } else if (0.0..12.0).contains(&x) && (0.0..8.0).contains(&y) {
                gable(y) as f32
            } else {
                0.0
            }
        },
    );
    d.app.switch_tool(Tool::select);
    d.app.scene.clouds.set_visible(0, false);
    d.frame(vec![]);
    d.click([top[0], top[1], 4.0]);
    d.app.switch_tool(Tool::roof);
    d.frame(vec![]);
    press(&mut d, "rooffit.dsm");
    d.answer_dialog(Some(&dsm));
    settle_roof_fit(&mut d);
    assert_eq!(d.app.error, None);
    let Some(roof::State::Done(_, found)) = &d.app.roof_fit else {
        panic!("no fit");
    };
    assert_eq!(found.read, found.total, "nothing thinned, nodata read too");
    let target = d.app.tool.roof_target().expect("still the box");
    d.app
        .scene
        .transform_nodes(
            target.0,
            &[target.1],
            &kernel::Transform::translation(kernel::Vec3::new(0.0, 0.0, 1.0)),
        )
        .unwrap();
    // Unseen by the app until it takes the edit in: Apply checks by itself.
    d.app.apply_roof_fit();
    assert_eq!(d.app.error.as_deref(), Some(t("error.roof_fit_stale")));
    d.app.sync_edits();
    assert_eq!(z_span(&d), (1.0, 5.0));

    // An edit drops the fit and its lines at once, done or still running.
    for done in [true, false] {
        d.app.fit_roof_from_dsm(&dsm);
        if done {
            settle_roof_fit(&mut d);
            assert!(!d.app.roof_ghost().is_empty());
        }
        assert!(d.app.roof_fit.is_some());
        d.app
            .scene
            .transform_nodes(
                target.0,
                &[target.1],
                &kernel::Transform::translation(kernel::Vec3::new(0.0, 0.0, 1.0)),
            )
            .unwrap();
        d.app.sync_edits();
        assert!(d.app.roof_fit.is_none() && d.app.roof_ghost().is_empty());
        assert_eq!(d.app.notice.as_deref(), Some(t("error.roof_fit_stale")));
        d.key_with(K::Z, COMMAND);
        d.app.tool.set_roof_target(target);
    }

    // Another solid taken after the fit: Apply refuses.
    d.app.fit_roof_from_dsm(&dsm);
    settle_roof_fit(&mut d);
    let box_as_is = z_span(&d);
    d.app
        .tool
        .set_roof_target((target.0, kernel::NodeId::Group(Default::default())));
    d.app.apply_roof_fit();
    assert_eq!(d.app.error.as_deref(), Some(t("error.roof_fit_stale")));
    assert_eq!(z_span(&d), box_as_is);

    // Fitted again on the box as it stands. Undo drops the pick, as in any tool.
    d.key_with(K::Z, COMMAND);
    assert!(d.app.tool.roof_target().is_none());
    d.app.tool.set_roof_target(target);
    d.app.fit_roof_from_dsm(&dsm);
    settle_roof_fit(&mut d);
    d.frame(vec![]);
    // Heights placed with the CRS close it to changes.
    d.app.crs_editable = true;
    press(&mut d, "rooffit.apply");
    assert_eq!(d.app.error, None);
    assert!(!d.app.crs_editable);
    let (lo, hi) = z_span(&d);
    assert!(lo.abs() < 1e-9 && (hi - 8.0).abs() < 0.05, "{lo} {hi}");

    // Leaving the tool drops a fit and its lines.
    d.key_with(K::Z, COMMAND);
    d.app.tool.set_roof_target(target);
    d.app.fit_roof_from_dsm(&dsm);
    settle_roof_fit(&mut d);
    assert!(d.app.roof_fit.is_some() && !d.app.roof_ghost().is_empty());
    d.app.switch_tool(Tool::select);
    assert!(d.app.roof_fit.is_none() && d.app.roof_ghost().is_empty());

    // So does another target, Esc or hiding the solid; frames alone do not.
    d.app.switch_tool(Tool::roof);
    let (tile, node) = target;
    let other = (tile, kernel::NodeId::Group(Default::default()));
    for (case, done) in [
        (0, true),
        (1, true),
        (2, true),
        (0, false),
        (1, false),
        (2, false),
    ] {
        d.app.tool.set_roof_target(target);
        d.app.fit_roof_from_dsm(&dsm);
        if done {
            settle_roof_fit(&mut d);
            d.frame(vec![]);
            assert!(!d.app.roof_ghost().is_empty(), "same target: kept");
        }
        assert!(d.app.roof_fit.is_some());
        match case {
            0 => d.app.tool.set_roof_target(other),
            1 => d.key(K::Escape),
            _ => d.app.scene.set_node_hidden(tile, node, true),
        }
        d.frame(vec![]);
        assert!(
            d.app.roof_fit.is_none() && d.app.roof_ghost().is_empty(),
            "case {case}, done: {done}"
        );
        d.app.scene.set_node_hidden(tile, node, false);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// Height over `(x, y)` of an L of two arms of the same area, a gable on each:
/// 12 x 6 m with the ridge along x, and north of it 6 x 12 m, higher, with the
/// ridge along y. `None` outside.
fn two_arms(x: f64, y: f64) -> Option<f64> {
    if (0.0..12.0).contains(&x) && (0.0..6.0).contains(&y) {
        Some(6.0 + 2.0 * (1.0 - (y - 3.0).abs() / 3.0))
    } else if (0.0..6.0).contains(&x) && (6.0..18.0).contains(&y) {
        Some(9.0 + 1.5 * (1.0 - (x - 3.0).abs() / 3.0))
    } else {
        None
    }
}

/// "From points" with a roof of several parts, the default, and with one roof.
#[test]
fn a_roof_of_several_parts_from_points_through_the_panel() {
    use egui::Key as K;
    use wangungis_tools::BestRoof;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("roof-fit-parts");
    d.app.cache_dir = Some(dir.join("cache"));
    let las = dir.join("rumah-l.las");
    write_points_las(&las, [48, 88], two_arms);
    d.app.import_cloud(las);
    settle_clouds(&mut d);
    let origin = d.app.scene.project().origin.expect("taken from the cloud");
    let at = |x: f64, y: f64| {
        [
            HOUSE[0] - origin.origin[0] + x,
            HOUSE[1] - origin.origin[1] + y,
        ]
    };
    d.app
        .scene
        .add_footprints(&[wangungis_tools::Prism {
            outer: vec![
                at(0.0, 0.0),
                at(12.0, 0.0),
                at(12.0, 6.0),
                at(6.0, 6.0),
                at(6.0, 18.0),
                at(0.0, 18.0),
            ],
            holes: vec![],
            height: 4.0,
            attrs: vec![],
        }])
        .unwrap();
    d.app.sync_edits();
    d.app.scene.clouds.snap = false;
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.frame(vec![]);
    let top = at(8.0, 2.0);
    d.app.scene.clouds.set_visible(0, false);
    d.click([top[0], top[1], 4.0]);
    d.app.scene.clouds.set_visible(0, true);
    d.app.switch_tool(Tool::roof);
    d.frame(vec![]);
    let target = d.app.tool.roof_target().expect("carried from Select");
    let block = d.counts();

    // Several parts, the default.
    press(&mut d, "rooffit.cloud");
    settle_roof_fit(&mut d);
    assert_eq!(d.app.error, None);
    let Some(roof::State::Done(_, found)) = &d.app.roof_fit else {
        panic!("no fit");
    };
    let BestRoof::Parts(parts) = &found.roof else {
        panic!("{:?}", found.roof);
    };
    assert!(parts.pieces.len() > 1 && parts.median < 0.05, "{parts:?}");
    let line = tf(
        "rooffit.parts_result",
        &[
            &t("rooffit.parts"),
            &parts.pieces.len(),
            &d.app.unit.format(parts.median),
            &d.app.unit.format(parts.p90),
            &parts.points,
        ],
    );
    assert!(d.text.contains(&line), "{}", d.text);
    assert_eq!(d.counts(), block, "nothing changes before Apply");
    assert!(!d.app.roof_ghost().is_empty());
    d.shot("atap-beberapa-bagian", SCREEN);
    press(&mut d, "rooffit.apply");
    assert_eq!(d.app.error, None);
    assert!(d.app.roof_fit.is_none() && d.app.roof_ghost().is_empty());
    let (lo, hi) = z_span(&d);
    assert!(lo.abs() < 1e-9 && (hi - 10.5).abs() < 0.1, "{lo} {hi}");
    let check = wangungis_io::cityjson::validate_project(d.app.scene.project());
    assert!(check.problems.is_empty(), "{:?}", check.problems);
    d.key_with(K::Z, COMMAND);
    assert_eq!(z_span(&d), (0.0, 4.0));
    assert_eq!(d.counts(), block);

    // Another choice drops a fit, shown or under way, and starts none.
    for (done, choice) in [(true, "rooffit.one"), (false, "rooffit.parts")] {
        d.app.tool.set_roof_target(target);
        d.app.fit_roof_from_clouds();
        if done {
            settle_roof_fit(&mut d);
            assert!(!d.app.roof_ghost().is_empty());
        }
        press(&mut d, choice);
        assert!(d.app.roof_fit.is_none() && d.app.roof_ghost().is_empty());
    }

    // One roof: as before, with no reason to give.
    press(&mut d, "rooffit.one");
    press(&mut d, "rooffit.cloud");
    settle_roof_fit(&mut d);
    assert_eq!(d.app.error, None);
    let Some(roof::State::Done(prism, found)) = &d.app.roof_fit else {
        panic!("no fit");
    };
    let BestRoof::One(fit, None) = &found.roof else {
        panic!("{:?}", found.roof);
    };
    assert_eq!(d.app.roof_ghost(), prism.outline(fit));
    for why in ["rooffit.no_parts", "rooffit.parts_farther"] {
        assert!(!d.text.contains(t(why)), "{}", d.text);
    }
    let eave = fit.eave_z + fit.ridge_h;
    press(&mut d, "rooffit.apply");
    assert_eq!(d.app.error, None);
    assert!((z_span(&d).1 - eave).abs() < 1e-6, "{:?}", z_span(&d));
    d.key_with(K::Z, COMMAND);
    assert_eq!(d.counts(), block);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_dsm_is_read_over_the_footprint_only_in_the_projects_crs() {
    let dir = temp_dir("dsm-points");
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [430_000.0, 9_137_000.0, 10.0],
    };
    let path = dir.join("d.tif");
    write_utm_dem(&path, Some((3072, 32749)));
    let read = |min, max, cap| roof::dsm_points(&path, &origin, min, max, cap).unwrap();
    // Pixel centres at 1, 3, ... m: 3 columns by 2 rows inside.
    let got = read([10.0, 10.0], [16.0, 14.0], 1_000_000);
    assert_eq!(got.points.len(), 6, "{:?}", got.points);
    assert!(got.total < 60, "not the whole raster: {}", got.total);
    assert_eq!(got.read, got.total, "nothing thinned");
    assert_eq!(got.assumed, None);
    // z is the value less the origin's.
    assert!(
        got.points
            .iter()
            .all(|p| (p[2] - (0.5 * (p[0] - 1.0) / 2.0 - 10.0)).abs() < 1e-9)
    );
    // Thinned to the cap, and nothing outside the raster.
    let thin = read([0.0, 0.0], [80.0, 60.0], 100);
    assert!(thin.points.len() <= 100);
    assert!(thin.read <= 100 && thin.read < thin.total, "{}", thin.read);
    assert!(read([500.0, 500.0], [510.0, 510.0], 100).points.is_empty());

    // No CRS in the file: taken as the project's, and told.
    write_utm_dem(&path, None);
    let got = read([10.0, 10.0], [16.0, 14.0], 1_000_000);
    assert_eq!((got.points.len(), got.assumed), (6, Some(32749)));

    // Another zone: moved to the project's as the DEM import does.
    let mut corner = [[430_000.0, 9_137_060.0]];
    wangungis_geo::Transformer::new(&Crs::from_epsg(32749).unwrap(), &Crs::wgs84())
        .transform(&mut corner)
        .unwrap();
    write_dem(
        &path,
        (80, 80),
        1e-5,
        corner[0],
        Some((2048, 4326)),
        |_, _| 25.0,
    );
    let got = read([20.0, 20.0], [30.0, 30.0], 1_000_000);
    // About 1.1 m pixels over 10 x 10 m.
    assert!(
        (60..100).contains(&got.points.len()),
        "{}",
        got.points.len()
    );
    assert!(
        got.points
            .iter()
            .all(|p| p[2] == 15.0 && (0..2).all(|k| p[k] >= 20.0 && p[k] <= 30.0))
    );
    std::fs::remove_dir_all(dir).unwrap();
}

/// egui clamps a typed "nan" to the top of the range: 1000 m here.
#[test]
fn a_length_that_is_no_number_keeps_the_old_one() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    d.app.switch_tool(facade::facade_tool);
    d.frame(vec![]);
    let floor = d.app.parts.facade.floor_height;
    let field = d
        .texts()
        .into_iter()
        .find(|(text, _)| text == "3.00")
        .expect("the floor height")
        .1;
    d.click_at(field.center());
    d.frame(vec![egui::Event::Text("nan".into())]);
    d.key(K::Enter);
    d.frame(vec![]);
    assert_eq!(d.app.parts.facade.floor_height, floor);
    assert_eq!(d.app.tool.facade_settings().unwrap().0.floor_height, floor);
    // And the settings, unchanged, leave a message alone.
    d.app.error = Some("kept".into());
    d.frame(vec![]);
    assert_eq!(d.app.error.as_deref(), Some("kept"));
}

/// A drag cut off by the selection going away is no edit for a later one.
#[test]
fn a_held_texture_position_dies_with_the_selection() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let target = wangungis_tools::tool::Target::Solid {
        tile: TileKey::ORIGIN,
        source: inference::SnapSource {
            object: Default::default(),
            element: inference::ElementRef::Face(Default::default()),
            instance: None,
        },
    };
    let held = (
        target,
        wangungis_tools::TexturePosition {
            shift: [1.0, 0.0],
            rotation_deg: 0.0,
            scale: 1.0,
        },
    );
    // Nothing is selected.
    d.app.texture.held = Some(held);
    d.frame(vec![]);
    assert!(d.app.texture.held.is_none(), "no textured face selected");
    d.app.texture.held = Some(held);
    let empty = Scene::new(Project::new(None).unwrap());
    d.app.adopt(empty);
    assert!(d.app.texture.held.is_none(), "another project");
}

/// An error wider than the window wraps in the hint row instead of the hint, and
/// is not repeated in the status bar.
#[test]
fn a_long_error_is_not_cut_off_at_the_right_edge() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let long = [t("error.roof_in_building"), t("error.roof_not_box")].join("; ");
    let hint = d.app.tool.hint().to_string();
    d.app.error = Some(long.clone());
    for _ in 0..3 {
        d.frame(vec![]);
    }
    let texts = d.texts();
    let shown: Vec<_> = texts.iter().filter(|(text, _)| *text == long).collect();
    assert_eq!(shown.len(), 1, "{texts:?}");
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN);
    assert!(screen.contains_rect(shown[0].1), "{shown:?}");
    assert!(!texts.iter().any(|(text, _)| *text == hint), "{texts:?}");
    d.app.error = None;
    assert!(d.texts().iter().any(|(text, _)| *text == hint));
}

/// Smoke steps 62 and 65: a window copied into a row with a typed count, one
/// undo for the row, a canopy and a sill, and all of it after save and reopen.
#[test]
fn a_row_of_windows_a_canopy_and_a_sill_survive_reopening() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    draw_a_box(&mut d);
    // From far away the copy snaps to a corner instead of where it is clicked.
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.frame(vec![]);
    d.app.switch_tool(Tool::window);
    d.click([2.8, 2.0, 1.5]);
    d.value("0,6;0,6;0,9");
    assert_eq!(d.app.error, None);
    let one = d.counts();

    d.letter(K::Space, " ");
    d.click([2.8, 2.0, 1.2]);
    d.letter(K::M, "m");
    d.letter(K::C, "c");
    assert!(d.app.tool.copying());
    d.click([2.8, 2.0, 1.2]);
    d.click([3.9, 2.0, 1.2]);
    assert_eq!(d.app.error, None);
    let two = d.counts();
    let each = two.1 - one.1;
    assert!(each > 0);
    d.value("3x");
    assert_eq!(d.app.error, None);
    let row = d.counts();
    assert_eq!(row.1, one.1 + 3 * each, "three copies");
    d.dump("window-row");
    d.key_with(K::Z, COMMAND);
    assert_eq!(d.counts(), one, "one undo takes the whole row");
    d.key_with(K::Z, COMMAND | egui::Modifiers::SHIFT);
    assert_eq!(d.counts(), row);

    d.app.switch_tool(facade::parts_tool);
    // The row of settings moves the view down.
    d.frame(vec![]);
    for (kind, at) in [(3, [4.5, 2.0, 2.5]), (4, [4.5, 2.0, 0.6])] {
        d.app.parts.picked = kind;
        d.app.settings_changed();
        let before = d.counts().1;
        d.click(at);
        assert_eq!(d.app.error, None, "part {kind}");
        assert_eq!(d.counts().1, before + 12, "part {kind} is one box");
    }
    // Each window where it belongs, and which parts the building has.
    let check = |d: &mut Driver| {
        d.letter(K::Space, " ");
        d.frame(vec![]);
        let mut xs = Vec::new();
        for x in [2.8, 3.9, 5.0, 6.1] {
            // Not a double click on the last one.
            d.time += 1.0;
            d.click([x, 2.0, 1.2]);
            let o = d.app.tool.selected_opening().expect("a window");
            let off = |got: f64, want: f64, by: f64| (got - want).abs() > by;
            // The typed sizes are exact; a click is good to a pixel, 2 cm here,
            // and the third copy is off by three.
            assert!(!off(o.at.x, x, 0.1), "{o:?} at {x}");
            assert!(!off(o.spec.width, 0.6, 1e-6), "{o:?}");
            assert!(!off(o.spec.height, 0.6, 1e-6), "{o:?}");
            assert!(!off(o.spec.sill, 0.9, 1e-6), "{o:?}");
            xs.push(o.at.x);
        }
        for w in xs.windows(3) {
            assert!((w[2] - 2.0 * w[1] + w[0]).abs() < 1e-6, "even row: {xs:?}");
        }
        let top = d.app.outline_rows[0].node;
        d.app.outline_toggle(TileKey::ORIGIN, top);
        let mut names: Vec<_> = d.app.outline_rows.iter().map(|r| r.name.clone()).collect();
        names.retain(|n| [t("part.canopy"), t("part.sill")].contains(&n.as_str()));
        names.sort();
        let mut want = [t("part.sill"), t("part.canopy")];
        want.sort_unstable();
        assert_eq!(names, want);
    };
    check(&mut d);
    let full = d.counts();

    let path = temp_dir("deret-jendela").join("m.hew");
    d.app.save_to(&path);
    assert_eq!(d.app.error, None);
    d.app.adopt(Scene::new(Project::new(None).unwrap()));
    assert_eq!(d.counts().1, 0, "an empty project in between");
    d.app.open_path(&path);
    d.frame(vec![]);
    assert_eq!(d.app.error, None);
    assert_eq!(d.counts(), full);
    check(&mut d);
}

/// Zoom to selection and scroll zoom in a model with things far apart.
#[test]
fn zoom_to_selection_and_toward_the_cursor() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let ctx = d.ctx.clone();
    let building = |x: f64, y: f64| wangungis_tools::Prism {
        outer: vec![[x, y], [x + 10.0, y], [x + 10.0, y + 10.0], [x, y + 10.0]],
        holes: vec![],
        height: 8.0,
        attrs: vec![],
    };
    d.app
        .scene
        .add_footprints(&[building(0.0, 0.0), building(500.0, -500.0)])
        .unwrap();
    d.app.sync_edits();
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.frame(vec![]);
    let corners = |lo: [f64; 2]| {
        (0..8).map(move |i| {
            [
                lo[0] + 10.0 * (i & 1) as f64,
                lo[1] + 10.0 * (i >> 1 & 1) as f64,
                8.0 * (i >> 2 & 1) as f64,
            ]
        })
    };
    let (a, b) = ([0.0, 0.0], [500.0, -500.0]);
    let span = |d: &Driver, lo| {
        corners(lo)
            .map(|p| egui::Rect::from_min_size(d.pixel(p), egui::Vec2::ZERO))
            .reduce(|x, y| x.union(y))
            .unwrap()
    };

    // Nothing picked: off in the menu, and the key does nothing.
    let overview = d.app.orbit;
    assert!(!d.app.menu_state(&ctx).zoom_selection);
    d.key_with(K::Z, egui::Modifiers::SHIFT);
    assert_eq!(d.app.orbit, overview);
    let below_list = d
        .button(&with_key(Action::ZoomSelection, "menu.zoom_selection"))
        .center();
    d.click_at(below_list);
    assert_eq!(d.app.orbit, overview);

    d.key(K::Space);
    d.click([5.0, 5.0, 8.0]);
    assert_eq!(picked(&d).len(), 1);
    assert!(d.app.menu_state(&ctx).zoom_selection);

    // Not while a text box has the keyboard.
    ctx.memory_mut(|m| m.request_focus(tag_name_id()));
    d.frame(vec![]);
    assert!(ctx.text_edit_focused());
    d.key_with(K::Z, egui::Modifiers::SHIFT);
    assert_eq!(d.app.orbit, overview);
    ctx.memory_mut(|m| m.surrender_focus(tag_name_id()));
    d.frame(vec![]);

    let framed = |d: &Driver| {
        let view = d.app.view_rect;
        let near = span(d, a);
        assert!(view.contains_rect(near), "{near} in {view}");
        assert!(near.height() > 0.3 * view.height(), "{near} in {view}");
        assert!(!view.intersects(span(d, b)), "the other one is out of view");
        // The far plane still holds the whole model.
        let cam = d.app.orbit.camera(view.width() / view.height());
        let far = (0..3)
            .map(|k| (cam.eye[k] - [510.0, -490.0, 0.0][k]).powi(2))
            .sum::<f64>()
            .sqrt();
        assert!(f64::from(cam.far) > far);
    };
    d.key_with(K::Z, egui::Modifiers::SHIFT);
    d.frame(vec![]);
    framed(&d);
    assert_eq!(
        (d.app.orbit.yaw, d.app.orbit.pitch),
        (overview.yaw, overview.pitch)
    );

    // The same from the button under the Outliner and from a row's own menu.
    d.app.orbit = overview;
    d.frame(vec![]);
    let below_list = d
        .button(&with_key(Action::ZoomSelection, "menu.zoom_selection"))
        .center();
    d.click_at(below_list);
    d.frame(vec![]);
    framed(&d);

    d.app.orbit = overview;
    d.app.tool.reset();
    d.frame(vec![]);
    let name = d.app.outline_rows[0].name.clone();
    let row = d
        .texts()
        .into_iter()
        .find(|(text, _)| text.starts_with(&name))
        .expect("the first row is drawn")
        .1
        .center();
    let right = |pressed| egui::Event::PointerButton {
        pos: row,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    d.frame(vec![egui::Event::PointerMoved(row)]);
    d.frame(vec![right(true)]);
    d.frame(vec![right(false)]);
    d.frame(vec![]);
    let item = d
        .buttons
        .values()
        .filter(|x| x.0 == with_key(Action::ZoomSelection, "menu.zoom_selection"))
        .map(|x| x.2.center())
        .find(|p| p.distance(below_list) > 1.0)
        .expect("the row menu has the item");
    d.click_at(item);
    d.frame(vec![]);
    assert_eq!(picked(&d).len(), 1);
    framed(&d);

    // Scroll: what is under the cursor stays there, and can be reached.
    d.app.orbit = overview;
    d.app.tool.reset();
    d.frame(vec![]);
    let roof = [505.0, -495.0, 8.0];
    let at = d.pixel(roof);
    assert!(d.app.view_rect.contains(at));
    d.frame(vec![egui::Event::PointerMoved(at)]);
    // One small step: `distance` becomes the view depth of the roof, shortened as
    // much as a plain zoom would.
    let before = d.app.orbit;
    let cam = before.camera(1.0);
    let ahead = {
        let f: [f64; 3] = std::array::from_fn(|k| before.target[k] - cam.eye[k]);
        let n = f.iter().map(|v| v * v).sum::<f64>().sqrt();
        (0..3)
            .map(|k| (roof[k] - cam.eye[k]) * f[k] / n)
            .sum::<f64>()
    };
    let wheel = |y: f32| egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, y),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    };
    d.frame(vec![wheel(50.0)]);
    for _ in 0..30 {
        d.frame(vec![]);
    }
    let got = d.app.orbit.distance / ahead;
    assert!((got - 0.9).abs() < 0.01, "{got}");
    // Over the sky it zooms as before, toward the plane through the target.
    d.app.orbit = before;
    let sky = d.app.view_rect.center_top() + egui::vec2(0.0, 3.0);
    d.frame(vec![egui::Event::PointerMoved(sky)]);
    d.frame(vec![wheel(50.0)]);
    for _ in 0..30 {
        d.frame(vec![]);
    }
    let got = d.app.orbit.distance / before.distance;
    assert!((got - 0.9).abs() < 0.01, "{got}");
    d.app.orbit = before;
    d.frame(vec![egui::Event::PointerMoved(at)]);
    for _ in 0..60 {
        d.frame(vec![wheel(80.0)]);
    }
    for _ in 0..30 {
        d.frame(vec![]);
    }
    // The cursor is f32: its rounding grows with the zoom, here a thousandfold.
    assert!(d.pixel(roof).distance(at) < 2.0, "{} {at}", d.pixel(roof));
    let eye = d.app.orbit.eye();
    let away = (0..3)
        .map(|k| (eye[k] - roof[k]).powi(2))
        .sum::<f64>()
        .sqrt();
    assert!(away < 2.0, "{away}");
}

// ------------------------------------------------------------ footprint layers

fn settle_layers(d: &mut Driver) {
    let start = std::time::Instant::now();
    loop {
        d.frame(vec![]);
        if !d.app.layers.iter().any(|l| l.loading()) {
            break;
        }
        assert!(start.elapsed().as_secs() < 120, "layers did not load");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // What came in shows, and zoom extents has run.
    d.frame(vec![]);
}

/// Picks `file` as a layer and answers the CRS window of a blank project.
fn import_layer(d: &mut Driver, file: &Path) {
    pick_footprints(d, file);
    assert_eq!(d.app.error, None);
    d.app.footprint_dialog.as_mut().unwrap().layer = true;
    d.app.footprint_ok();
    if d.app.crs_dialog.is_some() {
        d.app.crs_ok();
    }
    settle_layers(d);
}

/// Pixels the blue fill tints.
fn blue_pixels(d: &Driver) -> usize {
    let (_, _, px) = d.pixels();
    px.chunks(4)
        // A tint over the background, not the saturated blue of the z axis.
        .filter(|p| p[0] > 150 && i32::from(p[2]) - i32::from(p[0]) > 30)
        .count()
}

/// Squares in EPSG:32650: `n` of them, 10 m wide, in rows of 200, with `props`.
fn write_utm50(path: &Path, n: usize, props: &str) {
    let features: Vec<String> = (0..n)
        .map(|i| {
            let x = 555_000.123 + (i % 200) as f64 * 15.0;
            let y = 14_000.456 + (i / 200) as f64 * 15.0;
            format!(
                r#"{{"type":"Feature","properties":{props},"geometry":{{"type":"Polygon","coordinates":[[[{x},{y}],[{},{y}],[{},{}],[{x},{}],[{x},{y}]]]}}}}"#,
                x + 10.0,
                x + 10.0,
                y + 10.0,
                y + 10.0
            )
        })
        .collect();
    let text = format!(
        r#"{{"type":"FeatureCollection","crs":{{"type":"name","properties":{{"name":"urn:ogc:def:crs:EPSG::32650"}}}},"features":[{}]}}"#,
        features.join(",")
    );
    std::fs::write(path, text).unwrap();
}

#[test]
fn a_footprint_layer_from_import_to_reopen() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("layer");
    let file = dir.join("bangunan.geojson");
    write_geojson(&file);
    import_layer(&mut d, &file);

    assert_eq!(d.app.error, None);
    assert_eq!(d.app.scene.project().origin.unwrap().epsg, 32749);
    // No scene object, nothing to undo.
    assert_eq!(solids(&d), 0);
    assert!(!d.app.scene.can_undo() && d.app.unsaved);
    let layer = &d.app.layers[0];
    assert_eq!(layer.name(), "bangunan.geojson");
    // The file names it itself.
    assert_eq!(layer.epsg, None);
    let data = layer.data.as_ref().unwrap();
    assert_eq!((data.polygons.len(), data.skipped), (3, 1));
    assert_eq!(data.mesh.triangle_count(), 6);
    assert!(blue_pixels(&d) > 200, "{}", blue_pixels(&d));
    for _ in 0..3 {
        d.frame(vec![]);
    }
    assert!(d.text.contains("3 poligon"), "{}", d.text);

    let project = dir.join("kota.hew");
    d.app.save_to(&project);
    assert_eq!(d.app.error, None);
    assert!(!d.app.unsaved);
    let companion = layers::companion_path(&project);
    let text = std::fs::read_to_string(&companion).unwrap();
    let saved: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        saved,
        serde_json::json!({"layers": [{"path": "bangunan.geojson", "visible": true, "epsg": null}]})
    );

    let id = d.app.layers[0].id;
    d.app.set_layer_visible(id, false);
    d.frame(vec![]);
    assert_eq!(blue_pixels(&d), 0);
    assert!(d.app.unsaved && d.app.bounds().is_none());
    d.app.save_to(&project);

    d.app.new_project();
    assert!(d.app.layers.is_empty());
    d.app.open_path(&project);
    settle_layers(&mut d);
    assert_eq!(d.app.error, None);
    assert!(!d.app.unsaved && !d.app.layers[0].visible);
    assert_eq!(blue_pixels(&d), 0);
    let id = d.app.layers[0].id;
    d.app.set_layer_visible(id, true);
    // Zoom extents and zoom to the layer both frame it.
    d.app.fit_pending = true;
    d.frame(vec![]);
    assert!(blue_pixels(&d) > 200);
    d.app.orbit = Orbit::default();
    d.app.zoom_layer(id);
    d.frame(vec![]);
    assert!(blue_pixels(&d) > 200);

    d.app.remove_layer(id);
    d.frame(vec![]);
    assert_eq!(blue_pixels(&d), 0);
    d.app.save_to(&project);
    assert_eq!(d.app.error, None);
    assert!(!companion.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Far from the CRS's zero the millimeters stay, and `ground_z` is the height.
#[test]
fn a_footprint_layer_keeps_millimeters_and_ground_z() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("layer-z");
    let file = dir.join("tapak.geojson");
    write_utm50(&file, 1, r#"{"ground_z":12.5}"#);
    import_layer(&mut d, &file);

    let origin = d.app.scene.project().origin.unwrap();
    assert_eq!(origin.epsg, 32650);
    let data = d.app.layers[0].data.as_ref().unwrap();
    let p = &data.polygons[0];
    assert_eq!(p.z, 12.5 - origin.origin[2]);
    let lowest = |k: usize| p.outer.iter().map(|v| v[k]).fold(f64::MAX, f64::min);
    assert!((lowest(0) + origin.origin[0] - 555_000.123).abs() < 1e-6);
    assert!((lowest(1) + origin.origin[1] - 14_000.456).abs() < 1e-6);
    let (lo, hi) = data.mesh.bounds().unwrap();
    assert!((hi[0] - lo[0] - 10.0).abs() < 1e-3, "{lo:?} {hi:?}");
    assert!((lo[0] - lowest(0)).abs() < 1e-3 && (lo[2] - 12.5).abs() < 1e-3);

    // Text and a missing property mean 0.
    let text = dir.join("teks.geojson");
    write_utm50(&text, 1, r#"{"ground_z":"12.5"}"#);
    import_layer(&mut d, &text);
    assert_eq!(d.app.layers[1].data.as_ref().unwrap().polygons[0].z, 0.0);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_footprint_layer_that_cannot_be_read_is_kept_and_recovery_brings_layers_back() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("layer-hilang");
    let file = dir.join("tapak.geojson");
    write_utm50(&file, 2, "{}");
    let auto = dir.join("autosave.bin");
    d.app.autosave = Some(auto.clone());
    import_layer(&mut d, &file);
    d.app.autosaved_at = -1e9;
    d.frame(vec![]);
    assert!(layers::companion_path(&auto).exists());

    let project = dir.join("kota.hew");
    d.app.save_to(&project);
    // A save takes the autosave away, its layer list included.
    assert!(!layers::companion_path(&auto).exists());

    d.app.autosave_stale = true;
    d.app.autosaved_at = -1e9;
    d.frame(vec![]);
    d.app.new_project();
    d.app.recover();
    settle_layers(&mut d);
    assert_eq!(d.app.error, None);
    assert!(d.app.layers[0].data.is_some() && d.app.unsaved);
    d.app.drop_autosave();
    assert!(!layers::companion_path(&auto).exists());

    // The source went away: a message, the project opens, and saving keeps it.
    std::fs::remove_file(&file).unwrap();
    d.app.open_path(&project);
    settle_layers(&mut d);
    let e = d.app.error.clone().unwrap_or_default();
    assert!(e.contains("tapak.geojson"), "{e}");
    assert_eq!(d.app.source.path.as_deref(), Some(project.as_path()));
    assert!(d.app.layers[0].data.is_none());
    d.frame(vec![]);
    assert!(d.text.contains("Tidak terbaca"), "{}", d.text);
    d.app.save_to(&project);
    let companion = layers::companion_path(&project);
    let text = std::fs::read_to_string(&companion).unwrap();
    assert!(text.contains("tapak.geojson"), "{text}");

    // A broken list: a message, the project opens, and saving leaves the file.
    std::fs::write(&companion, "{ rusak").unwrap();
    d.app.open_path(&project);
    let e = d.app.error.clone().unwrap_or_default();
    assert!(e.contains("footprints.json"), "{e}");
    assert!(d.app.layers.is_empty() && d.app.scene.project().origin.is_some());
    d.app.save_to(&project);
    assert_eq!(std::fs::read_to_string(&companion).unwrap(), "{ rusak");

    // Saving a layer over it puts it aside.
    d.app.layers.push(layers::FootprintLayer::missing(&file));
    d.app.save_to(&project);
    assert_eq!(d.app.error, None);
    let aside = companion.with_extension("json.bak");
    assert_eq!(std::fs::read_to_string(&aside).unwrap(), "{ rusak");
    assert!(
        std::fs::read_to_string(&companion)
            .unwrap()
            .contains("tapak.geojson")
    );

    // As wangungis-automodel may write it: no epsg, so the file's own CRS.
    write_utm50(&file, 2, "{}");
    std::fs::write(
        &companion,
        r#"{"layers":[{"path":"tapak.geojson","visible":true}]}"#,
    )
    .unwrap();
    d.app.open_path(&project);
    settle_layers(&mut d);
    assert_eq!(d.app.error, None);
    assert_eq!(d.app.layers[0].data.as_ref().unwrap().polygons.len(), 2);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn twenty_thousand_footprints_load_as_a_layer() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let dir = temp_dir("layer-banyak");
    let file = dir.join("kota.geojson");
    write_utm50(&file, 20_000, "{}");
    let start = std::time::Instant::now();
    import_layer(&mut d, &file);
    eprintln!("20000 footprints: {:?}", start.elapsed());
    assert!(start.elapsed().as_secs() < 90);
    let data = d.app.layers[0].data.as_ref().unwrap();
    assert_eq!(data.polygons.len(), 20_000);
    assert_eq!(data.mesh.triangle_count(), 40_000);
    assert_eq!(solids(&d), 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The real file, when it is here: `cargo test -- --ignored --nocapture real_footprint`.
#[test]
#[ignore]
fn real_footprint_layer_numbers() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../data/bontang-lod/tapak-rapi.geojson");
    if !file.exists() {
        return;
    }
    let start = std::time::Instant::now();
    pick_footprints(&mut d, &file);
    let read = start.elapsed();
    d.app.footprint_dialog.as_mut().unwrap().layer = true;
    d.app.footprint_ok();
    d.app.crs_ok();
    settle_layers(&mut d);
    let data = d.app.layers[0].data.as_ref().unwrap();
    eprintln!(
        "read {read:?}, total {:?}: {} polygons, {} skipped, {} triangles, {} blue px",
        start.elapsed(),
        data.polygons.len(),
        data.skipped,
        data.mesh.triangle_count(),
        blue_pixels(&d)
    );
}

/// Snapping rests while the view is dragged, and comes back when it is let go.
#[test]
fn no_snapping_while_the_view_is_dragged() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    d.letter(egui::Key::R, "r");
    d.click([2.0, 2.0, 0.0]);
    d.value("5;4");
    d.hover([7.0, 6.0, 0.0]);
    let at = d.pixel([7.0, 6.0, 0.0]);
    let snapped = d.app.tool.preview().snap.expect("the corner snaps");
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Middle,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let yaw = d.app.orbit.yaw;
    d.frame(vec![button(at, true)]);
    let mut to = at;
    for _ in 0..6 {
        to.x += 20.0;
        d.frame(vec![egui::Event::PointerMoved(to)]);
    }
    assert!((yaw - d.app.orbit.yaw).abs() > 0.5, "the view turned");
    assert_eq!(d.app.tool.preview().snap, Some(snapped), "not fed");
    d.frame(vec![button(to, false)]);
    d.frame(vec![]);
    assert_ne!(d.app.tool.preview().snap, Some(snapped), "snaps again");
}

/// Whole-frame times of one turn around a project, dragged with the middle button
/// as a user orbits: egui run (UI, overlay and the model's CPU side), tessellation,
/// painting egui, and the wait for the GPU. Run by hand, on a real GPU:
/// `WANGUNGIS_BENCH_PROJECT=<.hew> cargo test --release -p wangungis orbit_frame_times -- --ignored --nocapture`
#[test]
#[ignore = "benchmark: needs a real GPU and WANGUNGIS_BENCH_PROJECT"]
fn orbit_frame_times() {
    use std::time::Instant;
    const FRAMES: usize = 240;
    let Some(path) = std::env::var_os("WANGUNGIS_BENCH_PROJECT") else {
        eprintln!("set WANGUNGIS_BENCH_PROJECT to a .hew file");
        return;
    };
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let cache = std::env::temp_dir().join(format!("wangungis-bench-{}", std::process::id()));
    d.app.cache_dir = Some(cache.clone());
    d.screen = egui::vec2(1920.0, 1080.0);
    // A new context, so that its textures are kept for painting, and without the
    // accessibility tree, which the app builds only for a screen reader.
    d.ctx = egui::Context::default();
    d.shots = true;
    d.app.open_path(Path::new(&path));
    assert_eq!(d.app.error, None);
    // Until the clouds and layers are read; then fit again, as their boxes are known.
    loop {
        d.frame(vec![]);
        if !d.app.scene.clouds.busy() && !d.app.layers.iter().any(|l| l.loading()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.frame(vec![]);

    let start = egui::pos2(300.0, 540.0);
    let step = (std::f64::consts::TAU / 0.008 / FRAMES as f64) as f32;
    let button = egui::Event::PointerButton {
        pos: start,
        button: egui::PointerButton::Middle,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    };
    d.frame(vec![egui::Event::PointerMoved(start)]);
    d.frame(vec![button]);
    let mut at = start;
    // A few frames past egui's drag threshold, not timed.
    let warm = 10;
    let mut times: [Vec<f64>; 8] = Default::default();
    let mut yaw = 0.0;
    for n in 0..warm + FRAMES {
        if n == warm {
            yaw = d.app.orbit.yaw;
        }
        at.x += step;
        d.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, d.screen)),
            time: Some(d.time),
            predicted_dt: 0.05,
            events: vec![egui::Event::PointerMoved(at)],
            ..Default::default()
        };
        let t0 = Instant::now();
        let app = &mut d.app;
        let mut output = d.ctx.run_ui(input, |ui| app.shell(ui));
        let t1 = Instant::now();
        d.pending.append(std::mem::take(&mut output.textures_delta));
        let jobs = d.ctx.tessellate(output.shapes, 1.0);
        let t2 = Instant::now();
        let _target = d.paint(&jobs, [1920, 1080], 1.0);
        let t3 = Instant::now();
        let wait = |d: &Driver| {
            d.app
                .rs
                .device
                .poll(wgpu::PollType::wait_indefinitely())
                .unwrap();
        };
        wait(&d);
        let t4 = Instant::now();
        // Outside the frame: the model alone again, to split it from the UI.
        d.app.render();
        let t5 = Instant::now();
        wait(&d);
        let t6 = Instant::now();
        if n >= warm {
            for (list, (a, b)) in times.iter_mut().zip([
                (t0, t4),
                (t0, t1),
                (t1, t2),
                (t2, t3),
                (t3, t4),
                (t4, t5),
                (t5, t6),
                (t4, t6),
            ]) {
                list.push((b - a).as_secs_f64() * 1000.0);
            }
        }
    }
    let turned = (yaw - d.app.orbit.yaw).abs();
    assert!(turned > 6.0, "one turn, got {turned} rad");
    println!(
        "{}: {} triangles, {} tiles",
        Path::new(&path).display(),
        d.counts().1,
        d.app.tile_count()
    );
    for (name, mut ms) in [
        "frame",
        "  egui run (ui+overlay+render cpu)",
        "  tessellate",
        "  paint egui (cpu)",
        "  gpu wait",
        "model alone: render cpu",
        "model alone: gpu wait",
        "model alone: total",
    ]
    .into_iter()
    .zip(times)
    {
        ms.sort_by(f64::total_cmp);
        let p95 = ms[ms.len() * 95 / 100 - 1];
        println!(
            "{name:<36} median {:>7.2} ms  p95 {p95:>7.2} ms",
            ms[ms.len() / 2]
        );
    }
    let _ = std::fs::remove_dir_all(cache);
}

/// The View menu picks the theme, the viewport's background follows it (also
/// when the system changes under "follow system"), and the choice is kept.
#[test]
fn the_view_menu_switches_the_theme() {
    use egui::ThemePreference as P;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let file = temp_dir("theme").join("theme");
    d.app.theme_file = Some(file.clone());
    let background = |d: &Driver| d.pixels().2[..3].to_vec();
    let (light, dark) = ([237, 240, 242], [31, 33, 38]);
    assert_eq!(background(&d), light, "a silent system means light");

    d.system = Some(egui::Theme::Dark);
    d.frame(vec![]);
    assert_eq!(background(&d), dark);
    assert!(d.ctx.global_style().visuals.dark_mode);

    let pick = |d: &mut Driver, key: &str| {
        for label in [t("menu.view"), t(key)] {
            d.frame(vec![]);
            let (_, at) = d
                .texts()
                .into_iter()
                .find(|(text, _)| text == label)
                .unwrap_or_else(|| panic!("no {label:?} on screen"));
            d.click_at(at.center());
        }
        d.frame(vec![]);
    };
    for (key, choice, want) in [
        ("menu.theme_light", P::Light, light),
        ("menu.theme_dark", P::Dark, dark),
        ("menu.theme_system", P::System, dark),
    ] {
        pick(&mut d, key);
        assert_eq!(d.ctx.options(|o| o.theme_preference), choice);
        assert_eq!(background(&d), want, "{key}");
        assert_eq!(theme::read(&file), choice, "kept for the next start");
    }
    d.system = Some(egui::Theme::Light);
    d.frame(vec![]);
    assert_eq!(background(&d), light);
}

/// With `WANGUNGIS_UI_SHOT=dir`: a small model in both themes, to look at.
#[test]
fn theme_shots() {
    if std::env::var_os("WANGUNGIS_UI_SHOT").is_none() {
        return;
    }
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    use egui::Key as K;
    d.letter(K::R, "r");
    d.click([2.0, 2.0, 0.0]);
    d.hover([3.0, 3.0, 0.0]);
    d.value("5;4");
    d.letter(K::P, "p");
    d.click([3.5, 3.0, 0.0]);
    d.value("3");
    d.letter(K::L, "l");
    d.click([9.0, 2.0, 0.0]);
    d.click([9.0, 7.0, 0.0]);
    d.key(K::Escape);
    d.app.error = Some("Contoh galat".into());
    d.app.unsaved = true;
    for (name, system) in [("light", egui::Theme::Light), ("dark", egui::Theme::Dark)] {
        d.system = Some(system);
        d.letter(K::Space, " ");
        d.click([3.5, 2.0, 1.5]);
        d.shot(&format!("theme-{name}-selected"), SCREEN);
        d.letter(K::L, "l");
        d.hover([7.0, 2.0, 3.0]);
        d.hover([7.0, 2.0, 0.0]);
        d.shot(&format!("theme-{name}-snap"), SCREEN);
        d.key(K::Escape);
    }
}

/// View > Parallel, then draw, box-select, look straight down and scroll, all
/// through the same events as in perspective.
#[test]
fn drawing_and_box_select_work_in_a_parallel_view() {
    use egui::Key as K;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let ctx = d.ctx.clone();
    d.app.apply(&ctx, Action::Parallel(true));
    d.frame(vec![]);
    assert!(d.app.orbit.parallel && d.app.menu_state(&ctx).parallel);

    draw_a_box(&mut d);
    close(d.extents(), [5.0, 4.0, 3.0]);
    assert!(d.model_pixels() > 200);

    d.letter(K::Space, " ");
    let corners = (0..8).map(|i| {
        d.pixel(std::array::from_fn(|k| {
            let (lo, size) = ([2.0, 2.0, 0.0], [5.0, 4.0, 3.0]);
            lo[k] + if i >> k & 1 == 1 { size[k] } else { 0.0 }
        }))
    });
    let around = egui::Rect::from_points(&corners.collect::<Vec<_>>()).expand(10.0);
    window_box(&mut d, around);
    assert_eq!(picked(&d).len(), 1, "{:?}", d.app.error);

    d.app.apply(&ctx, Action::View(0));
    d.frame(vec![]);
    assert_eq!(d.app.orbit.pitch, std::f64::consts::FRAC_PI_2);
    assert!(d.model_pixels() > 200);
    let (a, b) = (d.pixel([2.0, 2.0, 3.0]), d.pixel([7.0, 2.0, 3.0]));
    assert!((a.y - b.y).abs() < 0.01 && b.x > a.x, "{a} {b}");

    // Scrolling over a corner keeps it under the cursor.
    let at = d.pixel([7.0, 6.0, 3.0]);
    d.frame(vec![egui::Event::PointerMoved(at)]);
    let before = d.app.orbit.distance;
    d.frame(vec![egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, 50.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    }]);
    for _ in 0..30 {
        d.frame(vec![]);
    }
    assert!(d.app.orbit.distance < before);
    assert!(d.pixel([7.0, 6.0, 3.0]).distance(at) < 0.5);

    // A new project keeps the projection; the menu takes it back.
    d.app.apply(&ctx, Action::Parallel(false));
    d.frame(vec![]);
    assert!(!d.app.orbit.parallel);
}

/// View > face style: drawn and picked that way, also in the next project.
#[test]
fn face_styles_change_what_is_drawn_and_picked() {
    use wangungis_render::FaceStyle;
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let ctx = d.ctx.clone();
    draw_a_box(&mut d);
    let down = || PickRay {
        origin: Point3::new(4.0, 4.0, 50.0),
        direction: Vec3::new(0.0, 0.0, -1.0),
    };
    for (style, pickable) in [
        (FaceStyle::Wireframe, false),
        (FaceStyle::XRay, true),
        (FaceStyle::Shaded, true),
        (FaceStyle::Textured, true),
    ] {
        d.app.apply(&ctx, Action::Style(style));
        d.frame(vec![]);
        assert_eq!(d.app.menu_state(&ctx).face_style, style);
        assert_eq!(d.app.scene.pick_face(&down()).is_some(), pickable);
    }

    let filled = d.pixels().2;
    d.app.apply(&ctx, Action::Style(FaceStyle::Wireframe));
    d.frame(vec![]);
    assert!(d.pixels().2 != filled, "no faces drawn");
    // Another project's scene gets the style too.
    let project = Project::open(&d.app.scene.project().save()).unwrap();
    d.app.adopt(Scene::new(project));
    d.frame(vec![]);
    assert_eq!(d.app.menu_state(&ctx).face_style, FaceStyle::Wireframe);
    assert!(d.app.scene.pick_face(&down()).is_none());
    assert!(d.app.scene.surface_depth(&down()).is_some());
}

/// A file with a section plane shows cut and filled, and saves as it was. On a
/// GPU without the stencil format it says so, once.
#[test]
fn a_saved_section_plane_cuts_the_view() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };

    let mut project = Project::new(None).unwrap();
    let doc = project
        .tile_mut(wangungis_scene::project::TileKey::ORIGIN)
        .unwrap();
    let ring = [(0.0, 0.0), (5.0, 0.0), (5.0, 4.0), (0.0, 4.0)];
    let ring = ring.map(|(x, y)| Point3::new(x, y, 0.0));
    let sk = doc.add_sketch(kernel::Plane::from_polygon(&ring).unwrap());
    for k in 0..4 {
        let s = doc.sketch_mut(sk).unwrap();
        s.add_segment(ring[k], ring[(k + 1) % 4]).unwrap();
    }
    let region = doc.extrudable_regions(sk).unwrap()[0];
    doc.extrude_region(sk, region, 3.0).unwrap();
    project
        .set_section(Some(wangungis_scene::project::Section {
            point: [0.0, 0.0, 1.5],
            normal: [0.0, 0.0, 1.0],
            active: true,
        }))
        .unwrap();
    let dir = temp_dir("potongan");
    let file = dir.join("potong.hew");
    let bytes = project.save();
    std::fs::write(&file, &bytes).unwrap();

    let fill = |d: &Driver| {
        let (_, _, px) = d.pixels();
        px.chunks(4)
            .filter(|p| p[0].abs_diff(158) <= 2 && p[1].abs_diff(92) <= 2 && p[2].abs_diff(77) <= 2)
            .count()
    };
    d.app.open_path(&file);
    d.frame(vec![]);
    d.frame(vec![]);
    if d.app.renderer.can_fill() {
        assert!(fill(&d) > 500, "{}", fill(&d));
        assert_eq!(d.app.notice, None);
    }
    d.app.save_to(&file);
    assert_eq!(std::fs::read(&file).unwrap(), bytes, "byte-identical");

    d.app = App::with_render_state(render_state_with(wgpu::Features::empty()).unwrap());
    d.app.open_path(&file);
    d.frame(vec![]);
    d.frame(vec![]);
    assert_eq!(fill(&d), 0);
    let told = d.app.notice.as_deref();
    assert_eq!(told, Some(t("status.no_section_fill")));
    d.app.notice = None;
    d.frame(vec![]);
    assert_eq!(d.app.notice, None, "told once");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The section tool from its menu entry and the mouse, and the View commands on
/// the plane it places.
#[test]
fn a_section_plane_placed_and_managed_from_the_menu() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let ctx = d.ctx.clone();
    draw_a_box(&mut d);
    let tool = TOOLS.iter().position(|t| t.0 == "toolbar.section").unwrap();
    assert_eq!(d.app.menu_state(&ctx).section, None);
    d.app.apply(&ctx, Action::SectionFlip);
    d.app.apply(&ctx, Action::Tool(tool));
    d.app.unsaved = false;

    // On the ground beside the box: a level plane.
    d.click([8.0, 8.0, 0.0]);
    let placed = d.app.scene.project().section().expect("placed");
    assert_eq!(placed.normal, [0.0, 0.0, 1.0]);
    assert!(d.app.unsaved);
    assert_eq!(d.app.menu_state(&ctx).section, Some(true));
    assert!(!d.app.tool.preview().lines.is_empty());

    d.app.apply(&ctx, Action::SectionFlip);
    let flipped = d.app.scene.project().section().unwrap();
    assert_eq!(flipped.normal, placed.normal.map(|v| -v));
    d.app.apply(&ctx, Action::SectionActive);
    assert_eq!(d.app.menu_state(&ctx).section, Some(false));
    assert!(d.app.scene.cut().is_none());
    d.app.apply(&ctx, Action::Style(FaceStyle::Wireframe));
    d.app.apply(&ctx, Action::SectionActive);
    d.frame(vec![]);
    d.app.apply(&ctx, Action::SectionDelete);
    d.frame(vec![]);
    assert_eq!(d.app.scene.project().section(), None);
    assert_eq!(d.app.menu_state(&ctx).section, None);
}

/// A button's name as the default keys label it.
fn with_key(action: Action, key: &str) -> String {
    Shortcuts::default().label(action, key)
}

fn tool_action(label: &str) -> Action {
    Action::Tool(TOOLS.iter().position(|t| t.0 == label).unwrap())
}

/// Opens the shortcut window with only the rows that match `search`.
fn shortcut_rows(d: &mut Driver, search: &str) {
    let ctx = d.ctx.clone();
    d.app.apply(&ctx, Action::Shortcuts);
    d.frame(vec![]);
    d.frame(vec![]);
    ctx.memory_mut(|m| m.request_focus(shortcuts::search_id()));
    d.frame(vec![]);
    d.key_with(egui::Key::A, COMMAND);
    d.frame(vec![egui::Event::Text(search.into())]);
    ctx.memory_mut(|m| m.surrender_focus(shortcuts::search_id()));
    // Buttons that the search took away are not asked about again.
    d.buttons.clear();
    d.frame(vec![]);
    d.frame(vec![]);
}

/// Clicks the button announced as `name`.
fn press_button(d: &mut Driver, name: &str) {
    // Rows move as messages come and go: only what is there now counts.
    d.buttons.clear();
    d.frame(vec![]);
    let at = d.button(name).center();
    d.click_at(at);
    d.frame(vec![]);
}

#[test]
fn a_shortcut_changed_in_the_window_works_and_is_kept() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    use egui::Key as K;
    let file = temp_dir("shortcuts").join("data").join("shortcuts.json");
    d.app.shortcuts_file = Some(file.clone());
    let (line, circle) = (tool_action("toolbar.line"), tool_action("toolbar.circle"));
    let line_row = format!("{}: ", t("toolbar.line"));

    shortcut_rows(&mut d, t("toolbar.line"));
    assert!(d.text.contains(t("shortcut.title")), "{}", d.text);
    assert!(!d.text.contains(t("toolbar.circle")), "the search filters");

    // Waiting for a key, the letter is for the row and no tool hears it.
    press_button(&mut d, &format!("{line_row}L"));
    assert!(
        d.text
            .contains(&tf("shortcut.press", &[&t("toolbar.line")]))
    );
    d.letter(K::W, "w");
    assert!(d.app.tool.same_kind(&Tool::select(0.0)));
    assert!(d.app.typed.is_empty());
    assert_eq!(d.app.shortcuts.chord(line), Some(Chord::plain(K::W)));
    // Saved at once, only the difference.
    let saved = std::fs::read_to_string(&file).unwrap();
    assert_eq!(
        Shortcuts::parse(&saved, false),
        Some(d.app.shortcuts.clone())
    );
    assert!(saved.contains("tool/line") && !saved.contains("tool/circle"));
    d.letter(K::W, "w");
    assert!(d.app.tool.same_kind(&Tool::line(0.0)), "the new key");
    d.key(K::Space);
    d.letter(K::L, "l");
    assert!(
        d.app.tool.same_kind(&Tool::select(0.0)),
        "the old one is free"
    );

    // With Alt or a Ctrl that is not the command key it is no shortcut of ours.
    for held in [egui::Modifiers::ALT, egui::Modifiers::CTRL] {
        d.frame(vec![egui::Event::Key {
            key: K::W,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: held,
        }]);
        d.frame(vec![egui::Event::Key {
            key: K::W,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: held,
        }]);
        assert!(d.app.tool.same_kind(&Tool::select(0.0)), "{held:?}");
    }

    // A fixed key is refused, the row keeps waiting, and Esc gives up.
    d.buttons.clear();
    d.frame(vec![]);
    press_button(&mut d, &format!("{line_row}W"));
    // The window sees Cmd go down before the key it is held for.
    for held in [K::SuperLeft, K::ControlLeft, K::ShiftLeft] {
        d.key_with(held, COMMAND);
        assert!(d.app.capturing_shortcut(), "{held:?}");
        assert!(!d.text.contains(held.name()), "{}", d.text);
    }
    d.key(K::Num1);
    assert!(
        d.text.contains(&tf("shortcut.fixed", &[&"1"])),
        "{}",
        d.text
    );
    // egui makes a Copy of Cmd+C.
    d.frame(vec![egui::Event::Copy]);
    d.frame(vec![]);
    let copy = Chord::cmd(K::C).text();
    assert!(
        d.text.contains(&tf("shortcut.fixed", &[&copy])),
        "{}",
        d.text
    );
    d.key(K::Escape);
    d.frame(vec![]);
    assert!(
        !d.text
            .contains(&tf("shortcut.press", &[&t("toolbar.line")]))
    );
    assert_eq!(d.app.shortcuts.chord(line), Some(Chord::plain(K::W)));

    // A taken key: Cancel leaves both as they are, Replace moves it.
    press_button(&mut d, &format!("{line_row}W"));
    d.letter(K::C, "c");
    let conflict = tf("shortcut.conflict", &[&"C", &t("toolbar.circle")]);
    assert!(d.text.contains(&conflict), "{}", d.text);
    press_button(&mut d, t("shortcut.cancel"));
    assert!(!d.text.contains(&conflict));
    assert_eq!(d.app.shortcuts.chord(line), Some(Chord::plain(K::W)));
    assert_eq!(d.app.shortcuts.chord(circle), Some(Chord::plain(K::C)));
    press_button(&mut d, &format!("{line_row}W"));
    d.letter(K::C, "c");
    press_button(&mut d, t("shortcut.replace"));
    assert_eq!(d.app.shortcuts.chord(line), Some(Chord::plain(K::C)));
    assert_eq!(d.app.shortcuts.chord(circle), None);
    // Under the row: what C means inside a tool.
    assert!(d.text.contains(t("shortcut.note_copy")), "{}", d.text);

    // Empty, default, and all the defaults.
    press_button(
        &mut d,
        &format!("{}: {}", t("shortcut.clear"), t("toolbar.line")),
    );
    assert_eq!(d.app.shortcuts.chord(line), None);
    let reset = format!("{}: {}", t("shortcut.reset"), t("toolbar.line"));
    press_button(&mut d, &reset);
    assert_eq!(d.app.shortcuts.chord(line), Some(Chord::plain(K::L)));
    assert_eq!(d.app.shortcuts.chord(circle), None);
    press_button(&mut d, t("shortcut.reset_all"));
    assert_eq!(d.app.shortcuts, Shortcuts::default());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{}");
}

#[test]
fn a_changed_key_shows_in_the_toolbar_and_menu_and_runs_once() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    use egui::Key as K;
    d.app
        .shortcuts
        .set(Action::Parallel(true), Some(Chord::cmd(K::L)));
    d.app.shortcuts.set(Action::About, Some(Chord::plain(K::W)));
    d.frame(vec![]);
    // Without a native menu the Cmd chord reaches the app, once.
    d.key_with(K::L, COMMAND);
    assert!(d.app.orbit.parallel);
    assert!(d.app.tool.same_kind(&Tool::select(0.0)), "Cmd+L is not L");
    let line = tool_action("toolbar.line");
    d.app.shortcuts.set(line, Some(Chord::shift(K::W)));
    d.buttons.clear();
    d.frame(vec![]);
    d.button(&format!("{} (Shift+W)", t("toolbar.line")));

    // In a text box no single key runs anything.
    ctx_focus(&mut d, tag_name_id());
    d.letter(K::W, "w");
    d.key_with(K::W, egui::Modifiers::SHIFT);
    d.letter(K::R, "r");
    assert_eq!(d.app.tag_name, "wr");
    assert!(!d.app.about_open);
    assert!(d.app.tool.same_kind(&Tool::select(0.0)));
    d.ctx.memory_mut(|m| m.surrender_focus(tag_name_id()));
    d.frame(vec![]);
    d.letter(K::W, "w");
    assert!(d.app.about_open);
    // Nor with a value being typed.
    d.app.about_open = false;
    // Nor does a Cmd key delete from the model while a box has the keyboard.
    d.app.orbit.parallel = false;
    d.frame(vec![]);
    draw_a_box(&mut d);
    d.key(K::Space);
    d.click([5.0, 5.0, 3.0]);
    d.app.shortcuts.set(Action::Delete, Some(Chord::cmd(K::D)));
    let before = d.counts();
    ctx_focus(&mut d, tag_name_id());
    d.key_with(K::D, COMMAND);
    assert_eq!(d.counts(), before);
    d.ctx.memory_mut(|m| m.surrender_focus(tag_name_id()));
    d.frame(vec![]);
    d.frame(vec![egui::Event::Text("5".into())]);
    d.letter(K::W, "w");
    assert!(!d.app.about_open);
}

fn ctx_focus(d: &mut Driver, id: egui::Id) {
    d.ctx.memory_mut(|m| m.request_focus(id));
    d.frame(vec![]);
    assert!(d.ctx.text_edit_focused());
}

/// In a grid a label that may wrap shrinks its column to a word a line.
#[test]
fn a_command_name_stays_on_one_line_in_the_shortcut_window() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    shortcut_rows(&mut d, "");
    let none = t("shortcut.none");
    let y = |label| d.button(&format!("{}: {none}", t(label))).top();
    let step = y("menu.export_3dtiles") - y("menu.export");
    assert!(step > 0.0 && step < 30.0, "a row is {step} px high");
    let step = y("menu.validate") - y("menu.export_3dtiles");
    assert!(step > 0.0 && step < 30.0, "a row is {step} px high");
}

#[test]
fn a_broken_shortcut_file_is_told_and_kept() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    let file = temp_dir("shortcuts-broken").join("shortcuts.json");
    std::fs::write(&file, "{ not json").unwrap();
    d.app.shortcuts_file = Some(file.clone());
    d.app.read_shortcuts();
    assert_eq!(d.app.shortcuts, Shortcuts::default());
    assert_eq!(
        d.app.error,
        Some(tf("error.shortcuts_broken", &[&file.display()]))
    );
    d.frame(vec![]);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ not json");
    // The first change writes over it.
    shortcut_rows(&mut d, t("toolbar.line"));
    press_button(
        &mut d,
        &format!("{}: {}", t("shortcut.clear"), t("toolbar.line")),
    );
    let saved = std::fs::read_to_string(&file).unwrap();
    assert_eq!(
        Shortcuts::parse(&saved, false),
        Some(d.app.shortcuts.clone())
    );

    // No file at all is not a broken one.
    d.app.error = None;
    d.app.shortcuts_file = Some(file.with_file_name("none.json"));
    d.app.read_shortcuts();
    assert_eq!(d.app.error, None);
}

/// The Tags panel's colour and View > Color by tag, on the screen.
#[test]
fn tag_colour_through_the_panel() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = Driver::start() else { return };
    draw_a_box(&mut d);
    d.app.fit_pending = true;
    d.frame(vec![]);
    d.key(egui::Key::Space);
    d.click([4.5, 4.0, 3.0]);
    d.app.tag_picked("Bangunan");
    d.app.tool.reset();
    let ctx = d.ctx.clone();
    d.app.apply(&ctx, Action::ColorByTag);
    d.frame(vec![]);
    d.frame(vec![]);
    let gray = d.model_pixels();
    let steps = d.app.scene.can_undo();
    assert!(steps);
    let color = |d: &Driver| d.app.tag_rows[0].2;
    assert_eq!(color(&d), None);

    // The swatch sits left of "Clear color". Drag inside the picker it opens.
    d.buttons.clear();
    d.frame(vec![]);
    let clear = d.button(t("panel.tag_color_clear"));
    let swatch = egui::pos2(clear.left() - 20.0, clear.center().y);
    d.click_at(swatch);
    d.frame(vec![]);
    let from = swatch + egui::vec2(0.0, 150.0);
    let to = from + egui::vec2(30.0, -20.0);
    drag_to(&mut d, from, to);
    assert_eq!(color(&d), None, "nothing is written during the drag");
    release(&mut d, to);
    let picked = color(&d).expect("written when let go");
    assert_eq!(d.app.scene.tag_colors().values().next(), Some(&picked));
    d.key(egui::Key::Escape);
    d.frame(vec![]);
    d.frame(vec![]);
    assert!(d.model_pixels() < gray / 2, "the box took the colour");

    d.app.undo();
    d.frame(vec![]);
    d.frame(vec![]);
    assert_eq!(color(&d), None, "the whole drag is one step");
    assert_eq!(d.app.tag_rows[0].0, "Bangunan");
    assert!(d.model_pixels() > gray / 2);
    d.app.redo();
    assert_eq!(color(&d), Some(picked));

    // The Push/Pull preview wears the colour on the screen. The top goes down
    // to the middle of an upright edge.
    d.letter(egui::Key::P, "p");
    d.click([4.5, 4.0, 3.0]);
    d.hover([2.0, 2.0, 1.5]);
    // A slow machine must not fall back to the outline.
    if let Some((preview, _)) = &mut d.app.pull {
        preview.limit = std::time::Duration::MAX;
    }
    d.hover([7.0, 2.0, 1.5]);
    assert!(d.app.renderer.has_preview());
    assert!(d.model_pixels() < gray / 2, "a gray preview");
    d.key(egui::Key::Escape);
    d.key(egui::Key::Space);

    // Off shows the material again, on the colour; the project is not touched.
    let saved = d.app.scene.project().save();
    d.app.apply(&ctx, Action::ColorByTag);
    d.frame(vec![]);
    assert!(d.model_pixels() > gray / 2);
    d.app.apply(&ctx, Action::ColorByTag);
    d.frame(vec![]);
    assert!(d.model_pixels() < gray / 2);
    assert_eq!(d.app.scene.project().save(), saved);

    d.buttons.clear();
    d.frame(vec![]);
    press_button(&mut d, t("panel.tag_color_clear"));
    assert_eq!(color(&d), None);
}
