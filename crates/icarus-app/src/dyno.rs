//! The Tools page's Rough dyno card (ICA-122): the shown vehicle's dyno setup (weight, frontal area, drag, rolling
//! resistance: icarus-obd's `dyno`, `dyno.toml` in its folder) and its kept runs (the `Dyno` folder, made by `icarus dyno
//! pull` or `icarus dyno log`), with two runs picked and overlaid, before and after a change, each with its error band.
//! Only files are read and written; nothing is sent to a vehicle.

use eframe::egui::{self, vec2, Color32, RichText, Sense, Stroke};
use icarus_obd::dyno::{self, Run, Setup};
use std::path::Path;
use yggdrasil_ui::theme;

#[derive(Default)]
pub struct DynoCard {
    dir: Option<std::path::PathBuf>,
    runs: Vec<Run>,
    before: Option<usize>,
    after: Option<usize>,
    weight: String,
    area: String,
    cd: String,
    crr: String,
    limit: String,
    said: Option<Result<String, String>>,
}

/// The engine speed range and top power (hp, rounded up to 50) covering the runs, for the graph's axes.
pub fn bounds(runs: &[&Run]) -> Option<(f64, f64, f64)> {
    let pts: Vec<_> = runs.iter().flat_map(|r| r.points.iter()).collect();
    if pts.is_empty() {
        return None;
    }
    let lo = pts.iter().map(|p| p.rpm).fold(f64::MAX, f64::min);
    let hi = pts.iter().map(|p| p.rpm).fold(0.0, f64::max);
    let top = pts.iter().map(|p| p.hp).fold(0.0, f64::max);
    Some((lo, hi.max(lo + 1.0), (top / 50.0).ceil().max(1.0) * 50.0))
}

impl DynoCard {
    /// Reads the vehicle folder's setup and runs when the folder changes (or `force`).
    pub fn load(&mut self, dir: &Path, force: bool) {
        if !force && self.dir.as_deref() == Some(dir) {
            return;
        }
        self.dir = Some(dir.to_path_buf());
        self.runs = dyno::runs_in(dir).into_iter().map(|(_, r)| r).collect();
        let n = self.runs.len();
        self.before = n.checked_sub(2);
        self.after = n.checked_sub(1);
        if let Ok(Some(s)) = Setup::load(dir) {
            self.weight = format!("{}", s.weight_lb);
            self.area = format!("{}", s.frontal_area_ft2);
            self.cd = format!("{}", s.cd);
            self.crr = format!("{}", s.rolling_resistance);
            self.limit = s.rpm_limit.map(|l| format!("{l}")).unwrap_or_default();
        }
    }

    fn save(&mut self, dir: &Path) {
        let num = |s: &str, what: &str| {
            s.trim()
                .parse::<f64>()
                .map_err(|_| format!("{what} needs a number"))
        };
        let r = (|| {
            let old = Setup::load(dir)?;
            let s = Setup {
                weight_lb: num(&self.weight, "Weight")?,
                frontal_area_ft2: num(&self.area, "Frontal area")?,
                cd: num(&self.cd, "Drag coefficient")?,
                rolling_resistance: if self.crr.trim().is_empty() {
                    0.012
                } else {
                    num(&self.crr, "Rolling resistance")?
                },
                rotating_pct: old.as_ref().map(|o| o.rotating_pct).unwrap_or(5.0),
                rpm_limit: if self.limit.trim().is_empty() {
                    None
                } else {
                    Some(num(&self.limit, "Rev limit")?)
                },
            };
            s.save(dir).map(|f| format!("Saved in {}", f.display()))
        })();
        self.said = Some(r);
    }

    pub fn show(&mut self, ui: &mut egui::Ui, pal: &theme::Palette, dir: &Path) {
        self.load(dir, false);
        ui.label(RichText::new(dyno::ROUGH).weak());
        ui.label(RichText::new(dyno::SAFETY).color(pal.amber));
        ui.add_space(4.0);
        egui::Grid::new("dyno-setup")
            .num_columns(2)
            .spacing(vec2(12.0, 6.0))
            .show(ui, |ui| {
                for (label, v, hint) in [
                    ("Weight with driver and fuel (lb)", &mut self.weight, "4600"),
                    ("Frontal area (sq ft)", &mut self.area, "29"),
                    ("Drag coefficient", &mut self.cd, "0.38"),
                    ("Rolling resistance", &mut self.crr, "0.012"),
                    ("Rev limit (rpm, optional)", &mut self.limit, ""),
                ] {
                    let name = ui.label(label);
                    ui.add(
                        egui::TextEdit::singleline(v)
                            .hint_text(hint)
                            .desired_width(110.0),
                    )
                    .labelled_by(name.id);
                    ui.end_row();
                }
            });
        ui.horizontal(|ui| {
            if ui.button("Save for this vehicle").clicked() {
                self.save(dir);
            }
            if ui.button("Reload runs").clicked() {
                self.load(dir, true);
            }
        });
        match &self.said {
            Some(Ok(t)) => {
                ui.label(t);
            }
            Some(Err(e)) => {
                ui.colored_label(pal.amber, e);
            }
            None => {}
        }
        ui.add_space(6.0);
        if self.runs.is_empty() {
            ui.label("No runs kept yet: icarus dyno pull --adapter A, or icarus dyno log FILE, then Reload runs.");
            return;
        }
        let names: Vec<String> = self
            .runs
            .iter()
            .map(|r| format!("{} ({:.0} hp)", r.label, r.peak_hp))
            .collect();
        for (what, sel) in [("Before", &mut self.before), ("After", &mut self.after)] {
            ui.horizontal(|ui| {
                let name = ui.label(what);
                let shown = sel
                    .and_then(|i| names.get(i).cloned())
                    .unwrap_or("none".into());
                egui::ComboBox::from_id_salt(("dyno-pick", what))
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        for (i, n) in names.iter().enumerate() {
                            ui.selectable_value(sel, Some(i), n);
                        }
                    })
                    .response
                    .labelled_by(name.id);
            });
        }
        let picked: Vec<&Run> = [self.before, self.after]
            .iter()
            .flatten()
            .filter_map(|&i| self.runs.get(i))
            .collect();
        overlay(ui, pal, &picked);
        if let (Some(a), Some(b)) = (
            self.before.and_then(|i| self.runs.get(i)),
            self.after.and_then(|i| self.runs.get(i)),
        ) {
            for l in dyno::compare(a, b).lines() {
                ui.label(RichText::new(l).monospace());
            }
        }
    }
}

