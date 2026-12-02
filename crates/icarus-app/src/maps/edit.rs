//! Editing a map's cell on the Maps page: the row above a map, and the edits it asks for.

use eframe::egui::{self, RichText};
use icarus_core::def::{fmt_num, Definition, Kind};
use icarus_core::rom::Rom;
use yggdrasil_ui::theme;

/// An edit asked for on the Maps page, applied after drawing.
pub(crate) enum MapEdit {
    Set(f64),
    Step(i64),
    Flag(bool),
    UndoElement,
    UndoAll,
}

/// The row above a map: the chosen cell's value to type over or step, a switch, and undoing this map.
#[allow(clippy::too_many_arguments)]
pub(crate) fn edit_bar(
    ui: &mut egui::Ui,
    pal: &theme::Palette,
    def: &Definition,
    rom: &Rom,
    e: &icarus_core::def::Element,
    cell: &mut Option<(usize, usize)>,
    value_text: &mut String,
    edit: &mut Option<MapEdit>,
) {
    let span = match &e.kind {
        Kind::Table(t) => def.span(&t.z),
        Kind::Constant(d) => def.span(d),
        Kind::Flag(_) => None,
    };
    let edited = span
        .as_ref()
        .is_some_and(|r| rom.bytes()[r.clone()] != rom.original()[r.clone()]);
    ui.horizontal(|ui| {
        match &e.kind {
            Kind::Flag(f) => {
                if let Ok(mut on) = def.flag(rom, f) {
                    if ui.checkbox(&mut on, "on").changed() {
                        *edit = Some(MapEdit::Flag(on));
                    }
                }
            }
            Kind::Constant(d) | Kind::Table(icarus_core::def::Table { z: d, .. }) => {
                if matches!(e.kind, Kind::Constant(_)) && cell.is_none() {
                    *cell = Some((0, 0));
                    if let Ok(v) = def.values(rom, d) {
                        *value_text = fmt_num(v[0][0], d.decimals);
                    }
                }
                match *cell {
                    None => {
                        ui.label(RichText::new("Click a cell to change it.").weak());
                    }
                    Some((r, c)) => {
                        if let Kind::Table(t) = &e.kind {
                            // the cell by its axes' values (load / speed, say), as the table's edges show them
                            let at = def
                                .table(rom, t)
                                .ok()
                                .and_then(|v| {
                                    Some(format!("Cell at {} / {}:", v.y.get(r)?, v.x.get(c)?))
                                })
                                .unwrap_or_else(|| format!("Row {}, column {}:", r + 1, c + 1));
                            ui.label(at);
                        }
                        let resp =
                            ui.add(egui::TextEdit::singleline(value_text).desired_width(90.0));
                        ui.label(RichText::new(&d.units).weak());
                        let enter =
                            resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if ui.button("Set").clicked() || enter {
                            match value_text.trim().parse::<f64>() {
                                Ok(v) => *edit = Some(MapEdit::Set(v)),
                                Err(_) => *value_text = String::new(),
                            }
                        }
                        if ui.button("-").on_hover_text("one step down").clicked() {
                            *edit = Some(MapEdit::Step(-1));
                        }
                        if ui.button("+").on_hover_text("one step up").clicked() {
                            *edit = Some(MapEdit::Step(1));
                        }
                        if let (Ok(at), Ok(math)) = (def.cell_offset(d, r, c), def.math(rom, d)) {
                            if let (Ok(now), Ok(was)) =
                                (rom.read(at, d.cell), rom.read_original(at, d.cell))
                            {
                                if now != was {
                                    ui.label(
                                        RichText::new(format!(
                                            "was {}",
                                            fmt_num(math.eval(was), d.decimals)
                                        ))
                                        .color(pal.amber),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
        if edited && ui.button("Undo this map").clicked() {
            *edit = Some(MapEdit::UndoElement);
        }
    });
}
