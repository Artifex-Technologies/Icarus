//! A map on the Maps page: a value, a switch, or a table's cells (colored by value, with edits, the second image's
//! changes and the cells chosen outlined; chosen by a click, Shift-click or drag), 2D graph or 3D surface.

use super::edit::show_value;
use super::{surface, trace, Look, View};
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
    last_log: Option<&super::find::LastLog>,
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
            let orig_rom = (cmp.is_none()
                && (mode != Compare::Values || view != View::Cells || look.drive.is_some()))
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
            let overlay = drive_overlay(
                ui,
                pal,
                def,
                rom,
                orig_rom.as_deref(),
                t,
                &v.x,
                &v.y,
                look,
                last_log,
            );
            live_trace(ui, def, rom, e, t, look);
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
            // the edits that stick out from their neighbors (ICA-281), against the stock this map was read with
            let odd = if cmp.is_none() && !rom.changes().is_empty() {
                let key = (t as *const _ as usize, us, stock_key.0);
                let stock = match &look.ghost {
                    Some((k, z)) if *k == key => z.clone(),
                    _ => {
                        let stock = Rom::new(rom.original().to_vec());
                        let z = Rc::new(mapunits::table(def, &stock, t, us).ok().map(|o| o.z));
                        look.ghost = Some((key, z.clone()));
                        z
                    }
                };
                (*stock)
                    .as_ref()
                    .map_or(vec![], |s| icarus_core::review::odd_cells(s, &v.z))
            } else {
                vec![]
            };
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
                                    let flagged = overlay.as_ref().map(|o| &o.shown.notes[r][c]);
                                    let is_odd = odd.contains(&(r, c));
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
                                        } else if look.trace.now() == Some((r, c)) {
                                            Stroke::new(3.0, TRACE)
                                        } else if let Some(age) = look.trace.age((r, c)) {
                                            Stroke::new(
                                                2.0,
                                                TRACE.gamma_multiply(
                                                    1.0 - age as f32 / (trace::TRAIL as f32 + 1.0),
                                                ),
                                            )
                                        } else if in_block {
                                            Stroke::new(2.0, Color32::from_white_alpha(170))
                                        } else if flagged.is_some_and(|f| !f.is_empty()) {
                                            Stroke::new(2.0, pal.red)
                                        } else if is_odd {
                                            Stroke::new(3.0, pal.amber)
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
                                            if look.trace.now() == Some((r, c)) {
                                                text.push_str("\n\u{2022} live");
                                            }
                                            if is_odd {
                                                text.push_str(" ?");
                                            }
                                            if let Some(o) = &overlay {
                                                text.push_str(&format!(
                                                    "\n{} pts",
                                                    o.shown.preview.hits[r][c]
                                                ));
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
                                    let resp = match flagged.filter(|f| !f.is_empty()) {
                                        Some(f) => resp.on_hover_text(f.join("\n")),
                                        None => resp,
                                    };
                                    let resp = if is_odd {
                                        resp.on_hover_text(
                                            "Sticks out from the cells around it: is it what you meant?",
                                        )
                                    } else {
                                        resp
                                    };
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

/// The live trace's cursor and trail.
const TRACE: Color32 = Color32::from_rgb(60, 220, 120);

/// ICA-145: the switch for the live trace and, with it on, the cell in use now worked out from the window's live
/// readings (an axis follows the live value of its unit). Read-only: nothing is sent to a vehicle.
fn live_trace(
    ui: &mut egui::Ui,
    def: &Definition,
    rom: &Rom,
    e: &icarus_core::def::Element,
    t: &icarus_core::def::Table,
    look: &mut Look,
) {
    ui.horizontal(|ui| {
        ui.checkbox(&mut look.trace_on, "Live trace").on_hover_text(
            "While connected and reading live values, a green cursor on the cell the engine is working in (and a short \
             trail of the cells before it), from engine speed, load and the other live values whose unit is the axis's. \
             Read only; nothing is sent to a vehicle.",
        );
    });
    look.trace_needs.clear();
    if !look.trace_on {
        look.trace.clear();
        return;
    }
    // a trail is of one table of one loaded definition
    let key = (e.id, e.title.clone(), look.def_gen);
    let (xu, yu) = (def.axis_units(&t.x), def.axis_units(&t.y));
    // the table's title and, for a linked axis, the title of the element it takes its breakpoints from
    let title = |a: &icarus_core::def::Axis| match a {
        icarus_core::def::Axis::Link { id, .. } => {
            format!("{} {}", e.title, def.by_id(*id).map_or("", |l| &l.title))
        }
        _ => e.title.clone(),
    };
    let (xs, ys) = (
        trace::source_for(xu, &title(&t.x)),
        trace::source_for(yu, &title(&t.y)),
    );
    let (wide_x, wide_y) = (t.z.cols > 1, t.z.rows > 1);
    let (xs_ok, ys_ok) = (xs.as_ref().ok().copied(), ys.as_ref().ok().copied());
    // two axes in one unit would follow one value on both: a diagonal, not a place
    let twin = wide_x && wide_y && xs_ok.is_some_and(|a| ys_ok.is_some_and(|b| a.pid == b.pid));
    let missing = (wide_x && xs_ok.is_none()) || (wide_y && ys_ok.is_none()) || twin;
    let (xs, ys) = (xs_ok, ys_ok);
    let Ok(map) = def.map(rom, t) else {
        look.trace.clear();
        ui.label(
            RichText::new("The live trace cannot place this table (its cells could not be read).")
                .weak(),
        );
        return;
    };
    if missing {
        look.trace.clear();
        let why = [
            (wide_x, trace::source_for(xu, &title(&t.x))),
            (wide_y, trace::source_for(yu, &title(&t.y))),
        ]
        .into_iter()
        .find_map(|(w, r)| r.err().filter(|_| w));
        ui.label(
            RichText::new(format!(
                "No live value follows these axes{} (engine speed for rpm, engine load for %, road speed, intake \
                 pressure, coolant temperature).",
                why.map_or(String::new(), |w| format!(": {w}"))
            ))
            .weak(),
        );
        return;
    }
    let now = trace::cell(
        &map,
        xs.and_then(|s| s.value(&look.live)),
        ys.and_then(|s| s.value(&look.live)),
        def.ends,
    );
    look.trace.follow(key, now);
    look.trace_needs = [(wide_x, xs), (wide_y, ys)]
        .into_iter()
        .filter_map(|(w, s)| Some(s.filter(|_| w)?.pid))
        .collect();
    let names: Vec<String> = [(wide_x, xs, "across"), (wide_y, ys, "down")]
        .into_iter()
        .filter_map(|(w, s, side)| Some(format!("{} {side}", s.filter(|_| w)?.name)))
        .collect();
    if now.is_some() {
        ui.label(RichText::new(format!("Following {}.", names.join(", "))).color(TRACE));
        // the readings come in on their own; draw again for the next
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(250));
    } else {
        ui.label(
            RichText::new(
                "Waiting for live values: connect, then press Start on Live data or Tuning.",
            )
            .weak(),
        );
    }
}

/// ICA-150: a recorded drive on the table shown. Its columns are mapped to the axes by the user (each checked against
/// the axis's unit), its points counted in the cells, and what the edit would meet there flagged.
pub(crate) struct Drive {
    name: String,
    series: Rc<icarus_obd::drivelog::Series>,
    x: Option<usize>,
    y: Option<usize>,
    /// The result for the table, columns and values it was worked out for.
    cached: Option<(DriveKey, Result<Rc<DriveShown>, String>)>,
}

impl Drive {
    /// The flags' words under each cell, when a preview has been worked out (tests).
    #[cfg(test)]
    pub(crate) fn notes(&self) -> Option<&Vec<Vec<Vec<String>>>> {
        match &self.cached.as_ref()?.1 {
            Ok(s) => Some(&s.notes),
            Err(_) => None,
        }
    }
}

/// A preview with what is shown of it, worked out once (not every frame).
struct DriveShown {
    preview: icarus_obd::drivelog::preview::Preview,
    /// The flags that are about each cell, in words.
    notes: Vec<Vec<Vec<String>>>,
    /// The flags that are about no cell (the axes, the limiter), in words.
    general: Vec<String>,
}

/// The largest recording the overlay reads on the window's thread.
const MAX_LOG_BYTES: u64 = 32 * 1024 * 1024;

/// Each flag's words, under the cells it is about; those about no cell apart.
fn notes_grid(
    p: &icarus_obd::drivelog::preview::Preview,
    xl: &[String],
    yl: &[String],
    rows: usize,
    cols: usize,
) -> (Vec<Vec<Vec<String>>>, Vec<String>) {
    let mut notes = vec![vec![Vec::new(); xl.len().max(cols)]; yl.len().max(rows)];
    let mut general = Vec::new();
    for f in &p.flags {
        let text = icarus_obd::drivelog::preview::flag_words(f, xl, yl);
        if f.cells().is_empty() {
            general.push(text.clone());
        }
        for (r, c) in f.cells() {
            notes[r][c].push(text.clone());
        }
    }
    (notes, general)
}

type DriveKey = (usize, Option<usize>, Option<usize>, Vec<Vec<f64>>);

struct Overlay {
    shown: Rc<DriveShown>,
}

/// The drive overlay's controls above the cells and, with the columns chosen, what it shows in them.
#[allow(clippy::too_many_arguments)]
fn drive_overlay(
    ui: &mut egui::Ui,
    pal: &theme::Palette,
    def: &Definition,
    rom: &Rom,
    stock: Option<&Rom>,
    t: &icarus_core::def::Table,
    xl: &[String],
    yl: &[String],
    look: &mut Look,
    last_log: Option<&super::find::LastLog>,
) -> Option<Overlay> {
    use icarus_obd::drivelog::preview;
    let path = last_log.and_then(|l| l.path.as_ref());
    let mut on = look.drive.is_some();
    ui.horizontal(|ui| {
        let r = ui.add_enabled(
            path.is_some() || on,
            egui::Checkbox::new(&mut on, "Drive overlay"),
        );
        let _ = r.on_hover_text(
            "Run the last recording's points through this map as the stock has it and as it is now: how many points \
             fell in each cell, and what the edits would meet there. A table-level preview, not an engine simulation. \
             Nothing is sent to a vehicle.",
        );
    });
    if !on {
        look.drive = None;
        return None;
    }
    if look.drive.is_none() {
        let too_big = path
            .and_then(|p| std::fs::metadata(p).ok())
            .is_some_and(|m| m.len() > MAX_LOG_BYTES);
        let series = path
            .filter(|_| !too_big)
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| icarus_obd::drivelog::series(&text).ok());
        let Some(series) = series else {
            ui.colored_label(
                pal.red,
                if too_big {
                    "The last recording is too big for the overlay (over 32 MiB): use icarus replay."
                } else {
                    "The last recording could not be read."
                },
            );
            return None;
        };
        // a column is chosen for an axis here only when exactly one carries the axis's unit; the user can change it
        // (and not for two axes of the same unit: one column on both is a diagonal)
        let same =
            preview::norm_unit(def.axis_units(&t.x)) == preview::norm_unit(def.axis_units(&t.y));
        let by_unit = |axis: &icarus_core::def::Axis| {
            let u = preview::norm_unit(def.axis_units(axis));
            let hits: Vec<usize> = (0..series.names.len())
                .filter(|i| {
                    !same
                        && !u.is_empty()
                        && preview::column_unit(&series.names[*i])
                            .is_some_and(|c| preview::norm_unit(&c) == u)
                })
                .collect();
            (hits.len() == 1).then(|| hits[0])
        };
        look.drive = Some(Drive {
            name: last_log.map(|l| l.name.clone()).unwrap_or_default(),
            x: by_unit(&t.x),
            y: by_unit(&t.y),
            series: Rc::new(series),
            cached: None,
        });
    }
    let drive = look.drive.as_mut()?;
    ui.label(
        RichText::new(format!(
            "{}: a table-level preview, not an engine simulation. Choose the recording's column for each axis; \
             its unit must be the axis's.",
            drive.name
        ))
        .weak(),
    );
    let names = drive.series.names.clone();
    for (label, axis, slot, wide) in [
        ("Columns", &t.x, &mut drive.x, t.z.cols > 1),
        ("Rows", &t.y, &mut drive.y, t.z.rows > 1),
    ] {
        if !wide {
            continue;
        }
        ui.horizontal(|ui| {
            let unit = def.axis_units(axis);
            let name = ui.label(format!(
                "{label} ({}):",
                if unit.is_empty() { "no unit" } else { unit }
            ));
            egui::ComboBox::from_id_salt(("drive", label))
                .selected_text(slot.map_or("choose a column", |i| names[i].as_str()))
                .show_ui(ui, |ui| {
                    for (i, n) in names.iter().enumerate() {
                        ui.selectable_value(slot, Some(i), n);
                    }
                })
                .response
                .labelled_by(name.id);
        });
    }
    if (t.z.cols > 1 && drive.x.is_none()) || (t.z.rows > 1 && drive.y.is_none()) {
        return None;
    }
    let (Some(stock), Ok(edited), Ok(shown)) = (
        stock.map(|s| def.map(s, t)),
        def.map(rom, t),
        def.table(rom, t),
    ) else {
        return None;
    };
    let Ok(stock) = stock else { return None };
    let key: DriveKey = (t as *const _ as usize, drive.x, drive.y, shown.z.clone());
    if drive.cached.as_ref().map(|c| &c.0) != Some(&key) {
        let ask = preview::Ask {
            x: drive.x.map(|i| drive.series.names[i].as_str()),
            y: drive.y.map(|i| drive.series.names[i].as_str()),
            // the limiter is a constant, not on this table: only `icarus replay --limiter` checks it
            limiter: None,
            limiter_unit: "",
        };
        // the column is named exactly (its own full name), so it is the one found
        let r = preview::preview(
            &drive.series,
            &stock,
            &edited,
            def.axis_units(&t.x),
            def.axis_units(&t.y),
            &ask,
        );
        let r = r.map(|preview| {
            let (notes, general) = notes_grid(&preview, xl, yl, t.z.rows, t.z.cols);
            Rc::new(DriveShown {
                preview,
                notes,
                general,
            })
        });
        drive.cached = Some((key, r));
    }
    match &drive.cached.as_ref()?.1 {
        Err(e) => {
            ui.colored_label(pal.red, e);
            None
        }
        Ok(shown) => {
            let p = &shown.preview;
            ui.label(RichText::new(format!(
                "{} points on the map, {} past an end of an axis, {} left out (engine not running or no reading). \
                 Each cell shows its points; red outline: flagged.",
                p.counted,
                p.outside,
                p.stopped + p.missing
            )));
            for text in &shown.general {
                ui.label(RichText::new(text).color(pal.amber).small());
            }
            for u in &p.unchecked {
                ui.label(RichText::new(u).weak().small());
            }
            Some(Overlay {
                shown: Rc::clone(shown),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_are_put_under_their_cells_and_the_general_ones_apart() {
        use icarus_obd::drivelog::preview::{Flag, Preview};
        let p = Preview {
            hits: vec![vec![0, 0]; 2],
            counted: 0,
            outside: 0,
            missing: 0,
            stopped: 0,
            top_rpm: None,
            flags: vec![
                Flag::Unvisited {
                    at: (1, 0),
                    stock: 1.0,
                    edited: 2.0,
                },
                Flag::OutsideAxes {
                    axis: "x",
                    before: 1,
                    after: 0,
                },
            ],
            unchecked: vec![],
        };
        let (x, y): (Vec<String>, Vec<String>) =
            (vec!["1".into(), "2".into()], vec!["5".into(), "6".into()]);
        let (notes, general) = notes_grid(&p, &x, &y, 2, 2);
        assert!(notes[1][0][0].contains("Never visited"), "{notes:?}");
        assert!(notes[0][0].is_empty() && notes[0][1].is_empty() && notes[1][1].is_empty());
        assert_eq!(general.len(), 1);
        assert!(general[0].contains("Outside the axes"));
    }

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
