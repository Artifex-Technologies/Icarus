//! A map on the Maps page: a value, a switch, or a table's cells (colored by value, with edits, the second image's
//! changes and the cells chosen outlined; chosen by a click, Shift-click or drag), 2D graph or 3D surface.

use super::edit::show_value;
use super::{surface, Look, View};
use eframe::egui::{self, vec2, Color32, Margin, RichText, Sense, Stroke};
use icarus_core::block::Block;
use icarus_core::def::{fmt_num, Definition, Kind, Side};
use icarus_core::mapunits::{self, Compare, Shown};
use icarus_core::rom::Rom;
use std::rc::Rc;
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
                ui.checkbox(&mut look.raw, "Raw").on_hover_text(
                    "Each cell's stored number beside its value, in decimal and hex (the cells view)",
                );
            });
            let view = match look.view {
                View::Surface if !can_3d => View::Graph,
                other => other,
            };
            // ICA-141: the values, the difference (new minus old) or the percentage, against the stock (the image as
            // read) or, with a second image or a version shown, that image: old is the first image then, new the second
            ui.horizontal(|ui| {
                ui.label(RichText::new("Show").weak());
                for (mode, label, tip) in [
                    (Compare::Values, "Values", "the values themselves"),
                    (
                        Compare::Difference,
                        "Difference",
                        "new minus old, in the unit shown (a temperature difference converts as a difference)",
                    ),
                    (
                        Compare::Percent,
                        "Percent",
                        "new against old, in percent of the old value as the definition keeps it",
                    ),
                ] {
                    ui.selectable_value(&mut look.compare, mode, label)
                        .on_hover_text(tip);
                }
                ui.label(
                    RichText::new(if cmp.is_some() {
                        "old: this image, new: the second image or version"
                    } else {
                        "old: stock, new: the edits"
                    })
                    .weak(),
                );
            });
            let mode = look.compare;
            // the stock as a Rom is copied once (kept in `look`, keyed by the image's buffer), not at every frame
            let stock_key = (rom.original().as_ptr() as usize, rom.original().len());
            let orig_rom = (cmp.is_none() && (mode != Compare::Values || view != View::Cells))
                .then(|| match &look.stock {
                    Some((k, r)) if *k == stock_key => r.clone(),
                    _ => {
                        let r = Rc::new(Rom::new(rom.original().to_vec()));
                        look.stock = Some((stock_key, r.clone()));
                        r
                    }
                });
            let (old_rom, new_rom): (&Rom, &Rom) = match (cmp, &orig_rom) {
                (Some(c), _) => (rom, c),
                (None, Some(o)) => (o, rom),
                (None, None) => (rom, rom),
            };
            let diff = if mode == Compare::Values {
                None
            } else {
                mapunits::compare(def, old_rom, new_rom, t, us, mode).ok()
            };
            let diff_dec = if mode == Compare::Percent { 1 } else { dec };
            if mode != Compare::Values {
                ui.label(
                    RichText::new(if mode == Compare::Percent {
                        "% of the old value; blue is down, red is up, gray is no change".to_string()
                    } else {
                        format!(
                            "{} difference; blue is down, red is up, gray is no change",
                            if v.values.unit.is_empty() {
                                "value".to_string()
                            } else {
                                v.values.unit.clone()
                            }
                        )
                    })
                    .weak(),
                );
            }
            if view != View::Cells {
                // values: the second image's when comparing, as the cells show them, with the old drawn faintly behind
                // when it differs; the difference or percentage: those, on their own
                let new_z = w.as_ref().map_or(&v.z, |w| &w.z);
                let old_z: Rc<Option<Vec<Vec<f64>>>> = if cmp.is_some() {
                    Rc::new(Some(v.z.clone()))
                } else {
                    // the stock's cells do not change while the image is open: worked out once for this map
                    let key = (t as *const _ as usize, us, stock_key.0);
                    match &look.ghost {
                        Some((k, z)) if *k == key => z.clone(),
                        _ => {
                            let z = Rc::new(mapunits::table(def, old_rom, t, us).ok().map(|o| o.z));
                            look.ghost = Some((key, z.clone()));
                            z
                        }
                    }
                };
                let (z, ghost) = match &diff {
                    Some(d) => (&d.z, None),
                    None => (new_z, (*old_z).as_ref().filter(|o| *o != new_z)),
                };
                let ghost = ghost.map(|g| g.as_slice());
                let hit = if view == View::Surface {
                    surface::draw_3d(
                        ui,
                        z,
                        ghost,
                        &mut look.yaw,
                        &mut look.pitch,
                        pal.field,
                        Color32::from_black_alpha(110),
                        heat,
                    )
                } else {
                    surface::draw_2d(ui, z, ghost, pal.field, pal.hover, heat)
                };
                match hit {
                    Some(((r, c), clicked)) => {
                        ui.label(format!(
                            "At {} / {}: {} {}{}",
                            v.y.get(r).map_or("-", String::as_str),
                            v.x.get(c).map_or("-", String::as_str),
                            if diff.is_some() {
                                signed(z[r][c], diff_dec)
                            } else {
                                fmt_num(z[r][c], dec)
                            },
                            if mode == Compare::Percent {
                                "%"
                            } else {
                                v.values.unit.as_str()
                            },
                            match (ghost, mode) {
                                (Some(g), Compare::Values) =>
                                    format!(" (stock {})", fmt_num(g[r][c], dec)),
                                _ => String::new(),
                            }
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
                                "Drag to turn it (the stock, when it differs, as a faint outline). Point at a value to read it; click it to change it above."
                            } else {
                                "The first row's line is blue, the last row's red (the stock, when it differs, faint behind). Point at a value to read it; click it to change it above."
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
            let max_change = diff.as_ref().map_or(0.0, |d| {
                d.z.iter()
                    .flatten()
                    .filter(|x| x.is_finite())
                    .fold(0.0f64, |m, x| m.max(x.abs()))
            });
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
                            for (c, x) in v.x.iter().enumerate() {
                                axis_label(ui, look, t, Side::X, c, x);
                            }
                            ui.end_row();
                            for (r, rowv) in v.z.iter().enumerate() {
                                axis_label(
                                    ui,
                                    look,
                                    t,
                                    Side::Y,
                                    r,
                                    v.y.get(r).map(String::as_str).unwrap_or(""),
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
                                    let change =
                                        diff.as_ref().and_then(|d| d.z.get(r)?.get(c)).copied();
                                    let edited =
                                        def.cell_offset(&t.z, r, c).ok().is_some_and(|at| {
                                            rom.read(at, t.z.cell).ok()
                                                != rom.read_original(at, t.z.cell).ok()
                                        });
                                    let chosen = *cell == Some((r, c));
                                    let in_block = chosen_block.is_some_and(|b| b.contains((r, c)));
                                    let frame = egui::Frame::new()
                                        .fill(match change {
                                            Some(x) => change_color(x, max_change, diff_dec),
                                            None => heat(f),
                                        })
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
                                            let mut text = match change {
                                                Some(x) => signed(x, diff_dec),
                                                None => fmt_num(shown, dec),
                                            };
                                            if look.raw {
                                                // the stored number, as the cell holds it (ICA-149)
                                                if let Some(raw) = def
                                                    .cell_offset(&t.z, r, c)
                                                    .ok()
                                                    .and_then(|at| {
                                                        icarus_core::hunt::read(
                                                            rom.bytes(),
                                                            at,
                                                            t.z.cell.bits,
                                                            t.z.cell.little_endian,
                                                        )
                                                    })
                                                {
                                                    text.push('\n');
                                                    text.push_str(&icarus_core::hunt::raw_text(
                                                        raw, &t.z.cell,
                                                    ));
                                                }
                                            }
                                            ui.label(
                                                RichText::new(text).color(Color32::WHITE).small(),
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
                                    if let (Some(x), None) = (change, other) {
                                        let _ = resp.on_hover_text(format!(
                                            "{} now; {}",
                                            fmt_num(*n, dec),
                                            signed(x, diff_dec)
                                        ));
                                    } else if let Some(o) = other {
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

/// A breakpoint at the table's edge: a click chooses it for editing (ICA-146) when the axis is stored in the image; a
/// label otherwise (positions, labels written in the definition, another element's values).
fn axis_label(
    ui: &mut egui::Ui,
    look: &mut Look,
    t: &icarus_core::def::Table,
    side: Side,
    i: usize,
    text: &str,
) {
    let rich = RichText::new(text).small().strong();
    if Definition::stored_axis(t, side).is_none() {
        ui.label(rich);
        return;
    }
    let on = look.axis == Some((side, i));
    if ui
        .selectable_label(on, rich)
        .on_hover_text("Click to edit this breakpoint (the axis is stored in the image)")
        .clicked()
    {
        look.axis = Some((side, i));
        look.axis_text = text.to_string();
        look.axis_filled = text.to_string();
    }
}

pub(crate) use icarus_core::mapunits::signed;

/// A change's color by its size against the biggest change in the map: gray for none (and for a change that shows as
/// nothing at `decimals`, so the color never says what the text does not), blue (down) or red (up) the more the bigger,
/// dark enough for white text; amber-gray where there is no number. The size is on a square-root scale, with a floor, so
/// one large change does not turn the real smaller ones gray.
pub(crate) fn change_color(x: f64, biggest: f64, decimals: u8) -> Color32 {
    if !x.is_finite() {
        return Color32::from_rgb(110, 90, 40);
    }
    if !mapunits::shows_change(x, decimals) || biggest <= 0.0 {
        return Color32::from_gray(58);
    }
    let f = (x.abs() / biggest).clamp(0.0, 1.0).sqrt().max(0.3) as f32;
    let lerp = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * f) as u8;
    if x > 0.0 {
        Color32::from_rgb(lerp(70, 200), lerp(58, 50), lerp(58, 45))
    } else {
        Color32::from_rgb(lerp(58, 40), lerp(62, 100), lerp(70, 200))
    }
}

/// Blue (low) to red (high), dark enough for white text.
fn heat(f: f32) -> Color32 {
    let f = f.clamp(0.0, 1.0);
    let lerp = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * f) as u8;
    Color32::from_rgb(lerp(40, 190), lerp(86, 60), lerp(150, 50))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_are_signed_and_colored_by_size() {
        assert_eq!(signed(5.0, 1), "+5.0");
        assert_eq!(signed(-2.04, 1), "-2.0");
        assert_eq!(signed(0.0, 1), "0.0");
        assert_eq!(signed(0.001, 1), "0.0", "rounds to nothing: no plus sign");
        assert_eq!(signed(f64::NAN, 1), "n/a");
        let none = change_color(0.0, 10.0, 1);
        let small = change_color(1.0, 10.0, 1);
        let big = change_color(10.0, 10.0, 1);
        let down = change_color(-10.0, 10.0, 1);
        assert!(
            small.r() > none.r() && big.r() > small.r(),
            "redder with size"
        );
        assert!(down.b() > down.r(), "down is blue");
        assert_ne!(none, big);
        // 0.04 shows as 0.0: gray, as the text says; 5 beside an outlier of 500 is still plainly a change
        assert_eq!(change_color(0.04, 10.0, 1), none);
        assert_ne!(change_color(5.0, 500.0, 1), none);
        let near = change_color(5.0, 500.0, 1);
        assert!(near.r() > 90, "{near:?}");
    }
}
