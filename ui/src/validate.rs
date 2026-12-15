//! The Model check window: a quick val3dity-style look at every solid, with the
//! error codes. The work is `wangungis_io::validate_project`; this holds its answer
//! and draws it.

use std::collections::BTreeMap;

use eframe::egui;
use kernel::NodeId;
use wangungis_i18n::{t, tf};
use wangungis_io::{SolidCheck, Validation, Warning, solid_count, validate_project};
use wangungis_scene::project::{Project, TileKey};

/// Largest project (solids at the last check) that is re-checked after every edit.
// ponytail: the check walks and snaps every solid on the UI thread, a few ms per
// 1000 solids. Past this it runs only on demand; the upgrade path is a per-tile
// cache of results plus a background worker.
pub const AUTO_MAX: usize = 2000;

/// Issue codes the checker can report, with their text.
const CODES: [(u16, &str); 13] = [
    (201, "validate.code.201"),
    (101, "validate.code.101"),
    (102, "validate.code.102"),
    (104, "validate.code.104"),
    (203, "validate.code.203"),
    (206, "validate.code.206"),
    (207, "validate.code.207"),
    (208, "validate.code.208"),
    (301, "validate.code.301"),
    (302, "validate.code.302"),
    (303, "validate.code.303"),
    (305, "validate.code.305"),
    (307, "validate.code.307"),
];

#[derive(Default)]
pub struct Check {
    pub open: bool,
    report: Option<Validation>,
    /// The project changed since the report and nothing re-checked it.
    stale: bool,
}

/// Re-check by itself for a project of `solids` solids.
fn auto(solids: usize) -> bool {
    solids <= AUTO_MAX
}

/// The top-level node is still in the project.
fn exists(project: &Project, tile: TileKey, node: NodeId) -> bool {
    project
        .tiles
        .get(&tile)
        .is_some_and(|d| d.top_level_nodes().contains(&node))
}

/// One line per issue code (`code text`, with `×n` when it repeats), then per
/// warning, then the export marker.
pub fn lines(c: &SolidCheck) -> Vec<String> {
    let mut counts: BTreeMap<u16, usize> = BTreeMap::new();
    for i in &c.issues {
        *counts.entry(i.code).or_default() += 1;
    }
    let mut out: Vec<String> = counts
        .iter()
        .map(|(&code, &n)| {
            let text = CODES
                .iter()
                .find(|(k, _)| *k == code)
                .map_or("", |(_, key)| t(key));
            let times = if n > 1 {
                format!(" ×{n}")
            } else {
                String::new()
            };
            format!("{code}{times}  {text}")
        })
        .collect();
    out.extend(c.warnings.iter().map(|w| {
        match w {
            Warning::NoRoofSurface => t("validate.warn.no_roof"),
            Warning::TooLarge => t("validate.warn.too_large"),
        }
        .to_owned()
    }));
    if !c.exported {
        out.push(t("validate.not_exported").to_owned());
    }
    out
}

impl Check {
    pub fn run(&mut self, project: &Project) {
        self.report = Some(validate_project(project));
        self.stale = false;
    }

    /// Another project: the report is about the one before. An open window checks
    /// the new one if it is small enough to re-check by itself, else it says to
    /// press the button.
    pub fn clear(&mut self, project: &Project) {
        let solids = if self.open { solid_count(project) } else { 0 };
        self.clear_for(project, solids);
    }

    fn clear_for(&mut self, project: &Project, solids: usize) {
        self.report = None;
        self.stale = false;
        if self.open {
            if auto(solids) {
                self.run(project);
            } else {
                self.stale = true;
            }
        }
    }

    /// The project changed: look again if the window is open and the project is
    /// small now, else say the report is old.
    pub fn changed(&mut self, project: &Project) {
        if !self.open {
            // The report is kept, but it is about the project before this edit.
            self.stale |= self.report.is_some();
            return;
        }
        if self.report.is_none() {
            return;
        }
        if auto(solid_count(project)) {
            self.run(project);
        } else {
            self.stale = true;
        }
    }

