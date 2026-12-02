//! The cranking test's step in the Vehicle page's Battery and charging card (ICA-182, icarus-obd's `crank`): the battery
//! maker's lowest cranking voltage when I know it, a button that asks the worker for the test, and the last result with
//! where it was kept. The test itself runs on the worker: the engine seen off, then only voltage reads while I start it.

use eframe::egui::{self, RichText};
use icarus_obd::charging::Battery;
use icarus_obd::crank::{Setup, Verdict};
use yggdrasil_ui::theme;

/// The card's state.
#[derive(Default)]
pub struct CrankCard {
    /// The battery maker's lowest cranking voltage, as typed (empty: the rules of thumb).
    maker_min: String,
    pub running: bool,
    /// The last result and where it was kept (or why not), or why the test did not run.
    pub result: Option<crate::worker::CrankResult>,
    /// Why what was typed does not read.
    typo: Option<String>,
}

impl CrankCard {
    /// Draws the step; the test's setup when its button was pressed.
    pub fn ui(&mut self, ui: &mut egui::Ui, pal: &theme::Palette, agm: bool) -> Option<Setup> {
        let mut asked = None;
        ui.label(RichText::new("Cranking test").strong());
        ui.label(
            RichText::new(
                "With the engine off: press Start the test, then start the engine when it says to. Icarus reads only \
                 the battery voltage meanwhile (as fast as the adapter answers) and sends nothing to start it; it gives \
                 up after 30 s without a start.",
            )
            .weak(),
        );
        ui.horizontal(|ui| {
            ui.label("Battery maker's lowest cranking voltage (optional)");
            ui.add(egui::TextEdit::singleline(&mut self.maker_min).desired_width(60.0));
            ui.label("V");
            if ui
                .add_enabled(!self.running, egui::Button::new("Start the test"))
                .clicked()
            {
                let battery = if agm { Battery::Agm } else { Battery::Flooded };
                match maker_min(&self.maker_min) {
                    Ok(m) => {
                        self.typo = None;
                        self.running = true;
                        asked = Some(Setup {
                            maker_min: m,
                            ..Setup::new(battery)
                        });
                    }
                    Err(e) => self.typo = Some(e),
                }
            }
        });
        if let Some(t) = &self.typo {
            ui.label(RichText::new(t).color(pal.red));
        }
        if self.running {
            ui.label(
                RichText::new("Testing: watch the status line for when to start the engine.")
                    .color(pal.amber),
            );
        }
        match &self.result {
            Some(Ok((c, kept))) => {
                let color = match c.verdict {
                    Verdict::Healthy => pal.green,
                    Verdict::Weak => pal.red,
                    _ => pal.amber,
                };
                ui.label(RichText::new(&c.words).color(color));
                ui.label(RichText::new(c.numbers()).small().weak());
                ui.label(
                    RichText::new(match kept {
                        Ok(p) => format!("Kept in {p}."),
                        Err(why) => format!("Not kept: {why}."),
                    })
                    .small()
                    .weak(),
                );
            }
            Some(Err(why)) => {
                ui.label(RichText::new(format!("The test did not run: {why}.")).color(pal.amber));
            }
            None => {}
        }
        asked
    }
}

/// The maker's figure as typed: None when empty, an error when it is not a voltage a 12 V battery could crank at.
fn maker_min(s: &str) -> Result<Option<f64>, String> {
    let t = s.trim().trim_end_matches(['V', 'v']).trim();
    if t.is_empty() {
        return Ok(None);
    }
    t.parse::<f64>()
        .ok()
        .filter(|x| (5.0..13.0).contains(x))
        .map(Some)
        .ok_or_else(|| {
            format!(
                "{}: the lowest cranking voltage is a number such as 9.6",
                s.trim()
            )
        })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_makers_figure_as_typed() {
        assert_eq!(super::maker_min(" "), Ok(None));
        assert_eq!(super::maker_min("9.6 V"), Ok(Some(9.6)));
        assert!(super::maker_min("96").is_err() && super::maker_min("x").is_err());
    }
}
