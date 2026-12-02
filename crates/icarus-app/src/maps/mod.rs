//! The Maps page: a definition and an image opened (with a second image or a version to compare), the list of maps, a
//! map's cells, 2D graph or 3D surface (`table.rs`, `surface.rs`), editing a cell (`edit.rs`), opening the files
//! (`load.rs`) and the image's versions (`versions.rs`).

mod edit;
mod load;
mod surface;
mod table;
mod versions;

use crate::App;
use edit::{edit_bar, MapEdit};
use eframe::egui::{self, vec2, CornerRadius, RichText, Sense};
use icarus_core::def::{fmt_num, Definition, Kind};
use icarus_core::rom::{self, Rom};
use table::element_view;
use versions::{version_act, VersionAct};
use yggdrasil_ui::theme;

pub(crate) struct Maps {
    pub(crate) def_path: String,
    pub(crate) bin_path: String,
    pub(crate) cmp_path: String,
    pub(crate) def: Option<Definition>,
    pub(crate) rom: Option<Rom>,
    cmp: Option<Rom>,
    /// Per element: changed between the two images.
    changed: Vec<bool>,
    note: String,
    search: String,
    only_changed: bool,
    pub(crate) selected: Option<usize>,
    /// The table cell (row, column) being edited.
    pub(crate) cell: Option<(usize, usize)>,
    pub(crate) value_text: String,
    /// Checksum descriptions for this definition (<definition>.checksums.toml), and what loading them said.
    specs: Vec<icarus_core::checksum::Spec>,
    specs_note: String,
    save_path: String,
    save_note: String,
    pub(crate) look: Look,
    /// The image's versions kept beside it (icarus-core version.rs), and the one shown against stock.
    versions: Vec<(std::path::PathBuf, icarus_core::version::Version)>,
    version_shown: Option<usize>,
    version_name: String,
    version_note: String,
    version_msg: String,
    /// The version whose deletion is asked and not yet confirmed (ICA-58).
    version_delete: Option<usize>,
}

impl Maps {
    /// Nothing open yet.
    pub(crate) fn empty() -> Maps {
        Maps {
            def_path: String::new(),
            bin_path: String::new(),
            cmp_path: String::new(),
            def: None,
            rom: None,
            cmp: None,
            changed: Vec::new(),
            note: String::new(),
            search: String::new(),
            only_changed: false,
            selected: None,
            cell: None,
            value_text: String::new(),
            specs: Vec::new(),
            specs_note: String::new(),
            save_path: String::new(),
            save_note: String::new(),
            look: Look {
                view: View::Cells,
                yaw: 0.6,
                pitch: 0.9,
            },
            versions: Vec::new(),
            version_shown: None,
            version_name: String::new(),
            version_note: String::new(),
            version_msg: String::new(),
            version_delete: None,
        }
    }
}