/// The picked runs' power curves on one graph, the first (before) in the dim color, the second in the accent.
fn overlay(ui: &mut egui::Ui, pal: &theme::Palette, runs: &[&Run]) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 180.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(4), pal.field);
    let Some((lo, hi, top)) = bounds(runs) else {
        return;
    };
    let at = |rpm: f64, hp: f64| {
        egui::pos2(
            rect.left() + 8.0 + ((rpm - lo) / (hi - lo)) as f32 * (rect.width() - 16.0),
            rect.bottom() - 8.0 - (hp / top) as f32 * (rect.height() - 16.0),
        )
    };
    let colors: [Color32; 2] = [pal.dim, pal.accent];
    for (r, color) in runs.iter().zip(colors) {
        let pts: Vec<egui::Pos2> = r.points.iter().map(|p| at(p.rpm, p.hp)).collect();
        ui.painter()
            .add(egui::Shape::line(pts, Stroke::new(2.0, color)));
        // the error band, as a thin line above and below at the peak
        let (x, band) = (r.peak_hp_rpm, r.peak_hp * r.band_pct / 100.0);
        ui.painter().line_segment(
            [at(x, r.peak_hp - band), at(x, r.peak_hp + band)],
            Stroke::new(1.5, color),
        );
    }
    ui.painter().text(
        rect.left_top() + vec2(10.0, 4.0),
        egui::Align2::LEFT_TOP,
        format!(
            "wheel hp, 0 to {top:.0}; {lo:.0} to {hi:.0} rpm; vertical bar: error band at the peak"
        ),
        egui::FontId::proportional(11.0),
        pal.text,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use icarus_obd::dyno::Point;

    fn run(label: &str, hp: f64, date: &str) -> Run {
        Run {
            label: label.into(),
            date: date.into(),
            speed_from: "x".into(),
            gear: None,
            correction: 1.0,
            corrected: true,
            weight_lb: 4600.0,
            points: (20..50)
                .map(|k| Point {
                    rpm: k as f64 * 100.0,
                    hp: hp + k as f64,
                    lbft: 100.0,
                })
                .collect(),
            peak_hp: hp + 49.0,
            peak_hp_rpm: 4900.0,
            peak_lbft: 100.0,
            peak_lbft_rpm: 4000.0,
            band_pct: 5.0,
            notes: vec![],
        }
    }

    #[test]
    fn two_kept_runs_load_and_overlay_in_one_graph() {
        let dir = icarus_obd::TestDir::new("app-dyno");
        run("stock", 150.0, "2026-01-01 10:00:00")
            .save(dir.path())
            .unwrap();
        run("intake", 160.0, "2026-01-02 10:00:00")
            .save(dir.path())
            .unwrap();
        let mut card = DynoCard::default();
        card.load(dir.path(), false);
        assert_eq!((card.before, card.after), (Some(0), Some(1)));
        assert_eq!(card.runs.len(), 2);
        let picked: Vec<&Run> = card.runs.iter().collect();
        let (lo, hi, top) = bounds(&picked).unwrap();
        assert_eq!((lo, hi), (2000.0, 4900.0));
        assert_eq!(top, 250.0);
        // drawn headless through the card without a panic
        let mut harness = egui_kittest::Harness::new_ui(|ui| {
            let pal = yggdrasil_ui::theme::palette(true);
            card.show(ui, &pal, dir.path());
        });
        harness.run();
    }

    #[test]
    fn the_setup_typed_is_kept_and_a_bad_number_is_said() {
        let dir = icarus_obd::TestDir::new("app-dyno-setup");
        let mut card = DynoCard {
            weight: "4600".into(),
            area: "29".into(),
            cd: "0.38".into(),
            ..Default::default()
        };
        card.save(dir.path());
        assert!(matches!(card.said, Some(Ok(_))));
        assert_eq!(Setup::load(dir.path()).unwrap().unwrap().weight_lb, 4600.0);
        card.cd = "x".into();
        card.save(dir.path());
        assert!(matches!(card.said, Some(Err(ref e)) if e.contains("Drag")));
    }
}
