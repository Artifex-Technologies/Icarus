//! Editing on the Maps page: the row above a map, the keys that edit the chosen cells (ICA-137), and the edits they ask
//! for.

use eframe::egui::{self, Event, Key, RichText};
use icarus_core::block::{Block, Line, Op};
use icarus_core::def::{fmt_num, Data, Definition, Kind, Side};
use icarus_core::mapunits::{self, Shown};
use icarus_core::rom::Rom;
use yggdrasil_ui::theme;

/// An edit asked for on the Maps page, applied after drawing.
pub(crate) enum MapEdit {
    /// An operation on the chosen cells: one cell, or the rectangle chosen.
    Cells(Op),
    Flag(bool),
    /// A stored breakpoint (axis, position from 0, the text typed) set (ICA-146).
    Axis(Side, usize, String),
    /// The chosen cells copied as tab-separated text with their axes (Ctrl+C).
    Copy,
    /// Tab-separated text with axes pasted (Ctrl+V): its values go where its axes say.
    Paste(String),
    /// A map copied from another image as it was worked out and shown (ICA-280), and what the history says of it.
    CopyMap(Box<icarus_core::copymap::Plan>, String),
    /// This map's values back as they were read ("Undo this map"): an edit in the history, so it is undone in turn.
    MapToStock,
    /// Every byte back as it was read ("Undo all"), the same way.
    AllToStock,
    Undo,
    Redo,
    /// History entry i taken back alone.
    Revert(usize),
}

/// How many steps Page Up and Page Down move.
pub(crate) const BIG_STEP: i64 = 10;