    /// Draws the window; the solid whose button was pressed.
    pub fn show(&mut self, ctx: &egui::Context, project: &Project) -> Option<(TileKey, NodeId)> {
        let (mut open, mut again, mut pick, mut gone) = (self.open, false, None, false);
        egui::Window::new(t("dialog.validate_title"))
            .open(&mut open)
            .collapsible(false)
            .default_width(420.0)
            .show(ctx, |ui| {
                if let Some(r) = &self.report {
                    ui.strong(tf("validate.status", &[&r.problems.len(), &r.checked]));
                }
                ui.label(t("validate.note"));
                if self.stale {
                    ui.colored_label(ui.visuals().warn_fg_color, t("validate.stale"));
                }
                again = ui.button(t("validate.again")).clicked();
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        for c in self.report.iter().flat_map(|r| &r.problems) {
                            ui.separator();
                            ui.horizontal(|ui| {
                                if ui.button(t("validate.select")).clicked() {
                                    if exists(project, c.tile, c.node) {
                                        pick = Some((c.tile, c.node));
                                    } else {
                                        gone = true;
                                    }
                                }
                                ui.strong(&c.id);
                            });
                            for line in lines(c) {
                                ui.label(line);
                            }
                        }
                    });
            });
        self.open = open;
        // A solid that is gone: the report is old.
        self.stale |= gone;
        if again {
            self.run(project);
        }
        pick
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wangungis_io::Issue;

    #[test]
    fn a_problem_solid_reads_as_codes_warnings_and_the_export_marker() {
        let c = SolidCheck {
            tile: TileKey::ORIGIN,
            node: NodeId::Object(Default::default()),
            id: "b1".into(),
            issues: vec![
                Issue {
                    code: 302,
                    face: None,
                },
                Issue {
                    code: 104,
                    face: Some(1),
                },
            ],
            exported: false,
            warnings: vec![Warning::NoRoofSurface],
        };
        let got = lines(&c);
        assert_eq!(got.len(), 4);
        assert!(got[0].starts_with("104  ") && got[0].len() > 6);
        assert!(got[1].starts_with("302  "));
        assert_eq!(got[2], t("validate.warn.no_roof"));
        assert_eq!(got[3], t("validate.not_exported"));
    }

    #[test]
    fn identical_issues_are_one_line_with_a_count() {
        let issue = |face| Issue { code: 307, face };
        let c = SolidCheck {
            tile: TileKey::ORIGIN,
            node: NodeId::Object(Default::default()),
            id: "b1".into(),
            issues: vec![issue(Some(1)), issue(Some(2)), issue(Some(3))],
            exported: true,
            warnings: vec![Warning::TooLarge],
        };
        let got = lines(&c);
        assert_eq!(got.len(), 2);
        assert!(got[0].starts_with("307 ×3  "), "{}", got[0]);
        assert_eq!(got[1], t("validate.warn.too_large"));
    }

    #[test]
    fn auto_rerun_follows_the_current_solid_count() {
        assert!(auto(0) && auto(AUTO_MAX));
        assert!(!auto(AUTO_MAX + 1));
    }

    fn scene_with_a_box() -> wangungis_tools::Scene {
        use wangungis_tools::{Prism, Scene};
        let mut s = Scene::new(Project::new(None).unwrap());
        let outer = vec![[0.0, 0.0], [4.0, 0.0], [4.0, 3.0], [0.0, 3.0]];
        s.add_footprints(&[Prism {
            outer,
            holes: vec![],
            height: 3.0,
            attrs: vec![],
        }])
        .unwrap();
        s
    }

    #[test]
    fn a_node_that_is_gone_is_not_selectable_and_marks_the_report_stale() {
        let s = scene_with_a_box();
        let p = s.project();
        let node = p.tiles[&TileKey::ORIGIN].top_level_nodes()[0];
        assert!(exists(p, TileKey::ORIGIN, node));
        assert!(!exists(p, TileKey { i: 5, j: 5 }, node));
        let empty = Project::new(None).unwrap();
        assert!(!exists(&empty, TileKey::ORIGIN, node));

        let mut c = Check {
            open: true,
            ..Default::default()
        };
        c.run(p);
        assert!(!c.stale && c.report.is_some());
        // The project went away under an open window: the next change re-runs it
        // (small project), and a new project clears it.
        c.stale = true;
        c.changed(p);
        assert!(!c.stale);
        c.clear(&Project::new(None).unwrap());
        assert_eq!(c.report.as_ref().map(|r| r.checked), Some(0));
        assert!(!c.stale);
        // A new project past the automatic limit: no check by itself, but a note.
        c.clear_for(p, AUTO_MAX + 1);
        assert!(c.report.is_none() && c.stale);
        c.open = false;
        c.clear(p);
        assert!(c.report.is_none() && !c.stale, "closed: stays empty");
        // Nothing to refresh without a report.
        c.changed(p);
        assert!(c.report.is_none());
        // Closed with a report: it goes stale instead of re-running.
        c.open = true;
        c.run(p);
        c.open = false;
        c.changed(p);
        assert!(c.stale && c.report.is_some());
    }

    #[test]
    fn every_code_the_checker_reports_has_a_text() {
        // The codes `wangungis_io::check` can return, per io/SPEC.md.
        for code in [
            101, 102, 104, 201, 203, 206, 207, 208, 301, 302, 303, 305, 307,
        ] {
            assert!(CODES.iter().any(|(k, _)| *k == code), "{code}");
        }
    }
}