/// How a table is shown: its cells, a 2D graph or a 3D surface (surface.rs), and the 3D view's turn and tilt (radians).
pub(crate) struct Look {
    pub(crate) view: View,
    yaw: f32,
    pitch: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum View {
    Cells,
    Graph,
    Surface,
}

/// Per element: whether its values differ between images `a` and `b` (the same size).
fn changed_elements(def: &Definition, a: &[u8], b: &[u8]) -> Vec<bool> {
    let mut changed = vec![false; def.elements.len()];
    for r in rom::diff(a, b) {
        for e in def.covering(r) {
            if let Some(i) = def.elements.iter().position(|x| std::ptr::eq(x, e)) {
                changed[i] = true;
            }
        }
    }
    changed
}

/// Chooses map `i` in the list. Another map than the one chosen drops the chosen cell and the value typed for it, so Set
/// (or Enter) never puts one map's value into another, and a single value opens at its only cell.
fn choose_map(
    selected: &mut Option<usize>,
    cell: &mut Option<(usize, usize)>,
    value_text: &mut String,
    i: usize,
) {
    if *selected != Some(i) {
        *cell = None;
        value_text.clear();
    }
    *selected = Some(i);
}

impl App {
    pub(crate) fn page_maps(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        egui::Grid::new("paths")
            .num_columns(2)
            .spacing(vec2(10.0, 6.0))
            .show(ui, |ui| {
                ui.label("Definition (.xdf, .a2l)");
                ui.add(egui::TextEdit::singleline(&mut self.maps.def_path).desired_width(520.0));
                ui.end_row();
                ui.label("Image (.bin)");
                ui.add(egui::TextEdit::singleline(&mut self.maps.bin_path).desired_width(520.0));
                ui.end_row();
                ui.label("Compare with");
                ui.add(
                    egui::TextEdit::singleline(&mut self.maps.cmp_path)
                        .hint_text(
                            "optional: a modified image or a .version.toml, to see what it changed",
                        )
                        .desired_width(520.0),
                );
                ui.end_row();
            });
        ui.horizontal(|ui| {
            if ui.button("Open").clicked() {
                self.maps.load();
            }
            ui.label(RichText::new(&self.maps.note).weak());
        });
        ui.add_space(6.0);
        let mut edit: Option<MapEdit> = None;
        let mut vact: Option<VersionAct> = None;
        let Maps {
            def,
            rom,
            cmp,
            changed,
            search,
            only_changed,
            selected,
            cell,
            value_text,
            specs,
            specs_note,
            save_path,
            save_note,
            look,
            versions,
            version_shown,
            version_name,
            version_note,
            version_msg,
            version_delete,
            ..
        } = &mut self.maps;
        let (Some(def), Some(rom_mut)) = (def.as_ref(), rom.as_mut()) else {
            return;
        };
        let rom: &Rom = rom_mut;
        // what has been edited, and saving it
        let edits = rom.changes();
        ui.horizontal(|ui| {
            let bytes: usize = edits.iter().map(|r| r.len()).sum();
            if edits.is_empty() {
                ui.label(RichText::new("No edits yet: click a cell to change it.").weak());
            } else {
                ui.label(
                    RichText::new(format!(
                        "Edited: {bytes} byte(s) in {} place(s)",
                        edits.len()
                    ))
                    .color(pal.amber),
                );
                if ui.button("Undo all").clicked() {
                    edit = Some(MapEdit::UndoAll);
                }
            }
        });
        ui.label(RichText::new(specs_note.as_str()).small().weak());
        ui.horizontal(|ui| {
            ui.label("Save as");
            ui.add(egui::TextEdit::singleline(save_path).desired_width(440.0));
            if ui
                .add_enabled(!edits.is_empty(), egui::Button::new("Save"))
                .clicked()
            {
                *save_note = match icarus_core::edit::save(
                    rom,
                    specs,
                    std::path::Path::new(save_path.trim()),
                ) {
                    Ok(saved) => saved.summary(),
                    Err(e) => e,
                };
            }
        });
        if !save_note.is_empty() {
            ui.label(RichText::new(save_note.as_str()).small());
        }
        // versions: stock (the image as read, never changed) and named sets of changes against it, kept beside it
        ui.horizontal_wrapped(|ui| {
            ui.label("Versions:");
            if ui
                .selectable_label(cmp.is_none(), "Stock")
                .on_hover_text("The original image, as it was read: never changed")
                .clicked()
            {
                vact = Some(VersionAct::Stock);
            }
            for (k, (_, v)) in versions.iter().enumerate() {
                let tip = format!(
                    "{} byte(s) changed in {} place(s){}",
                    v.changed_bytes(),
                    v.changes.len(),
                    if v.note.is_empty() {
                        String::new()
                    } else {
                        format!(": {}", v.note)
                    }
                );
                if ui
                    .selectable_label(*version_shown == Some(k), v.name.as_str())
                    .on_hover_text(tip)
                    .clicked()
                {
                    vact = Some(VersionAct::Show(k));
                }
            }
            if let Some(k) = *version_shown {
                if ui
                    .button("Edit from it")
                    .on_hover_text(
                        "Its changes become the edits, to go on from; stock stays as it is",
                    )
                    .clicked()
                {
                    vact = Some(VersionAct::Edit(k));
                }
                let new_name = version_name.trim();
                let label = if new_name.is_empty() {
                    "Rename".to_string()
                } else {
                    format!("Rename to \"{new_name}\"")
                };
                if ui
                    .add_enabled(!new_name.is_empty(), egui::Button::new(label))
                    .on_hover_text("Type the new name in the name box below, then rename; never over another version")
                    .clicked()
                {
                    vact = Some(VersionAct::Rename(k));
                }
                if ui
                    .button("Delete")
                    .on_hover_text("Remove this version's file (asks first); stock and the other versions stay")
                    .clicked()
                {
                    *version_delete = Some(k);
                }
            }
        });
        // deleting a version, once confirmed
        if let Some(k) = *version_delete {
            match versions.get(k).filter(|_| *version_shown == Some(k)) {
                Some((_, v)) => {
                    let name = v.name.clone();
                    ui.horizontal(|ui| {
                        ui.label(format!("Delete version \"{name}\"? Its file goes; stock and the other versions stay."));
                        if ui.button("Delete it").clicked() {
                            vact = Some(VersionAct::Delete(k));
                        }
                        if ui.button("Keep it").clicked() {
                            *version_delete = None;
                        }
                    });
                }
                None => *version_delete = None,
            }
        }
        ui.horizontal(|ui| {
            ui.label("Keep the edits as a version");
            ui.add(egui::TextEdit::singleline(version_name).hint_text("name").desired_width(160.0));
            ui.add(egui::TextEdit::singleline(version_note).hint_text("note (optional)").desired_width(240.0));
            if ui
                .add_enabled(
                    !edits.is_empty() && !version_name.trim().is_empty(),
                    egui::Button::new("Save version"),
                )
                .on_hover_text("A small file of what changed against stock, beside the vehicle's files; never over another file")
                .clicked()
            {
                vact = Some(VersionAct::Save);
            }
        });
        if !version_msg.is_empty() {
            ui.label(RichText::new(version_msg.as_str()).small());
        }
        ui.add_space(4.0);
        let q = search.to_lowercase();
        let shown: Vec<usize> = def
            .elements
            .iter()
            .enumerate()
            .filter(|(i, e)| {
                (!*only_changed || changed[*i])
                    && (q.is_empty()
                        || e.title.to_lowercase().contains(&q)
                        || e.description.to_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect();
        let avail = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(300.0);
                ui.add(
                    egui::TextEdit::singleline(search)
                        .hint_text("Search maps")
                        .desired_width(300.0),
                );
                if cmp.is_some() {
                    ui.checkbox(only_changed, "only what changed");
                }
                ui.label(
                    RichText::new(format!("{} shown", shown.len()))
                        .small()
                        .weak(),
                );
                let rh = 22.0;
                egui::ScrollArea::vertical()
                    .id_salt("elements")
                    .max_height(avail - 70.0)
                    .auto_shrink([false, false])
                    .show_rows(ui, rh, shown.len(), |ui, range| {
                        for &i in &shown[range] {
                            let e = &def.elements[i];
                            let sel = *selected == Some(i);
                            let (rect, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width(), rh),
                                Sense::click(),
                            );
                            if sel {
                                ui.painter()
                                    .rect_filled(rect, CornerRadius::same(4), pal.select);
                            } else if resp.hovered() {
                                ui.painter()
                                    .rect_filled(rect, CornerRadius::same(4), pal.hover);
                            }
                            let col = if changed.get(i).copied().unwrap_or(false) {
                                pal.amber
                            } else {
                                pal.text
                            };
                            ui.painter().text(
                                rect.left_center() + vec2(6.0, 0.0),
                                egui::Align2::LEFT_CENTER,
                                &e.title,
                                egui::FontId::proportional(13.0),
                                col,
                            );
                            if resp.clicked() {
                                choose_map(selected, cell, value_text, i);
                            }
                        }
                    });
            });
            ui.separator();
            ui.vertical(|ui| {
                let Some(i) = *selected else {
                    ui.label("Choose a map on the left.");
                    return;
                };
                let e = &def.elements[i];
                edit_bar(ui, pal, def, rom, e, cell, value_text, &mut edit);
                element_view(ui, pal, def, rom, cmp.as_ref(), e, cell, value_text, look);
            });
        });
        if let Some(a) = vact {
            self.maps.version_msg = version_act(&mut self.maps, a).unwrap_or_else(|e| e);
        }
        // apply what was asked for
        let Some(ed) = edit else { return };
        let (Some(i), Some(rom)) = (self.maps.selected, self.maps.rom.as_mut()) else {
            return;
        };
        let Some(def) = self.maps.def.as_ref() else {
            return;
        };
        let e = &def.elements[i];
        let (row, col) = self.maps.cell.unwrap_or((0, 0));
        let result: Result<(), String> = match (ed, &e.kind) {
            (MapEdit::UndoAll, _) => {
                rom.revert();
                Ok(())
            }
            (MapEdit::UndoElement, Kind::Table(t)) => {
                if let Some(r) = def.span(&t.z) {
                    rom.revert_range(r);
                }
                Ok(())
            }
            (MapEdit::UndoElement, Kind::Constant(d)) => {
                if let Some(r) = def.span(d) {
                    rom.revert_range(r);
                }
                Ok(())
            }
            (MapEdit::Flag(on), Kind::Flag(f)) => {
                def.set_flag(rom, f, on).map_err(|x| x.to_string())
            }
            (
                MapEdit::Set(v),
                Kind::Table(icarus_core::def::Table { z: d, .. }) | Kind::Constant(d),
            ) => def
                .set(rom, d, row, col, v)
                .map(|_| ())
                .map_err(|x| x.to_string()),
            (
                MapEdit::Step(n),
                Kind::Table(icarus_core::def::Table { z: d, .. }) | Kind::Constant(d),
            ) => (|| {
                let at = def.cell_offset(d, row, col).map_err(|x| x.to_string())?;
                let raw = rom.read(at, d.cell).map_err(|x| x.to_string())?;
                // the formula with the values it uses as they are in this image
                let math = def.math(rom, d).map_err(|x| x.to_string())?;
                // one step of the stored number, in the direction the real value goes
                let up = math.eval(raw + 1.0) >= math.eval(raw);
                let new = raw + if up { n as f64 } else { -n as f64 };
                let real = math.eval(new);
                if d.min.is_some_and(|m| real < m) || d.max.is_some_and(|m| real > m) {
                    return Err(format!(
                        "{} is outside the definition's limits",
                        fmt_num(real, d.decimals)
                    ));
                }
                rom.write(at, d.cell, new).map_err(|x| x.to_string())
            })(),
            _ => Ok(()),
        };
        match result {
            Ok(()) => self.maps.save_note.clear(),
            Err(e) => self.maps.save_note = e,
        }
        // the value shown in the box follows the cell
        if let (Some(rom), Some((r, c))) = (self.maps.rom.as_ref(), self.maps.cell) {
            if let Kind::Table(icarus_core::def::Table { z: d, .. }) | Kind::Constant(d) = &e.kind {
                if let Ok(v) = def.values(rom, d) {
                    self.maps.value_text = fmt_num(v[r][c], d.decimals);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ICA-235: choosing another map drops the cell chosen in the one before and the value typed for it; choosing the
    /// same map again keeps them.
    #[test]
    fn another_map_drops_the_chosen_cell_and_typed_value() {
        let mut m = Maps::empty();
        choose_map(&mut m.selected, &mut m.cell, &mut m.value_text, 0);
        m.cell = Some((1, 1));
        m.value_text = "21.0".into();
        choose_map(&mut m.selected, &mut m.cell, &mut m.value_text, 0);
        assert_eq!(
            (m.selected, m.cell, m.value_text.as_str()),
            (Some(0), Some((1, 1)), "21.0")
        );
        choose_map(&mut m.selected, &mut m.cell, &mut m.value_text, 1);
        assert_eq!(
            (m.selected, m.cell, m.value_text.as_str()),
            (Some(1), None, "")
        );
    }
}
