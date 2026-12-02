//! A map on the Maps page: a value, a switch, or a table's cells (colored by value, with edits, the second image's
//! changes and the cells chosen outlined; chosen by a click, Shift-click or drag), 2D graph or 3D surface.

use super::edit::show_value;
use super::{surface, Look, View};
use eframe::egui::{self, vec2, Color32, Margin, RichText, Sense, Stroke};
use icarus_core::block::Block;
use icarus_core::def::{fmt_num, Definition, Kind};
use icarus_core::mapunits::{self, Shown};
use icarus_core::rom::Rom;
use yggdrasil_ui::theme;

#[allow(clippy::too_many_arguments)]
pub(crate) fn element_view(
    ui: &mut egui::Ui,
    pal: &theme::Palette,
    def: &Definition,
    rom: &Rom,
    cmp: Option<&Rom>,
    e: &icarus_core::def::Element,
    cell: &mut Option<(usize, usize)>,
    sel_end: &mut Option<(usize, usize)>,
    dragging: &mut bool,
    value_text: &mut String,
    value_exact: &mut Option<f64>,
    look: &mut Look,
    us: bool,
) {
    ui.label(RichText::new(&e.title).size(18.0).strong());
    if !e.description.is_empty() {
        ui.label(&e.description);
    }
    if !e.categories.is_empty() {
        ui.label(RichText::new(e.categories.join(", ")).weak());
    }
    ui.add_space(6.0);
    match &e.kind {
        Kind::Flag(f) => {
            let a = def.flag(rom, f);
            let b = cmp.map(|c| def.flag(c, f));
            match (a, b) {
                (Ok(a), None) => ui.label(if a { "on" } else { "off" }),
                (Ok(a), Some(Ok(b))) => ui.label(format!(
                    "{} -> {}",
                    if a { "on" } else { "off" },
                    if b { "on" } else { "off" }
                )),
                (Err(x), _) | (_, Some(Err(x))) => ui.colored_label(pal.red, x.to_string()),
            };
        }
        Kind::Constant(d) => match def.values(rom, d) {
            Ok(v) => {
                let sh = Shown::new(&d.units, us);
                let after = cmp
                    .and_then(|c| def.values(c, d).ok())
                    .map(|w| w[0][0])
                    .filter(|w| *w != v[0][0]);
                ui.label(RichText::new(sh.text(v[0][0], d.decimals)).size(22.0));
                if sh.converts() {
                    ui.label(RichText::new(format!("kept in {}", d.units)).weak());
                }
                if let Some(w) = after {
                    ui.label(
                        RichText::new(format!("second image: {}", sh.text(w, d.decimals)))
                            .color(pal.amber),
                    );
                }
            }
            Err(x) => {
                ui.colored_label(pal.red, x.to_string());
            }
        },
        Kind::Table(t) => {
            // in display units (ICA-142): the values and the breakpoints of axes in a unit that has another
            let v = match mapunits::table(def, rom, t, us) {
                Ok(v) => v,
                Err(x) => {
                    ui.colored_label(pal.red, x.to_string());
                    return;
                }
            };
            let w = cmp.and_then(|c| mapunits::table(def, c, t, us).ok());
            let dec = v.values.decimals(t.z.decimals);
            let mut units = Vec::new();
            if !v.values.unit.is_empty() {
                units.push(if v.values.converts() {
                    format!("values in {} (kept in {})", v.values.unit, t.z.units)
                } else {
                    format!("values in {}", v.values.unit)
                });
            }
            for (what, unit) in [("columns", &v.x_unit), ("rows", &v.y_unit)] {
                if !unit.is_empty() {
                    units.push(format!("{what} in {unit}"));
                }
            }
            if !units.is_empty() {
                ui.label(RichText::new(units.join("; ")).weak());
            }
            // the cells, or a picture of them: a line per row, or a surface for a map
            let can_3d = t.z.rows > 1 && t.z.cols > 1;
            ui.horizontal(|ui| {
                ui.selectable_value(&mut look.view, View::Cells, "Cells");
                ui.selectable_value(&mut look.view, View::Graph, "2D");
                if can_3d {
                    ui.selectable_value(&mut look.view, View::Surface, "3D");
                }
            });
            let view = match look.view {
                View::Surface if !can_3d => View::Graph,
                other => other,
            };
            if view != View::Cells {
                // the second image's values when comparing, as the cells show them
                let z = w.as_ref().map_or(&v.z, |w| &w.z);
                let hit = if view == View::Surface {
                    surface::draw_3d(
                        ui,
                        z,
                        &mut look.yaw,
                        &mut look.pitch,
                        pal.field,
                        Color32::from_black_alpha(110),
                        heat,
                    )
                } else {
                    surface::draw_2d(ui, z, pal.field, pal.hover, heat)
                };
                match hit {
                    Some(((r, c), clicked)) => {
                        ui.label(format!(
                            "At {} / {}: {} {}",
                            v.y.get(r).map_or("-", String::as_str),
                            v.x.get(c).map_or("-", String::as_str),
                            fmt_num(z[r][c], dec),
                            v.values.unit
                        ));
                        if clicked {
                            *cell = Some((r, c));
                            *sel_end = None;
                            show_value(value_text, value_exact, v.z[r][c], dec);
                        }
                    }
                    None => {
                        ui.label(
                            RichText::new(if view == View::Surface {
                                "Drag to turn it. Point at a value to read it; click it to change it above."
                            } else {
                                "The first row's line is blue, the last row's red. Point at a value to read it; click it to change it above."
                            })
                            .weak(),
                        );
                    }
                }
                return;
            }
            let all: Vec<f64> = v.z.concat();
            let chosen_block = cell.map(|a| Block::new(a, sel_end.unwrap_or(a)));
            // a drag that chooses cells ends when the button is let go; Shift as held, or as the click itself carries it
            let (down, pointer, shift) = ui.input(|i| {
                (
                    i.pointer.primary_down(),
                    i.pointer.interact_pos(),
                    i.modifiers.shift
                        || i.events.iter().any(|e| {
                            matches!(e, egui::Event::PointerButton { modifiers, .. } if modifiers.shift)
                        }),
                )
            });
            *dragging &= down;
            let (lo, hi) = all
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), x| {
                    (a.min(*x), b.max(*x))
                });
            egui::ScrollArea::both()
                .id_salt("table")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Grid::new("cells")
                        .spacing(vec2(2.0, 2.0))
                        .show(ui, |ui| {
                            ui.label("");
                            for x in &v.x {
                                ui.label(RichText::new(x).small().strong());
                            }
                            ui.end_row();
                            for (r, rowv) in v.z.iter().enumerate() {
                                ui.label(
                                    RichText::new(v.y.get(r).map(String::as_str).unwrap_or(""))
                                        .small()
                                        .strong(),
                                );
                                for (c, n) in rowv.iter().enumerate() {
                                    let f = if hi > lo {
                                        ((n - lo) / (hi - lo)) as f32
                                    } else {
                                        0.5
                                    };
                                    let other = w
                                        .as_ref()
                                        .and_then(|w| w.z.get(r).and_then(|rw| rw.get(c)))
                                        .copied()
                                        .filter(|o| o != n);
                                    let shown = other.unwrap_or(*n);
                                    let edited =
                                        def.cell_offset(&t.z, r, c).ok().is_some_and(|at| {
                                            rom.read(at, t.z.cell).ok()
                                                != rom.read_original(at, t.z.cell).ok()
                                        });
                                    let chosen = *cell == Some((r, c));
                                    let in_block = chosen_block.is_some_and(|b| b.contains((r, c)));
                                    let frame = egui::Frame::new()
                                        .fill(heat(f))
                                        .inner_margin(Margin::symmetric(5, 2))
                                        .stroke(if chosen {
                                            Stroke::new(2.0, Color32::WHITE)
                                        } else if in_block {
                                            Stroke::new(2.0, Color32::from_white_alpha(170))
                                        } else if edited {
                                            Stroke::new(2.0, pal.accent)
                                        } else if other.is_some() {
                                            Stroke::new(2.0, pal.amber)
                                        } else {
                                            Stroke::NONE
                                        });
                                    let resp = frame
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(fmt_num(shown, dec))
                                                    .color(Color32::WHITE)
                                                    .small(),
                                            )
                                        })
                                        .response
                                        .interact(Sense::click_and_drag());
                                    // click: this cell; Shift-click: the rectangle from the cell chosen to this one;
                                    // a drag: the rectangle from where it began to the cell under the pointer
                                    if resp.clicked() && shift && cell.is_some() {
                                        *sel_end = Some((r, c));
                                    } else if resp.clicked() || resp.drag_started() {
                                        *cell = Some((r, c));
                                        *sel_end = None;
                                        show_value(value_text, value_exact, *n, dec);
                                        *dragging = resp.drag_started();
                                    } else if *dragging
                                        && pointer.is_some_and(|p| resp.rect.contains(p))
                                    {
                                        *sel_end = Some((r, c));
                                    }
                                    if let Some(o) = other {
                                        let _ = resp.on_hover_text(format!(
                                            "first image {} -> second {}",
                                            fmt_num(*n, dec),
                                            fmt_num(o, dec)
                                        ));
                                    }
                                }
                                ui.end_row();
                            }
                        });
                });
        }
    }
}

/// Blue (low) to red (high), dark enough for white text.
fn heat(f: f32) -> Color32 {
    let f = f.clamp(0.0, 1.0);
    let lerp = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * f) as u8;
    Color32::from_rgb(lerp(40, 190), lerp(86, 60), lerp(150, 50))
}