/// The row above a map: the chosen cells (one, or a rectangle) and a value to type, step, add, scale or set them to,
/// interpolating and smoothing a rectangle, a switch, and undoing this map. Values are shown and typed in display units
/// (ICA-142: `us`, the customary ones chosen); the edits asked for are in the definition's units (`MapEdit::Cells`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn edit_bar(
    ui: &mut egui::Ui,
    pal: &theme::Palette,
    def: &Definition,
    rom: &Rom,
    e: &icarus_core::def::Element,
    cell: &mut Option<(usize, usize)>,
    sel_end: Option<(usize, usize)>,
    value_text: &mut String,
    value_exact: &mut Option<f64>,
    edit: &mut Option<MapEdit>,
    us: bool,
) {
    let span = match &e.kind {
        Kind::Table(t) => def.span(&t.z),
        Kind::Constant(d) => def.span(d),
        Kind::Flag(_) => None,
    };
    let edited = span
        .as_ref()
        .is_some_and(|r| rom.bytes()[r.clone()] != rom.original()[r.clone()]);
    ui.horizontal_wrapped(|ui| {
        match &e.kind {
            Kind::Flag(f) => {
                if let Ok(mut on) = def.flag(rom, f) {
                    if ui.checkbox(&mut on, "on").changed() {
                        *edit = Some(MapEdit::Flag(on));
                    }
                }
            }
            Kind::Constant(d) | Kind::Table(icarus_core::def::Table { z: d, .. }) => {
                let sh = Shown::new(&d.units, us);
                let dec = sh.decimals(d.decimals);
                if matches!(e.kind, Kind::Constant(_)) && cell.is_none() {
                    *cell = Some((0, 0));
                    if let Ok(v) = def.values(rom, d) {
                        show_value(value_text, value_exact, sh.to_shown(v[0][0]), dec);
                    }
                }
                // a single value's only cell is chosen above, in this same frame
                let Some((r, c)) = *cell else {
                    ui.label(RichText::new("Click a cell to change it.").weak());
                    return;
                };
                let b = Block::new((r, c), sel_end.unwrap_or((r, c)));
                let several = b.rows() * b.cols() > 1;
                if let Kind::Table(t) = &e.kind {
                    // the cells by their axes' values (load / speed, say), as the table's edges show them
                    let shown = mapunits::table(def, rom, t, us).ok();
                    let at = |r: usize, c: usize| shown.as_ref().and_then(|v| v.at(r, c));
                    let label = if several {
                        at(b.top, b.left)
                            .zip(at(b.bottom, b.right))
                            .map(|(a, z)| {
                                format!("{} cells, {a} to {z}:", b.rows() * b.cols())
                            })
                            .unwrap_or_else(|| format!("{} cells:", b.rows() * b.cols()))
                    } else {
                        at(r, c)
                            .map(|a| format!("Cell at {a}:"))
                            .unwrap_or_else(|| format!("Row {}, column {}:", r + 1, c + 1))
                    };
                    ui.label(label);
                }
                let resp = ui.add(
                    egui::TextEdit::singleline(value_text)
                        .id(value_box())
                        .desired_width(90.0),
                )
                .accessible_name("Value");
                ui.label(RichText::new(&sh.unit).weak()).on_hover_text(if sh.converts() {
                    format!(
                        "Shown and typed in {}; the image keeps {}, and each value is stored as the nearest one \
                         the cell holds",
                        sh.unit, d.units
                    )
                } else {
                    "As the definition gives it".to_string()
                });
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                // in the definition's units (ICA-142): an amount added is a difference (9 °F is 5 °C)
                let typed = box_value(value_text, *value_exact, &sh, d, false);
                let added = box_value(value_text, *value_exact, &sh, d, true);
                // a percentage has no unit
                let percent = match *value_exact {
                    Some(x) if fmt_num(x, dec) == value_text.trim() => Some(x),
                    _ => value_text.trim().parse::<f64>().ok().filter(|p| p.is_finite()),
                };
                if ui
                    .button("Set")
                    .on_hover_text("every chosen cell to the value typed (Enter, or * with the box not in use)")
                    .clicked()
                    || enter
                {
                    match typed {
                        Some(v) => *edit = Some(MapEdit::Cells(Op::Set(v))),
                        None => value_text.clear(),
                    }
                }
                if ui
                    .button("-")
                    .on_hover_text("one step down (the - key; Page Down: ten)")
                    .clicked()
                {
                    *edit = Some(MapEdit::Cells(Op::Step(-1)));
                }
                if ui
                    .button("+")
                    .on_hover_text("one step up (the + key; Page Up: ten)")
                    .clicked()
                {
                    *edit = Some(MapEdit::Cells(Op::Step(1)));
                }
                if let Some(v) = added {
                    if ui
                        .button("Add")
                        .on_hover_text("the value typed added to every chosen cell")
                        .clicked()
                    {
                        *edit = Some(MapEdit::Cells(Op::Add(v)));
                    }
                }
                if let Some(p) = percent {
                    if ui
                        .button("Scale %")
                        .on_hover_text("every chosen cell times the value typed, in percent (110: a tenth more)")
                        .clicked()
                    {
                        *edit = Some(MapEdit::Cells(Op::Scale(p)));
                    }
                }
                if several {
                    for (label, tip, op) in [
                        ("Interpolate rows", "H: each row a straight line between its first and last chosen cells", Op::Interpolate(Line::Horizontal)),
                        ("Interpolate columns", "V: each column a straight line between its first and last chosen cells", Op::Interpolate(Line::Vertical)),
                        ("Interpolate plane", "Ctrl+I: every cell between the four corners", Op::Interpolate(Line::Plane)),
                        ("Smooth", "each chosen cell the 1-2-1 mean of itself and the cells around it", Op::Smooth),
                    ] {
                        if ui.button(label).on_hover_text(tip).clicked() {
                            *edit = Some(MapEdit::Cells(op));
                        }
                    }
                } else if let (Ok(at), Ok(math)) = (def.cell_offset(d, r, c), def.math(rom, d)) {
                    if let (Ok(now), Ok(was)) = (rom.read(at, d.cell), rom.read_original(at, d.cell))
                    {
                        if now != was {
                            ui.label(
                                RichText::new(format!(
                                    "was {}",
                                    fmt_num(sh.to_shown(math.eval(was)), dec)
                                ))
                                .color(pal.amber),
                            );
                        }
                    }
                }
            }
        }
        if edited && ui.button("Undo this map").clicked() {
            *edit = Some(MapEdit::MapToStock);
        }
    });
}

/// A stored breakpoint's text as the table's edge shows it, in display units.
pub(crate) fn axis_text(
    def: &Definition,
    rom: &Rom,
    e: &icarus_core::def::Element,
    side: Side,
    index: usize,
    us: bool,
) -> Option<String> {
    let Kind::Table(t) = &e.kind else { return None };
    let axis = if side == Side::X { &t.x } else { &t.y };
    let (v, dec) = def.axis_numbers(rom, axis).ok()??;
    let sh = Shown::new(def.axis_units(axis), us);
    Some(fmt_num(sh.to_shown(*v.get(index)?), sh.decimals(dec)))
}

