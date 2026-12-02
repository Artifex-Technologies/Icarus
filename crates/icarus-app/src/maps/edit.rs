//! Editing on the Maps page: the row above a map, the keys that edit the chosen cells (ICA-137), and the edits they ask
//! for.

use eframe::egui::{self, Event, Key, RichText};
use icarus_core::block::{Block, Line, Op};
use icarus_core::def::{fmt_num, Definition, Kind};
use icarus_core::rom::Rom;
use yggdrasil_ui::theme;

/// An edit asked for on the Maps page, applied after drawing.
pub(crate) enum MapEdit {
    /// An operation on the chosen cells: one cell, or the rectangle chosen.
    Cells(Op),
    Flag(bool),
    /// The chosen cells copied as tab-separated text with their axes (Ctrl+C).
    Copy,
    /// Tab-separated text with axes pasted (Ctrl+V): its values go where its axes say.
    Paste(String),
    /// This map's values back as they were read ("Undo this map"): an edit in the history, so it is undone in turn.
    MapToStock,
    /// Every byte back as it was read ("Undo all"), the same way.
    AllToStock,
    Undo,
    Redo,
    /// History entry i taken back alone.
    Revert(usize),
}

/// How many steps + and - move with Shift held.
pub(crate) const BIG_STEP: i64 = 10;

/// The row above a map: the chosen cells (one, or a rectangle) and a value to type, step, add, scale or set them to,
/// interpolating and smoothing a rectangle, a switch, and undoing this map.
#[allow(clippy::too_many_arguments)]
pub(crate) fn edit_bar(
    ui: &mut egui::Ui,
    pal: &theme::Palette,
    def: &Definition,
    rom: &Rom,
    e: &icarus_core::def::Element,
    cell: &mut Option<(usize, usize)>,
    block: Option<Block>,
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
                if matches!(e.kind, Kind::Constant(_)) && cell.is_none() {
                    *cell = Some((0, 0));
                    if let Ok(v) = def.values(rom, d) {
                        *value_text = fmt_num(v[0][0], d.decimals);
                    }
                }
                let (Some((r, c)), Some(b)) = (*cell, block) else {
                    ui.label(RichText::new("Click a cell to change it.").weak());
                    return;
                };
                let several = b.rows() * b.cols() > 1;
                if let Kind::Table(t) = &e.kind {
                    // the cells by their axes' values (load / speed, say), as the table's edges show them
                    let at = |r: usize, c: usize| {
                        def.table(rom, t)
                            .ok()
                            .and_then(|v| Some(format!("{} / {}", v.y.get(r)?, v.x.get(c)?)))
                    };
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
                );
                ui.label(RichText::new(&d.units).weak());
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let typed = value_text.trim().parse::<f64>().ok();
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
                    .on_hover_text("one step down (the - key; with Shift, ten)")
                    .clicked()
                {
                    *edit = Some(MapEdit::Cells(Op::Step(-1)));
                }
                if ui
                    .button("+")
                    .on_hover_text("one step up (the + key; with Shift, ten)")
                    .clicked()
                {
                    *edit = Some(MapEdit::Cells(Op::Step(1)));
                }
                if let Some(v) = typed {
                    if ui
                        .button("Add")
                        .on_hover_text("the value typed added to every chosen cell")
                        .clicked()
                    {
                        *edit = Some(MapEdit::Cells(Op::Add(v)));
                    }
                    if ui
                        .button("Scale %")
                        .on_hover_text("every chosen cell times the value typed, in percent (110: a tenth more)")
                        .clicked()
                    {
                        *edit = Some(MapEdit::Cells(Op::Scale(v)));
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
                                    fmt_num(math.eval(was), d.decimals)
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

/// The value box's id: `*` takes its value, and its focus keeps the map's keys out of the way of typing.
fn value_box() -> egui::Id {
    egui::Id::new("maps value box")
}

/// The Maps page's keys, while no text box has the keyboard: + (or =) and - step the chosen cells (with Shift,
/// `BIG_STEP` steps), * sets them to the value in the box, H and V interpolate along rows and columns, Ctrl+I the plane,
/// Ctrl+C and Ctrl+V copy and paste them as tab-separated text with axes, Ctrl+Z and Ctrl+Shift+Z undo and redo.
/// `cells`: a map or value with cells chosen; `table`: it is a table. The window turns Ctrl+C and Ctrl+V into copy and
/// paste events (the clipboard's text with the paste), which is what is read for them.
pub(crate) fn map_keys(
    ctx: &egui::Context,
    cells: bool,
    table: bool,
    value_text: &str,
) -> Option<MapEdit> {
    if ctx.egui_wants_keyboard_input() {
        return None;
    }
    ctx.input(|i| {
        i.events.iter().find_map(|ev| match ev {
            Event::Copy if cells && table => Some(MapEdit::Copy),
            Event::Paste(text) if table => Some(MapEdit::Paste(text.clone())),
            Event::Text(t) if t == "*" && cells => value_text
                .trim()
                .parse::<f64>()
                .ok()
                .map(|v| MapEdit::Cells(Op::Set(v))),
            Event::Key {
                key,
                pressed: true,
                modifiers: m,
                ..
            } => {
                let n = if m.shift { BIG_STEP } else { 1 };
                match key {
                    Key::Z if m.command => Some(if m.shift {
                        MapEdit::Redo
                    } else {
                        MapEdit::Undo
                    }),
                    Key::I if m.command && cells && table => {
                        Some(MapEdit::Cells(Op::Interpolate(Line::Plane)))
                    }
                    _ if m.command || m.alt || !cells => None,
                    Key::Plus | Key::Equals => Some(MapEdit::Cells(Op::Step(n))),
                    Key::Minus => Some(MapEdit::Cells(Op::Step(-n))),
                    Key::H if table => Some(MapEdit::Cells(Op::Interpolate(Line::Horizontal))),
                    Key::V if table => Some(MapEdit::Cells(Op::Interpolate(Line::Vertical))),
                    _ => None,
                }
            }
            _ => None,
        })
    })
}
