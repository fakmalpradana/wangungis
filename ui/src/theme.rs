//! Every colour that depends on the theme, in one table, and the user's choice
//! between following the system, light and dark.

use std::path::Path;

use eframe::egui::{self, Color32, ThemePreference};
use wangungis_render::ViewColors;

/// One theme's colours. Viewport colours are stored values, as the target
/// (not sRGB-converting) shows them. Material colours are not here: they are data.
pub struct Colors {
    /// The viewport's background and its free lines, which the renderer draws.
    pub view: ViewColors,
    /// X, Y, Z.
    pub axes: [[f32; 3]; 3],
    /// Guides, and a preview that follows an inference.
    pub guide: [f32; 3],
    /// Tool preview and what is selected.
    pub preview: [f32; 3],
    /// The section plane and its handle, which lies on the cut fill.
    pub section: [f32; 3],
    /// The selection box dragged over the view.
    pub select_box: Color32,
    /// Snap markers: end and centre, middle, intersection, edge, face, axis.
    pub snap_end: [f32; 3],
    pub snap_mid: [f32; 3],
    pub snap_cross: [f32; 3],
    pub snap_edge: [f32; 3],
    pub snap_face: [f32; 3],
    pub snap_axis: [f32; 3],
    /// Status and dialog text on a panel.
    pub warn: Color32,
    pub info: Color32,
    pub error: Color32,
}

const LIGHT: Colors = Colors {
    view: ViewColors::LIGHT,
    axes: [[0.8, 0.0, 0.0], [0.0, 0.6, 0.0], [0.0, 0.0, 0.8]],
    guide: [0.85, 0.0, 0.55],
    preview: [0.85, 0.4, 0.0],
    section: [0.0, 0.0, 0.0],
    select_box: Color32::from_rgb(0, 110, 170),
    snap_end: [0.0, 0.6, 0.1],
    snap_mid: [0.0, 0.55, 0.65],
    snap_cross: [0.75, 0.45, 0.0],
    snap_edge: [0.85, 0.1, 0.1],
    snap_face: [0.1, 0.2, 0.9],
    snap_axis: [0.7, 0.1, 0.7],
    warn: Color32::from_rgb(138, 75, 0),
    info: Color32::from_rgb(0, 110, 170),
    error: Color32::from_rgb(170, 40, 40),
};

// Faces stay light in the dark theme, and the preview and the markers lie on
// them too. So a colour changes only where the dark background needs it, and
// then to a middle tone rather than a pale one.
const DARK: Colors = Colors {
    view: ViewColors {
        background: [0.12, 0.13, 0.15],
        line: [0.45, 0.46, 0.48],
    },
    axes: [[0.9, 0.2, 0.2], [0.0, 0.6, 0.0], [0.25, 0.45, 1.0]],
    section: [1.0, 1.0, 1.0],
    select_box: Color32::from_rgb(0, 130, 200),
    snap_face: [0.25, 0.45, 1.0],
    snap_axis: [0.8, 0.25, 0.8],
    warn: Color32::from_rgb(255, 180, 84),
    info: Color32::from_rgb(100, 180, 240),
    error: Color32::from_rgb(242, 184, 181),
    ..LIGHT
};

pub fn of(theme: egui::Theme) -> &'static Colors {
    match theme {
        egui::Theme::Light => &const { LIGHT },
        egui::Theme::Dark => &const { DARK },
    }
}

/// The colours of the theme `ui` is drawn in.
pub fn colors(ui: &egui::Ui) -> &'static Colors {
    of(ui.ctx().theme())
}

/// Sets the choice on `ctx`. A system that does not say (some Linux desktops)
/// gets the light theme, the look from before there was a choice.
pub fn install(ctx: &egui::Context, choice: ThemePreference) {
    ctx.options_mut(|o| o.fallback_theme = egui::Theme::Light);
    ctx.set_theme(choice);
}

/// The word the choice is saved as.
pub fn code(choice: ThemePreference) -> &'static str {
    match choice {
        ThemePreference::Light => "light",
        ThemePreference::Dark => "dark",
        ThemePreference::System => "system",
    }
}

/// The choice kept in `path`. Missing or unknown means following the system.
pub fn read(path: &Path) -> ThemePreference {
    match std::fs::read_to_string(path).unwrap_or_default().trim() {
        "light" => ThemePreference::Light,
        "dark" => ThemePreference::Dark,
        _ => ThemePreference::System,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG 2 relative luminance of a stored sRGB colour.
    fn luminance(c: [f32; 3]) -> f64 {
        let [r, g, b] = c.map(|v| {
            let v = f64::from(v);
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    fn contrast(a: [f32; 3], b: [f32; 3]) -> f64 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    fn rgb(c: Color32) -> [f32; 3] {
        [c.r(), c.g(), c.b()].map(|v| f32::from(v) / 255.0)
    }

    #[test]
    fn every_pair_has_enough_contrast() {
        for (theme, visuals) in [
            (egui::Theme::Light, egui::Visuals::light()),
            (egui::Theme::Dark, egui::Visuals::dark()),
        ] {
            let c = of(theme);
            for panel in [visuals.panel_fill, visuals.window_fill] {
                for (name, text) in [("warn", c.warn), ("info", c.info), ("error", c.error)] {
                    let got = contrast(rgb(text), rgb(panel));
                    assert!(got >= 4.5, "{theme:?} {name}: {got:.2}");
                }
            }
            let lines = [
                ("free line", c.view.line),
                ("x", c.axes[0]),
                ("y", c.axes[1]),
                ("z", c.axes[2]),
                ("guide", c.guide),
                ("preview", c.preview),
                ("section", c.section),
                ("select box", rgb(c.select_box)),
                ("snap end", c.snap_end),
                ("snap mid", c.snap_mid),
                ("snap cross", c.snap_cross),
                ("snap edge", c.snap_edge),
                ("snap face", c.snap_face),
                ("snap axis", c.snap_axis),
            ];
            for (name, line) in lines {
                let got = contrast(line, c.view.background);
                assert!(got >= 3.0, "{theme:?} {name}: {got:.2}");
            }
        }
    }

    /// The handle of the section plane lies on the cut fill.
    #[test]
    fn the_section_handle_stands_out_on_the_cut_fill() {
        // The renderer keeps the fill colour to itself, so hold the copy to it.
        let fill = [0.62, 0.36, 0.30];
        assert!(
            include_str!("../../render/src/lib.rs")
                .contains("const CUT_FILL: [f32; 3] = [0.62, 0.36, 0.30];"),
            "the fill changed: change it here too"
        );
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let got = contrast(of(theme).section, fill);
            assert!(got >= 3.0, "{theme:?}: {got:.2}");
        }
    }

    #[test]
    fn the_choice_reads_back() {
        let file =
            std::env::temp_dir().join(format!("wangungis-theme-choice-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        assert_eq!(read(&file), ThemePreference::System, "no file yet");
        for choice in [
            ThemePreference::Light,
            ThemePreference::Dark,
            ThemePreference::System,
        ] {
            std::fs::write(&file, code(choice)).unwrap();
            assert_eq!(read(&file), choice);
        }
        for junk in ["", "Dark mode", "\u{0}"] {
            std::fs::write(&file, junk).unwrap();
            assert_eq!(read(&file), ThemePreference::System, "{junk:?}");
        }
        std::fs::remove_file(&file).unwrap();
    }
}