/// The row for a stored breakpoint chosen by a click on the table's edge (ICA-146): its value to type, the other elements
/// that read the same bytes (named before anything is written; worked out once per breakpoint chosen, not every frame),
/// and the button that sets it. Nothing shows for a map with no breakpoint chosen.
pub(crate) fn axis_bar(
    ui: &mut egui::Ui,
    def: &Definition,
    e: &icarus_core::def::Element,
    look: &mut super::Look,
    edit: &mut Option<MapEdit>,
    us: bool,
) {
    let (Some((side, index)), Kind::Table(t)) = (look.axis, &e.kind) else {
        return;
    };
    let Some(d) = Definition::stored_axis(t, side) else {
        return;
    };
    let key = (e as *const _ as usize, side, index);
    if look.axis_shared.as_ref().map(|k| k.0) != Some(key) {
        let names = def
            .axis_sharers(e, side, index)
            .map(|v| v.iter().map(|s| s.title.clone()).collect::<Vec<_>>())
            .map_err(|x| x.to_string());
        look.axis_shared = Some((key, names));
    }
    let sharers = match &look.axis_shared {
        Some((_, Ok(names))) => names.clone(),
        Some((_, Err(why))) => {
            ui.label(
                RichText::new(format!(
                    "Breakpoint {} of the {} axis cannot be edited: {why}",
                    index + 1,
                    side.name()
                ))
                .color(ui.visuals().warn_fg_color),
            );
            if ui.small_button("Done").clicked() {
                look.axis = None;
            }
            return;
        }
        None => Vec::new(),
    };
    let (text, filled, chosen) = (&mut look.axis_text, &look.axis_filled, &mut look.axis);
    let sh = Shown::new(&d.units, us);
    ui.horizontal_wrapped(|ui| {
        ui.label(format!(
            "Breakpoint {} of the {} axis:",
            index + 1,
            side.name()
        ));
        let resp = ui
            .add(
                egui::TextEdit::singleline(text)
                    .id(egui::Id::unique("maps axis box"))
                    .desired_width(90.0),
            )
            .accessible_name("Breakpoint value");
        ui.label(RichText::new(&sh.unit).weak());
        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let changed = text.trim() != filled.trim();
        if (ui
            .add_enabled(changed, egui::Button::new("Set breakpoint"))
            .on_hover_text(
                "stored once, nearest value the cell holds; the breakpoints must keep rising",
            )
            .clicked()
            || (enter && changed))
            && edit.is_none()
        {
            *edit = Some(MapEdit::Axis(side, index, text.clone()));
        }
        if ui.small_button("Done").clicked() {
            *chosen = None;
        }
    });
    if !sharers.is_empty() {
        ui.label(
            RichText::new(format!(
                "Shared: the same bytes are also read by {}; they change with it (written once).",
                sharers
                    .iter()
                    .map(|s| format!("\"{s}\""))
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
            .color(ui.visuals().warn_fg_color),
        );
    }
}

/// Sets a stored breakpoint typed in display units, as one entry of the edit history (so it is undone like any); says what
/// else reads it. Every gate of `Definition::set_axis` applies.
#[allow(clippy::too_many_arguments)]
pub(crate) fn axis_edit(
    def: &Definition,
    rom: &mut Rom,
    history: &mut icarus_core::history::History,
    e: &icarus_core::def::Element,
    side: Side,
    index: usize,
    text: &str,
    time: &str,
    us: bool,
) -> Result<String, String> {
    let Kind::Table(t) = &e.kind else {
        return Err("not a table".into());
    };
    let d = Definition::stored_axis(t, side)
        .ok_or_else(|| format!("\"{}\" has no stored {} axis", e.title, side.name()))?;
    let sh = Shown::new(&d.units, us);
    let value = sh.read(text, false, true, d)?;
    let sharers: Vec<String> = def
        .axis_sharers(e, side, index)
        .map_err(|x| x.to_string())?
        .iter()
        .map(|s| s.title.clone())
        .collect();
    let what = format!(
        "{} breakpoint {} to {} {}",
        side.name(),
        index + 1,
        text.trim(),
        sh.unit
    );
    history
        .record(def, rom, Some(e), &what, time, |rom| {
            def.set_axis(rom, e, side, index, value).map(|_| ())
        })
        .map_err(|x| sh.refused(&Op::Set(value), d, &x.to_string()))?;
    Ok(if sharers.is_empty() {
        format!("Breakpoint {} set", index + 1)
    } else {
        format!(
            "Breakpoint {} set, written once; \"{}\" reads it too",
            index + 1,
            sharers.join("\", \"")
        )
    })
}

/// Shows `v` in the value box at the map's decimals, kept in full behind the text (`box_value`).
pub(crate) fn show_value(text: &mut String, exact: &mut Option<f64>, v: f64, decimals: u8) {
    *text = fmt_num(v, decimals);
    *exact = Some(v);
}

/// The number in the value box, in the definition's units (ICA-142; `sh` the units it is shown in, `d` the cells): the
/// value put there in full (a cell's, as it is stored) while the box still shows it as it was put there, else the number
/// typed, in the unit shown or with a unit after it (`Shown::read`; `delta` for an amount added). So Set, Enter or *
/// with the box untouched never stores the shown, rounded text (10.75 shown as 11 stays 10.75), and a limit shown is
/// that limit (`Shown::own_value`).
pub(crate) fn box_value(
    text: &str,
    exact: Option<f64>,
    sh: &Shown,
    d: &Data,
    delta: bool,
) -> Option<f64> {
    match exact {
        Some(x) if fmt_num(x, sh.decimals(d.decimals)) == text.trim() => Some(if delta {
            sh.to_own_delta(x)
        } else {
            sh.own_value(x, d)
        }),
        _ => sh.read(text, delta, true, d).ok(),
    }
}

/// The value box's id: `*` takes its value, and its focus keeps the map's keys out of the way of typing.
fn value_box() -> egui::Id {
    egui::Id::unique("maps value box")
}

/// The Maps page's keys, while no text box has the keyboard. Steps and `*` are read as the characters typed, whatever
/// the keyboard's layout and Shift: + or = one step up, - one step down, * every chosen cell to `value`, the box's
/// (`box_value`);
/// Page Up and Page Down `BIG_STEP` steps. H and V interpolate along rows and columns, Ctrl+I the plane, Ctrl+C and
/// Ctrl+V copy and paste the cells as tab-separated text with axes, Ctrl+Z and Ctrl+Shift+Z undo and redo. `cells`: a
/// map or value with cells chosen; `table`: it is a table. The window turns Ctrl+C and Ctrl+V into copy and paste
/// events (the clipboard's text with the paste), which is what is read for them.
pub(crate) fn map_keys(
    ctx: &egui::Context,
    cells: bool,
    table: bool,
    value: Option<f64>,
) -> Option<MapEdit> {
    if ctx.egui_wants_keyboard_input() {
        return None;
    }
    ctx.input(|i| {
        i.events.iter().find_map(|ev| match ev {
            Event::Copy if cells && table => Some(MapEdit::Copy),
            Event::Paste(text) if table => Some(MapEdit::Paste(text.clone())),
            Event::Text(t) if cells => match t.as_str() {
                "+" | "=" => Some(MapEdit::Cells(Op::Step(1))),
                "-" => Some(MapEdit::Cells(Op::Step(-1))),
                "*" => value.map(|v| MapEdit::Cells(Op::Set(v))),
                _ => None,
            },
            Event::Key {
                key,
                pressed: true,
                modifiers: m,
                ..
            } => match key {
                Key::Z if m.command => Some(if m.shift {
                    MapEdit::Redo
                } else {
                    MapEdit::Undo
                }),
                Key::I if m.command && cells && table => {
                    Some(MapEdit::Cells(Op::Interpolate(Line::Plane)))
                }
                _ if m.command || m.alt || !cells => None,
                Key::PageUp => Some(MapEdit::Cells(Op::Step(BIG_STEP))),
                Key::PageDown => Some(MapEdit::Cells(Op::Step(-BIG_STEP))),
                Key::H if table => Some(MapEdit::Cells(Op::Interpolate(Line::Horizontal))),
                Key::V if table => Some(MapEdit::Cells(Op::Interpolate(Line::Vertical))),
                _ => None,
            },
            _ => None,
        })
    })
}
