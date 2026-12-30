//! Values of my own on the Live data page (ICA-293, icarus-obd's `channels`): each worked out from the latest readings,
//! or the input it lacks, with a row to add one and a button to remove one. Nothing more is asked of the vehicle.

use eframe::egui::{self, RichText};
use icarus_obd::channels::{self, Channel, Input, Ready};
use yggdrasil_ui::theme;

/// The channels as read from their file, and the row being filled in.
#[derive(Default)]
pub(crate) struct Own {
    list: Option<Result<Vec<Ready>, String>>,
    name: String,
    unit: String,
    formula: String,
    note: String,
}

impl Own {
    /// The card. `latest`: a standard value's latest reading. True when the channels changed.
    pub(crate) fn card(
        &mut self,
        ui: &mut egui::Ui,
        pal: &theme::Palette,
        latest: &dyn Fn(u8) -> Option<f64>,
    ) -> bool {
        let list = self.list.get_or_insert_with(channels::mine);
        let mut change: Option<Result<Vec<Ready>, String>> = None;
        egui::CollapsingHeader::new("My own values")
            .default_open(!matches!(list, Ok(l) if l.is_empty()))
            .show(ui, |ui| {
                match list {
                    Err(e) => {
                        ui.label(RichText::new(e.as_str()).color(pal.amber));
                    }
                    Ok(l) => {
                        for c in l.iter() {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(&c.channel.name)
                                    .on_hover_text(&c.channel.formula);
                                ui.label(match shown(c, latest) {
                                    Ok(v) => RichText::new(v).strong(),
                                    Err(lacks) => RichText::new(lacks).weak(),
                                });
                                let gone = ui
                                    .small_button("Remove")
                                    .on_hover_text(format!("Remove {}", c.channel.name));
                                if gone.clicked() {
                                    change = Some(edit(|l| channels::remove(l, &c.channel.name)));
                                }
                            });
                        }
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    for (label, hint, width, text) in [
                        ("Name", "Boost", 120.0, &mut self.name),
                        ("Unit", "psi", 50.0, &mut self.unit),
                        (
                            "Formula",
                            "({0B} - {33}) * 0.1450377",
                            260.0,
                            &mut self.formula,
                        ),
                    ] {
                        let l = ui.label(label);
                        ui.add(
                            egui::TextEdit::singleline(text)
                                .hint_text(hint)
                                .desired_width(width),
                        )
                        .labelled_by(l.id);
                    }
                    if ui.button("Add value").clicked() {
                        let new = Channel {
                            name: self.name.trim().into(),
                            unit: self.unit.trim().into(),
                            formula: self.formula.trim().into(),
                        };
                        change = Some(edit(|l| {
                            l.push(new);
                            Ok(())
                        }));
                    }
                });
                ui.label(
                    RichText::new(
                        "In braces: a standard value's number in hex, in metric units (Advanced shows the numbers), or a \
                         recording's column by its name.",
                    )
                    .small()
                    .weak(),
                );
                if !self.note.is_empty() {
                    ui.label(RichText::new(&self.note).color(pal.amber));
                }
            });
        match change {
            None => false,
            Some(Ok(l)) => {
                *self = Own {
                    list: Some(Ok(l)),
                    ..Default::default()
                };
                true
            }
            Some(Err(e)) => {
                self.note = e;
                false
            }
        }
    }
}

fn edit(
    change: impl FnOnce(&mut Vec<Channel>) -> Result<(), String>,
) -> Result<Vec<Ready>, String> {
    channels::update(&channels::file().ok_or("no home folder")?, change)
}

/// "12.30 psi", or what it lacks.
fn shown(c: &Ready, latest: &dyn Fn(u8) -> Option<f64>) -> Result<String, String> {
    let get = |i: &Input| match i {
        Input::Pid(p) => latest(*p),
        Input::Named(_) => None,
    };
    match c.value(&get) {
        Ok(Some(v)) => Ok(format!("{v:.2} {}", c.channel.unit).trim_end().to_string()),
        Ok(None) => Err("no number".into()),
        Err(missing) => {
            let words: Vec<String> = missing.iter().map(|i| i.words()).collect();
            Err(format!("needs {}", words.join(", ")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::Queryable;
    use egui_kittest::Harness;

    /// Added on the page, kept in the scratch home's file, shown from the latest readings or with what it lacks; a
    /// formula that does not read says why and keeps nothing; removed again.
    #[test]
    fn a_value_of_my_own_is_added_shown_and_removed() {
        let _home = crate::TestHome::new("own-values");
        let pal = theme::palette_for(true, None);
        struct Page {
            own: Own,
            baro: Option<f64>,
        }
        let mut h = Harness::builder()
            .with_size(egui::vec2(900.0, 400.0))
            .build_ui_state(
                move |ui: &mut egui::Ui, p: &mut Page| {
                    let baro = p.baro;
                    p.own.card(ui, &pal, &|pid| match pid {
                        0x0B => Some(180.0),
                        0x33 => baro,
                        _ => None,
                    });
                },
                Page {
                    own: Own::default(),
                    baro: None,
                },
            );
        h.get_by_label("My own values").click();
        h.run();
        let fill = |h: &mut Harness<'_, Page>, formula: &str| {
            let own = &mut h.state_mut().own;
            own.name = "Boost".into();
            own.unit = "kPa".into();
            own.formula = formula.into();
            h.run();
            h.get_by_label("Add value").click();
            h.run();
        };
        fill(&mut h, "{0B} - ");
        h.get_by_label_contains("does not read");
        assert!(channels::mine().unwrap().is_empty());
        fill(&mut h, "{0B} - {33}");
        assert_eq!(channels::mine().unwrap().len(), 1);
        h.get_by_label_contains("needs Barometric pressure (33)");
        h.state_mut().baro = Some(100.0);
        h.run();
        h.get_by_label("80.00 kPa");
        h.get_by_label("Remove").click();
        h.run();
        assert!(channels::mine().unwrap().is_empty());
    }
}
