//! The Maps page: a definition and an image opened (with a second image or a version to compare), the list of maps, a
//! map's cells, 2D graph or 3D surface (`table.rs`, `surface.rs`), editing a cell or a rectangle of them with the
//! buttons and keys, and the edit history (`edit.rs`, ICA-137), opening the files (`load.rs`), the image's versions
//! (`versions.rs`), copying a map from another image (`copy.rs`, ICA-280), and finding maps: the category tree, the search, the filters and favorites (`find.rs`, ICA-138).

mod copy;
mod edit;
mod find;
mod guard;
#[cfg(test)]
mod guard_tests;
mod hex;
mod load;
mod surface;
mod table;
mod trace;
mod versions;
#[cfg(test)]
mod window_tests;

/// The live values the trace reads (ICA-145).
pub(crate) fn trace_readings(
    on: bool,
    history: &std::collections::HashMap<u8, std::collections::VecDeque<(f64, f64)>>,
    seen: &std::collections::HashMap<u8, std::time::Instant>,
    now: std::time::Instant,
) -> trace::Readings {
    trace::readings(on, history, seen, now)
}

use edit::{box_value, edit_bar, map_keys, show_value, MapEdit};
use eframe::egui::{self, vec2, CornerRadius, RichText, Sense};
use find::{Filter, LastLog, Level, Pick};
use icarus_core::block::{Block, Op};
use icarus_core::def::{fmt_num, Definition, Element, Kind};
use icarus_core::history::{Entry, History};
use icarus_core::mapunits::Shown;
use icarus_core::rom::{self, Rom};
use icarus_core::sidecar::Favorite;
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
    /// The table cell (row, column) being edited: the first corner of the rectangle chosen.
    pub(crate) cell: Option<(usize, usize)>,
    /// The other corner of the rectangle of cells chosen (Shift-click or a drag); None: `cell` alone.
    pub(crate) sel_end: Option<(usize, usize)>,
    /// A drag over the cells is choosing them.
    dragging: bool,
    /// The image's edits this session (ICA-137), in memory only: undone, redone, one taken back alone.
    pub(crate) history: History,
    pub(crate) value_text: String,
    /// The value put in the box in full (a cell's as stored), while the box shows it rounded (`edit::box_value`).
    value_exact: Option<f64>,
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
    /// Map values in the customary units (ICA-142: mph, °F, psi) or as the definition gives them; None follows the
    /// window's units setting (`logs::us_first`). The tests set it.
    pub(crate) customary: Option<bool>,
    /// The units the value box was filled in (customary or not): when the setting changes, the box is filled again
    /// from the chosen cell, so a value typed in one unit is never stored as the other.
    box_units: Option<bool>,
    /// The VIN of the vehicle connected, set by the window: whose an image is, when it is not in a vehicle's folder.
    pub(crate) vin: Option<String>,
    /// What the image open says it is, and whose calibration it is (ICA-143), worked out when it was opened.
    identity: Option<Identity>,
    /// The window's level for maps (ICA-138), set by the window and changed here: Expert shows the maps the definition
    /// leaves untagged too.
    pub(crate) expert: bool,
    /// The definition's favorite maps, by title, kept in its sidecar (ICA-138), and what reading or writing it said.
    favorites: Vec<Favorite>,
    favorites_note: Option<String>,
    only_favorites: bool,
    /// The vehicle's most recent recording's column units, and whether the list shows only the maps they fit.
    last_log: Option<LastLog>,
    only_last_log: bool,
    /// The path box whose list of the vehicle folders' files is open, and the files, listed when it was opened.
    browse: Option<(Pick, Vec<(String, std::path::PathBuf)>)>,
    /// What is edited, worked out again only when the edit history changes (`refresh_edited`).
    edited: Edited,
    /// The status line's parts worked out when the files were opened: the checksums, and the warnings.
    checksums: Checksums,
    warnings: Vec<String>,
    /// The image's bytes, Find and candidate maps (ICA-149).
    hex: hex::HexView,
    /// Emissions classification, the sidecar's soft limits, verification and the Review (ICA-135, ICA-140).
    guard: guard::GuardState,
    /// Copying the map shown from another image (ICA-280).
    copy: copy::CopyFrom,
}

/// The image's edits as the page shows them: the byte ranges changed and how many maps they touch, as of the edit
/// history's `revision` (None: not worked out yet).
#[derive(Clone, Debug, Default)]
pub(crate) struct Edited {
    revision: Option<u64>,
    changes: Vec<std::ops::Range<usize>>,
    maps: usize,
    /// Per element: its bytes differ from stock (ICA-141), marked in the list when no second image is compared.
    marks: Vec<bool>,
    /// The edited bytes that lie in emissions-classified tables (ICA-135), and the titles of the maps that read them.
    emissions: Vec<std::ops::Range<usize>>,
    emissions_titles: Vec<String>,
}

/// The checksums of the image as it was read, for the status line.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Checksums {
    /// No description for this definition.
    Unknown,
    /// The description did not read.
    Unread,
    /// Every one right: how many.
    Right(usize),
    /// Those not right, by name.
    Wrong(Vec<String>),
}

/// What an image says it is and whose it is (ICA-143), as the Maps page shows it.
pub(crate) struct Identity {
    /// Size, CRC-32, the family, and whose calibration it is: the line always shown.
    pub(crate) line: String,
    /// The runs shaped like calibration IDs and part numbers, with their offsets.
    pub(crate) runs: Vec<String>,
}

impl Maps {
    /// What the Tasks page's recipe was looked for with (ICA-259), cheap to ask every frame: the files open here, and the
    /// image's size. None until a definition and an image are open.
    pub(crate) fn task_key(&self) -> Option<String> {
        let (_, rom) = (self.def.as_ref()?, self.rom.as_ref()?);
        Some(format!(
            "{}|{}|{}",
            self.def_path.trim(),
            self.bin_path.trim(),
            rom.len()
        ))
    }

    /// The files the wizards work on, cloned: asked for only when `task_key` changes.
    pub(crate) fn task_inputs(&self) -> Option<crate::tasks::Inputs> {
        let (def, rom) = (self.def.as_ref()?, self.rom.as_ref()?);
        Some(crate::tasks::Inputs {
            def: def.clone(),
            def_path: std::path::PathBuf::from(self.def_path.trim()),
            image: std::path::PathBuf::from(self.bin_path.trim()),
            original: rom.original().to_vec(),
            held: icarus_core::emissions::held(&self.guard.image_sha),
        })
    }

    /// Opens these two files as the path boxes and Open do (for the window's tests).
    #[cfg(test)]
    pub(crate) fn open_paths(&mut self, def: &str, bin: &str) {
        self.def_path = def.into();
        self.bin_path = bin.into();
        self.load();
    }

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
            sel_end: None,
            dragging: false,
            history: History::default(),
            value_text: String::new(),
            value_exact: None,
            specs: Vec::new(),
            specs_note: String::new(),
            save_path: String::new(),
            save_note: String::new(),
            look: Look {
                view: View::Cells,
                compare: icarus_core::mapunits::Compare::Values,
                axis: None,
                axis_text: String::new(),
                axis_filled: String::new(),
                axis_key: (None, 0),
                axis_shared: None,
                stock: None,
                ghost: None,
                yaw: 0.6,
                pitch: 0.9,
                raw: false,
                drive: None,
                trace_on: false,
                trace_needs: vec![],
                live: Default::default(),
                trace: Default::default(),
                def_gen: 0,
            },
            versions: Vec::new(),
            version_shown: None,
            version_name: String::new(),
            version_note: String::new(),
            version_msg: String::new(),
            version_delete: None,
            customary: None,
            box_units: None,
            vin: None,
            identity: None,
            expert: false,
            favorites: Vec::new(),
            favorites_note: None,
            only_favorites: false,
            last_log: None,
            only_last_log: false,
            browse: None,
            edited: Edited::default(),
            checksums: Checksums::Unknown,
            warnings: Vec::new(),
            hex: hex::HexView::new(),
            guard: guard::GuardState::default(),
            copy: copy::CopyFrom::default(),
        }
    }

    /// The status line (ICA-138): the checksums of the image as read, the edits, and the warnings (maps an edit is
    /// refused for while a check is open, the image's size against the definition's, the favorites' sidecar); and
    /// whether it holds anything to look at before saving.
    pub(crate) fn status(&self) -> (String, bool) {
        if self.def.is_none() || self.rom.is_none() {
            return (
                "Nothing open: a definition and an image, then Open.".into(),
                false,
            );
        }
        let checksums = match &self.checksums {
            Checksums::Unknown => {
                "Checksums unknown for this definition (a saved file is for study, not for a module)".to_string()
            }
            Checksums::Unread => "Checksums: their description did not read".to_string(),
            Checksums::Right(n) => format!("Checksums OK: {n} known, right in the image as read"),
            Checksums::Wrong(bad) => format!("Checksums not right in the image as read: {}", bad.join(", ")),
        };
        let changes = &self.edited.changes;
        let edits = if changes.is_empty() {
            "no edits".to_string()
        } else {
            format!(
                "{} map(s) edited, {} byte(s) in {} place(s)",
                self.edited.maps,
                changes.iter().map(|r| r.len()).sum::<usize>(),
                changes.len()
            )
        };
        let mut warnings = self.warnings.clone();
        warnings.extend(self.favorites_note.clone());
        let warn = !warnings.is_empty() || !matches!(self.checksums, Checksums::Right(_));
        let warned = if warnings.is_empty() {
            "no warnings".to_string()
        } else {
            format!("Warnings: {}", warnings.join("; "))
        };
        (format!("{checksums} · {edits} · {warned}"), warn)
    }

    /// Drops the breakpoint chosen for editing when what it was chosen for has changed: another map chosen, a definition or
    /// image opened, an undo, a redo or any edit (the edit history's revision moves with each). Without it a breakpoint
    /// clicked in one map would be set in the next one chosen.
    fn sync_axis(&mut self) {
        let key = (self.selected, self.history.revision());
        if self.look.axis_key != key {
            self.look.axis_key = key;
            self.look.axis = None;
            self.look.axis_text.clear();
            self.look.axis_filled.clear();
        }
    }

    /// The edits worked out again when the edit history has changed since (every change to the image goes through
    /// it), not at every frame.
    fn refresh_edited(&mut self) {
        let (Some(def), Some(rom)) = (&self.def, &self.rom) else {
            self.edited = Edited::default();
            return;
        };
        let revision = self.history.revision();
        if self.edited.revision == Some(revision) {
            return;
        }
        let changes = rom.changes();
        let marks = def.covered(&changes);
        let mut titles: Vec<&str> = def
            .elements
            .iter()
            .zip(&marks)
            .filter(|(_, m)| **m)
            .map(|(e, _)| e.title.as_str())
            .collect();
        titles.sort_unstable();
        titles.dedup();
        let maps = titles.len();
        let (emissions, emissions_titles) = self.emissions_in(&changes);
        self.edited = Edited {
            revision: Some(revision),
            maps,
            changes,
            marks,
            emissions,
            emissions_titles,
        };
        if let (Some(def), Some(rom)) = (&self.def, &self.rom) {
            self.guard.refresh_crossings(def, rom);
        }
    }

    /// The vehicle folders' files listed when the box `pick`'s list was opened, each a button that puts its path in
    /// the box.
    fn browse_list(&mut self, ui: &mut egui::Ui) {
        let Some((pick, files)) = &self.browse else {
            return;
        };
        let pick = *pick;
        let mut chosen = None;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            if files.is_empty() {
                ui.label(
                    RichText::new(
                        "No such files in the garage's vehicle folders (Definitions, OEM tunes, Custom tunes): type \
                         the path instead.",
                    )
                    .weak(),
                );
            }
            egui::ScrollArea::vertical()
                .id_salt("browse")
                .max_height(160.0)
                .show(ui, |ui| {
                    for (label, path) in files {
                        if ui.selectable_label(false, label.as_str()).clicked() {
                            chosen = Some(path.display().to_string());
                        }
                    }
                });
        });
        if let Some(p) = chosen {
            match pick {
                Pick::Definition => self.def_path = p,
                Pick::Image => self.bin_path = p,
                Pick::Compare => self.cmp_path = p,
            }
            self.browse = None;
        }
    }

    /// Marks the map `i` a favorite, or not, in the definition's sidecar; the favorites as kept, or why not.
    fn favorite(&mut self, i: usize, on: bool) {
        let Some(e) = self.def.as_ref().and_then(|d| d.elements.get(i)) else {
            return;
        };
        let Some(config) = find::config_dir() else {
            self.favorites_note = Some("favorites not kept: no config folder".into());
            return;
        };
        match find::set_favorite(std::path::Path::new(self.def_path.trim()), &config, e, on) {
            Ok(f) => {
                self.favorites = f;
                self.favorites_note = None;
            }
            Err(e) => self.favorites_note = Some(format!("favorites not kept: {e}")),
        }
    }
}

/// One map's row in the list.
struct MapRow<'a> {
    title: &'a str,
    chosen: bool,
    changed: bool,
    favorite: bool,
}

/// A map's row: its title (amber when the second image changes it), a dot at the end for a favorite; whether it was
/// clicked. It is painted, so it says its name and state for a screen reader (and the window's tests) itself.
fn map_row(ui: &mut egui::Ui, pal: &theme::Palette, rh: f32, row: &MapRow) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), rh), Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, row.chosen, row.title)
    });
    if ui.is_rect_visible(rect) {
        if row.chosen {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(4), pal.select);
        } else if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(4), pal.hover);
        }
        let col = if row.changed { pal.amber } else { pal.text };
        ui.painter().text(
            rect.left_center() + vec2(6.0, 0.0),
            egui::Align2::LEFT_CENTER,
            row.title,
            egui::FontId::proportional(13.0),
            col,
        );
        if row.favorite {
            ui.painter()
                .circle_filled(rect.right_center() - vec2(10.0, 0.0), 3.5, pal.amber);
        }
    }
    resp.clicked()
}

/// How a table is shown: its cells, a 2D graph or a 3D surface (surface.rs), and the 3D view's turn and tilt (radians).
pub(crate) struct Look {
    pub(crate) view: View,
    /// Values, difference (new minus old) or percent against stock or the second image (ICA-141).
    pub(crate) compare: icarus_core::mapunits::Compare,
    /// The stored breakpoint chosen for editing (ICA-146): which axis and its position (from 0); clicked in the table's
    /// edge. `axis_text` is what is typed for it, `axis_filled` what the box was filled with (a value not changed is
    /// not stored back rounded).
    pub(crate) axis: Option<(icarus_core::def::Side, usize)>,
    pub(crate) axis_text: String,
    axis_filled: String,
    /// What the axis choice was made for: the map chosen and the edit history's revision then. When either moves (another
    /// map, an undo, a redo, any edit) the choice is dropped (`Maps::sync_axis`), so a breakpoint chosen in one map is never
    /// set in another.
    axis_key: (Option<usize>, u64),
    /// The other elements that read the chosen breakpoint's bytes, worked out once for (element, side, index) and not
    /// at every frame; or why not.
    axis_shared: Option<AxisShared>,
    /// The stock image as a `Rom` and the stock's table of the map shown, kept for the pictures and the difference views
    /// (the image is copied once per opening, not at every frame); dropped when a definition or image is opened.
    stock: Option<((usize, usize), std::rc::Rc<Rom>)>,
    ghost: Option<Ghost>,
    yaw: f32,
    pitch: f32,
    /// ICA-149: each cell also shows its stored number, in decimal and hex.
    pub(crate) raw: bool,
    /// ICA-150: the drive overlay on the table shown, when it is on.
    pub(crate) drive: Option<table::Drive>,
    /// ICA-145: the live trace on the table shown, when it is on; the window's latest live readings, by PID, and the
    /// cursor and trail kept from them.
    pub(crate) trace_on: bool,
    /// The standard values the axes of the table shown follow, while the trace is on (ICA-279: the window reads them).
    pub(crate) trace_needs: Vec<u8>,
    pub(crate) live: trace::Readings,
    pub(crate) trace: trace::Trace,
    /// Counts the definitions loaded: a trail belongs to one table of one definition.
    pub(crate) def_gen: u64,
}

type AxisShared = (
    (usize, icarus_core::def::Side, usize),
    Result<Vec<String>, String>,
);
/// The stock's values of the table at this address (as shown, in these units; the last is the stock's key), or None where
/// they would not read.
type Ghost = ((usize, bool, usize), std::rc::Rc<Option<Vec<Vec<f64>>>>);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum View {
    Cells,
    Graph,
    Surface,
}

/// Per element: whether its values differ between images `a` and `b` (the same size).
fn changed_elements(def: &Definition, a: &[u8], b: &[u8]) -> Vec<bool> {
    def.covered(&rom::diff(a, b))
}

/// Chooses map `i` in the list. Another map than the one chosen drops the chosen cell and the value typed for it, so Set
/// (or Enter) never puts one map's value into another, and a single value opens at its only cell.
fn choose_map(
    selected: &mut Option<usize>,
    cell: &mut Option<(usize, usize)>,
    sel_end: &mut Option<(usize, usize)>,
    value_text: &mut String,
    value_exact: &mut Option<f64>,
    i: usize,
) {
    if *selected != Some(i) {
        *cell = None;
        *sel_end = None;
        value_text.clear();
        *value_exact = None;
    }
    *selected = Some(i);
}

impl Maps {
    /// The page: what to open, the edits and saving them, the versions, the list of maps and the chosen one.
    pub(crate) fn page(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        self.files(ui, pal);
        self.maps(ui, pal, false);
    }

    /// The map in use alone, for the Tuning page (ICA-279): the maps in one list to choose from, the edit buttons, the
    /// warnings and the map. Files, saving and versions stay on the Maps page.
    pub(crate) fn map_only(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        if self.def.is_none() || self.rom.is_none() {
            ui.label("No map is open: open a definition and an image on the Maps page.");
            return;
        }
        self.refresh_edited();
        self.maps(ui, pal, true);
    }

    /// The standard values the live trace needs for the table shown (none while it is off).
    pub(crate) fn trace_needs(&self) -> &[u8] {
        &self.look.trace_needs
    }

    /// What to open, and what the image is.
    fn files(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        let browse = &mut self.browse;
        let mut toggle = |ui: &mut egui::Ui, label: &str, pick: Pick| {
            let open = browse.as_ref().is_some_and(|b| b.0 == pick);
            if ui
                .selectable_label(open, label)
                .on_hover_text("The files in the garage's vehicle folders, to choose from")
                .clicked()
            {
                // listed once, as it opens
                *browse = (!open).then(|| {
                    (
                        pick,
                        find::vehicle_files(&icarus_obd::garage::library(), pick),
                    )
                });
            }
        };
        // (a grid gives a field in a middle column no more than its first, narrow guess: the least width says otherwise)
        let field = vec2((ui.available_width() - 480.0).clamp(140.0, 520.0), 0.0);
        egui::Grid::new("paths")
            .num_columns(3)
            .spacing(vec2(10.0, 6.0))
            .show(ui, |ui| {
                let name = ui.label("Definition (.xdf, .a2l, .xml, WinOLS .csv)");
                ui.add(
                    egui::TextEdit::singleline(&mut self.def_path)
                        .desired_width(field.x)
                        .min_size(field),
                )
                .labelled_by(name.id);
                toggle(ui, "Definitions...", Pick::Definition);
                ui.end_row();
                let name = ui.label("Image (.bin)");
                ui.add(
                    egui::TextEdit::singleline(&mut self.bin_path)
                        .desired_width(field.x)
                        .min_size(field),
                )
                .labelled_by(name.id);
                toggle(ui, "Images...", Pick::Image);
                ui.end_row();
                let name = ui.label("Compare with");
                ui.add(
                    egui::TextEdit::singleline(&mut self.cmp_path)
                        .hint_text(
                            "optional: a modified image or a .version.toml, to see what it changed",
                        )
                        .desired_width(field.x)
                        .min_size(field),
                )
                .labelled_by(name.id);
                toggle(ui, "Images and versions...", Pick::Compare);
                ui.end_row();
            });
        self.browse_list(ui);
        ui.horizontal(|ui| {
            if ui.button("Open").clicked() {
                self.load();
            }
            ui.label(RichText::new(&self.note).weak());
        });
        // always shown: the checksums, the edits, and what to know before saving (ICA-138)
        self.refresh_edited();
        let (status, warn) = self.status();
        ui.label(
            RichText::new(status)
                .small()
                .color(if warn { pal.amber } else { pal.text }),
        );
        if let Some(id) = &self.identity {
            ui.label(RichText::new(&id.line).small());
            egui::CollapsingHeader::new(
                RichText::new("Runs in the image shaped like calibration IDs and part numbers")
                    .small(),
            )
            .id_salt("image runs")
            .show(ui, |ui| {
                for r in &id.runs {
                    ui.label(RichText::new(r).small().weak());
                }
            });
        }
        // ICA-149: into the image itself, with or without a definition
        if let Some(rom) = self.rom.as_ref() {
            let (hex, def, cmp, selected) = (&mut self.hex, &self.def, &self.cmp, self.selected);
            egui::CollapsingHeader::new(RichText::new("Bytes, Find and candidate maps").small())
                .id_salt("image bytes")
                .show(ui, |ui| {
                    hex.panel(ui, rom, def.as_ref(), cmp.as_ref(), selected)
                });
        }
        ui.add_space(6.0);
    }

    fn maps(&mut self, ui: &mut egui::Ui, pal: &theme::Palette, compact: bool) {
        self.sync_axis();
        let mut edit: Option<MapEdit> = None;
        let mut vact: Option<VersionAct> = None;
        let us = self.customary.unwrap_or_else(crate::logs::us_first);
        let Maps {
            def,
            rom,
            cmp,
            changed,
            search,
            only_changed,
            only_favorites,
            only_last_log,
            last_log,
            expert,
            favorites,
            selected,
            cell,
            sel_end,
            dragging,
            history,
            value_text,
            value_exact,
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
            edited,
            box_units,
            guard,
            copy,
            ..
        } = self;
        let (Some(def), Some(rom_mut)) = (def.as_ref(), rom.as_mut()) else {
            return;
        };
        let rom: &Rom = rom_mut;
        // the value box in the units shown: filled again from the chosen cell when they change (and for a cell chosen
        // before the page was first drawn)
        if *box_units != Some(us) {
            if let Some(n) = selected
                .and_then(|i| data_of(&def.elements[i]))
                .and_then(|d| Some((d, (*cell)?)))
                .and_then(|(d, (r, c))| Some((d, *def.values(rom, d).ok()?.get(r)?.get(c)?)))
            {
                let sh = Shown::new(&n.0.units, us);
                show_value(
                    value_text,
                    value_exact,
                    sh.to_shown(n.1),
                    sh.decimals(n.0.decimals),
                );
            }
            *box_units = Some(us);
        }
        // what has been edited, and saving it
        let edits = &edited.changes;
        if compact {
            let bytes: usize = edits.iter().map(|r| r.len()).sum();
            if bytes > 0 {
                ui.label(
                    RichText::new(format!(
                        "Edited: {bytes} byte(s) in {} place(s), not saved: Maps page, Save",
                        edits.len()
                    ))
                    .small()
                    .color(pal.amber),
                );
            }
        } else {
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
                    if ui
                    .button("Undo all")
                    .on_hover_text(
                        "Every byte back as it was read, as one edit: Ctrl+Z brings the edits back",
                    )
                    .clicked()
                {
                    edit = Some(MapEdit::AllToStock);
                }
                    if ui
                        .button("Review")
                        .on_hover_text("Every changed map, old to new, before a save for a module")
                        .clicked()
                    {
                        guard.review_open = !guard.review_open;
                    }
                }
            });
        }
        // ICA-135: an edit that touches emissions-classified tables is warned about before it is saved
        if !edited.emissions_titles.is_empty() {
            ui.label(
                RichText::new(icarus_core::emissions::warning(&edited.emissions_titles))
                    .small()
                    .color(pal.amber),
            );
        }
        if let Some(n) = &guard.sidecar_note {
            ui.label(RichText::new(n.as_str()).small().color(pal.amber));
        }
        if guard.review_open && !compact {
            guard::review_ui(ui, pal, def, rom, edited, guard, history.revision());
        }
        if !compact {
            let review_missing = guard.review_missing(history.revision(), !specs.is_empty());
            history_rows(ui, def, history, &mut edit, us);
            ui.label(RichText::new(specs_note.as_str()).small().weak());
            ui.horizontal(|ui| {
            let name = ui.label("Save as");
            ui.add(egui::TextEdit::singleline(save_path).desired_width(440.0))
                .labelled_by(name.id);
            if ui
                .add_enabled(!edits.is_empty() && !review_missing, egui::Button::new("Save"))
                .on_hover_text("A save for a module needs the Review first")
                .on_disabled_hover_text(if edits.is_empty() {
                    "No edits to save"
                } else {
                    "Review the changes first: a save for a module is made only after the Review has been shown"
                })
                .clicked()
            {
                *save_note = match icarus_core::edit::save(
                    rom,
                    specs,
                    std::path::Path::new(save_path.trim()),
                ) {
                    Ok(saved) => {
                        let logged = log_emissions(edited, "an image");
                        format!("{}{logged}", saved.summary())
                    }
                    Err(e) => e,
                };
            }
        });
            ui.horizontal(|ui| {
                ui.label("Reason for crossing a soft limit");
                ui.add(
                    egui::TextEdit::singleline(&mut guard.reason)
                        .hint_text("typed here before an edit that crosses a map's warning band")
                        .desired_width(360.0),
                );
            });
        }
        if !save_note.is_empty() {
            ui.label(RichText::new(save_note.as_str()).small());
        }
        if !compact {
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
        }
        ui.add_space(4.0);
        let q = search.to_lowercase();
        let filter = Filter {
            query: &q,
            only_changed: *only_changed,
            only_favorites: *only_favorites,
            last_log: last_log.as_ref().filter(|_| *only_last_log),
            customary: us,
            level: if *expert {
                Level::Expert
            } else {
                Level::Tuning
            },
        };
        // the maps that differ (ICA-141): from the second image or version when one is compared, else from stock
        let marks: &[bool] = if cmp.is_some() {
            changed
        } else {
            &edited.marks
        };
        let (shown, above) = find::shown(def, &filter, marks, favorites);
        let groups = find::tree(def, &shown);
        // a search or a filter opens every heading; so does a single one
        let narrowed = !q.is_empty() || *only_changed || *only_favorites || *only_last_log;
        let open_all = narrowed || groups.len() == 1;
        let mut fav_act: Option<(usize, bool)> = None;
        let avail = ui.available_height();
        if compact {
            ui.horizontal(|ui| {
                let title = selected.map_or("Choose a map", |i| def.elements[i].title.as_str());
                let name = ui.label("Map");
                egui::ComboBox::from_id_salt("tuning-map")
                    .selected_text(title)
                    .width(320.0)
                    .height(420.0)
                    .show_ui(ui, |ui| {
                        for (name, maps) in &groups {
                            ui.label(RichText::new(name.as_str()).small().weak());
                            for &i in maps {
                                let on = *selected == Some(i);
                                if ui.selectable_label(on, &def.elements[i].title).clicked() && !on
                                {
                                    choose_map(selected, cell, sel_end, value_text, value_exact, i);
                                }
                            }
                        }
                    })
                    .response
                    .labelled_by(name.id);
            });
        }
        ui.horizontal_top(|ui| {
            if !compact {
            ui.vertical(|ui| {
                ui.set_width(300.0);
                ui.add(
                    egui::TextEdit::singleline(search)
                        .hint_text("Search maps: a name, a word, a unit (rpm, °F)")
                        .desired_width(300.0),
                );
                ui.horizontal_wrapped(|ui| {
                    if cmp.is_some() || marks.iter().any(|m| *m) {
                        ui.checkbox(only_changed, "only what changed");
                    }
                    ui.checkbox(only_favorites, "favorites");
                    let used = ui.add_enabled(
                        last_log.is_some(),
                        egui::Checkbox::new(only_last_log, "used in the last log"),
                    );
                    match last_log {
                        Some(l) => used.on_hover_text(l.rule()),
                        None => used.on_disabled_hover_text(
                            "No recording of this vehicle (or any, with none named) was found to go by",
                        ),
                    };
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Level").small());
                    ui.selectable_value(expert, false, "Tuning")
                        .on_hover_text("The maps the definition puts in a category");
                    ui.selectable_value(expert, true, "Expert")
                        .on_hover_text("Every map, those the definition leaves untagged (Other) too");
                });
                let held = if above > 0 {
                    format!("; {above} more at Expert")
                } else {
                    String::new()
                };
                ui.label(
                    RichText::new(format!("{} shown{held}", shown.len()))
                        .small()
                        .weak(),
                );
                // nothing to show but what the level holds back: said plainly, not left as an empty list
                if shown.is_empty() && above > 0 {
                    ui.label(format!(
                        "{above} map(s) have no category: choose Expert to see them."
                    ));
                }
                let rh = 22.0;
                egui::ScrollArea::vertical()
                    .id_salt("elements")
                    .max_height(avail - 110.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (name, maps) in &groups {
                            egui::CollapsingHeader::new(format!("{name} ({})", maps.len()))
                                .id_salt(("category", name.as_str()))
                                .default_open(open_all)
                                .open(narrowed.then_some(true))
                                .show(ui, |ui| {
                                    for &i in maps {
                                        let e = &def.elements[i];
                                        let row = MapRow {
                                            title: &e.title,
                                            chosen: *selected == Some(i),
                                            changed: marks.get(i).copied().unwrap_or(false),
                                            favorite: find::is_favorite(favorites, e),
                                        };
                                        if map_row(ui, pal, rh, &row) {
                                            choose_map(
                                                selected,
                                                cell,
                                                sel_end,
                                                value_text,
                                                value_exact,
                                                i,
                                            );
                                        }
                                    }
                                });
                        }
                    });
            });
            ui.separator();
            }
            ui.vertical(|ui| {
                let Some(i) = *selected else {
                    if !compact {
                        ui.label("Choose a map on the left.");
                    }
                    return;
                };
                let e = &def.elements[i];
                let mut fav = find::is_favorite(favorites, e);
                if ui
                    .checkbox(&mut fav, "Favorite")
                    .on_hover_text(
                        "Kept with the definition, in its sidecar file beside it (or in the config folder)",
                    )
                    .changed()
                {
                    fav_act = Some((i, fav));
                }
                guard::help_ui(ui, pal, guard, def, e);
                edit_bar(
                    ui,
                    pal,
                    def,
                    rom,
                    e,
                    cell,
                    *sel_end,
                    value_text,
                    value_exact,
                    &mut edit,
                    us,
                );
                edit::axis_bar(ui, def, e, look, &mut edit, us);
                copy::panel(
                    ui,
                    pal,
                    def,
                    rom,
                    (i, e),
                    cell.map(|a| Block::new(a, sel_end.unwrap_or(a))),
                    history.revision(),
                    copy,
                    &mut edit,
                    us,
                );
                element_view(
                    ui,
                    pal,
                    def,
                    rom,
                    cmp.as_ref(),
                    e,
                    cell,
                    sel_end,
                    dragging,
                    value_text,
                    value_exact,
                    look,
                    us,
                    last_log.as_ref(),
                );
            });
        });
        // the map's keys, while no text box has the keyboard
        if edit.is_none() {
            let kind = selected.map(|i| &def.elements[i].kind);
            let table = matches!(kind, Some(Kind::Table(_)));
            let cells = cell.is_some() && matches!(kind, Some(Kind::Table(_) | Kind::Constant(_)));
            let value = selected
                .and_then(|i| data_of(&def.elements[i]))
                .and_then(|d| {
                    box_value(
                        value_text,
                        *value_exact,
                        &Shown::new(&d.units, us),
                        d,
                        false,
                    )
                });
            edit = map_keys(ui.ctx(), cells, table, value);
        }
        if let Some(a) = vact {
            self.version_msg = version_act(self, a).unwrap_or_else(|e| e);
        }
        if let Some((i, on)) = fav_act {
            self.favorite(i, on);
        }
        // apply what was asked for
        let Some(ed) = edit else { return };
        let time = icarus_obd::drive::began_now();
        let ctx = ui.ctx().clone();
        let Maps {
            def,
            rom,
            selected,
            cell,
            sel_end,
            value_text,
            value_exact,
            save_note,
            history,
            look,
            guard,
            ..
        } = self;
        let (Some(def), Some(rom)) = (def.as_ref(), rom.as_mut()) else {
            return;
        };
        let e = selected.map(|i| &def.elements[i]);
        let block = cell.map(|a| Block::new(a, sel_end.unwrap_or(a)));
        let kept = |r: Result<bool, icarus_core::def::DefError>| {
            r.map(|_| String::new()).map_err(|x| x.to_string())
        };
        let result: Result<String, String> = match ed {
            // in the definition's units (ICA-142: the value box reads what was typed into them once), each cell then
            // stored as the nearest value it holds; the history keeps what was asked in both units. A percentage of a
            // unit with an offset shown converted is refused (`Shown::check`)
            MapEdit::Cells(op) => match (e, block, e.and_then(data_of)) {
                (Some(e), Some(b), Some(d)) => {
                    let sh = Shown::new(&d.units, us);
                    // a value typed past a limit but shown as it, taken at the limit: said in the history
                    let mut what = sh.describe(&op, d);
                    if let Op::Set(v) = op {
                        if let Some(note) = sh
                            .reading(value_text, false, true, d)
                            .ok()
                            .filter(|r| r.value == v)
                            .and_then(|r| sh.at_limit_note(&r, d))
                        {
                            what = format!("{what}, {} {}: {note}", value_text.trim(), sh.unit);
                        }
                    }
                    sh.check(&op).and_then(|()| {
                        history
                            .record(def, rom, Some(e), &what, &time, |rom| {
                                def.edit_cells(rom, e, b, &op)?;
                                guard::soft_check(def, rom, e, guard, b)
                            })
                            .map(|_| String::new())
                            .map_err(|x| sh.refused(&op, d, &x.to_string()))
                    })
                }
                _ => Ok(String::new()),
            },
            MapEdit::Axis(side, index, text) => match e {
                Some(e) => edit::axis_edit(def, rom, history, e, side, index, &text, &time, us).inspect(|_| {
                    // the box follows the breakpoint as stored
                    // the edit moved the history's revision: this choice stays, for the new one
                    look.axis_key.1 = history.revision();
                    if let Some(t) = edit::axis_text(def, rom, e, side, index, us) {
                        look.axis_text = t.clone();
                        look.axis_filled = t;
                    }
                }),
                None => Ok(String::new()),
            },
            MapEdit::Flag(on) => match e.map(|e| (e, &e.kind)) {
                Some((e, Kind::Flag(f))) => kept(history.record(
                    def,
                    rom,
                    Some(e),
                    if on { "on" } else { "off" },
                    &time,
                    |rom| def.set_flag(rom, f, on),
                )),
                _ => Ok(String::new()),
            },
            MapEdit::Copy => match (e.map(|e| &e.kind), block) {
                (Some(Kind::Table(t)), Some(b)) => def
                    .tsv(rom, t, b)
                    .map(|text| {
                        ctx.copy_text(text);
                        // the text is always in the definition's own units (ICA-142), whatever is shown
                        let own = if Shown::new(&t.z.units, us).converts() {
                            format!(", in the definition's own units ({})", t.z.units)
                        } else {
                            String::new()
                        };
                        format!(
                            "Copied {} cell(s) with their axes, as tab-separated text{own}",
                            b.rows() * b.cols()
                        )
                    })
                    .map_err(|x| x.to_string()),
                _ => Ok(String::new()),
            },
            MapEdit::Paste(text) => match e.map(|e| (e, &e.kind)) {
                Some((e, Kind::Table(t))) => def
                    .from_tsv(rom, t, &text)
                    .and_then(|(b, v)| {
                        let kept = history.record(def, rom, Some(e), "paste", &time, |rom| {
                            def.edit_cells(rom, e, b, &icarus_core::block::Op::Values(v))?;
                            guard::soft_check(def, rom, e, guard, b)
                        })?;
                        *cell = Some((b.top, b.left));
                        *sel_end = Some((b.bottom, b.right));
                        let cells = b.rows() * b.cols();
                        let changed = history
                            .entries()
                            .last()
                            .filter(|_| kept)
                            .map_or(0, |x| x.cells.len());
                        Ok(format!(
                            "Pasted {cells} cell(s) where their axes say: {changed} changed, {} already held the \
                             value pasted (as near as the cell stores it)",
                            cells - changed
                        ))
                    })
                    .map_err(|x| format!("Not pasted: {x}")),
                _ => Ok(String::new()),
            },
            MapEdit::CopyMap(plan, what) => match e {
                Some(e) => history
                    .record(def, rom, Some(e), &what, &time, |rom| {
                        def.copy_map(rom, e, &plan)?;
                        guard::soft_check(def, rom, e, guard, plan.block)
                    })
                    .map(|_| format!("\"{}\" {what}: {}", e.title, plan.summary()))
                    .map_err(|x| format!("Not copied: {x}")),
                None => Ok(String::new()),
            },
            MapEdit::MapToStock => match e.and_then(data_of).and_then(|d| def.span(d)) {
                Some(r) => kept(history.record(def, rom, e, "back to stock", &time, |rom| {
                    rom.revert_range(r);
                    Ok(())
                })),
                None => Ok(String::new()),
            },
            MapEdit::AllToStock => {
                kept(
                    history.record(def, rom, None, "back to stock", &time, |rom| {
                        rom.revert();
                        Ok(())
                    }),
                )
            }
            MapEdit::Undo => history
                .undo(rom)
                .map(|x| put_back_text(def, "Undone", x, us))
                .map_err(|x| x.to_string()),
            MapEdit::Redo => history
                .redo(rom)
                .map(|x| put_back_text(def, "Redone", x, us))
                .map_err(|x| x.to_string()),
            MapEdit::Revert(k) => history
                .revert(rom, k, &time)
                .map(|x| put_back_text(def, "Done", x, us))
                .map_err(|x| x.to_string()),
        };
        *save_note = result.unwrap_or_else(|x| x);
        // the value shown in the box follows the cell, in display units
        if let (Some((r, c)), Some(d)) = (*cell, e.and_then(data_of)) {
            if let Some(n) = def
                .values(rom, d)
                .ok()
                .and_then(|v| v.get(r).and_then(|row| row.get(c)).copied())
            {
                let sh = Shown::new(&d.units, us);
                show_value(
                    value_text,
                    value_exact,
                    sh.to_shown(n),
                    sh.decimals(d.decimals),
                );
            }
        }
    }
}

/// The action log's line for a save of edits that touch emissions-classified tables (ICA-135); what to add to the
/// message said, empty when the edits touch none.
fn log_emissions(edited: &Edited, saved_as: &str) -> String {
    if edited.emissions.is_empty() {
        return String::new();
    }
    icarus_obd::audit::log(&icarus_core::emissions::log_line(
        &edited.emissions_titles,
        edited.emissions.iter().map(|r| r.len()).sum(),
        saved_as,
    ));
    "\nThe edits touch emissions-classified tables: logged".into()
}

/// The numbers an element stores in cells: a table's values or a single value; None for a switch.
fn data_of(e: &Element) -> Option<&icarus_core::def::Data> {
    match &e.kind {
        Kind::Table(icarus_core::def::Table { z: d, .. }) | Kind::Constant(d) => Some(d),
        Kind::Flag(_) => None,
    }
}

/// An entry of the edit history in a line: the element, what was done, and the cells with their values before and
/// after (the first few). The cells are kept in the definition's units; with values shown in others (ICA-142, `us`)
/// each is given in both: "158 °F (70 °C) -> 160 °F (71 °C)".
fn entry_text(def: &Definition, en: &Entry, us: bool) -> String {
    let d = def
        .elements
        .iter()
        .find(|e| e.title == en.element)
        .and_then(data_of);
    let decimals = d.map_or(2, |d| d.decimals);
    let sh = Shown::new(d.map_or("", |d| d.units.as_str()), us);
    let mut s = format!("{}: {}", en.element, en.what);
    match en.cells.len() {
        0 => s += &format!(" ({} byte(s))", en.bytes()),
        n => {
            let shown: Vec<String> = en
                .cells
                .iter()
                .take(3)
                .map(|c| {
                    if sh.converts() {
                        format!(
                            "{} -> {}",
                            sh.both(c.old, decimals),
                            sh.both(c.new, decimals)
                        )
                    } else {
                        format!(
                            "{} -> {}",
                            fmt_num(c.old, decimals),
                            fmt_num(c.new, decimals)
                        )
                    }
                })
                .collect();
            s += &format!(
                ", {n} cell(s): {}{}",
                shown.join(", "),
                if n > 3 { ", ..." } else { "" }
            );
        }
    }
    s
}

/// What an undo, redo or take-back did (`said`, then the entry), and a note for each element its bytes touch that an
/// edit would be refused for now: they are put back byte for byte, as a version is applied, and an entry of no one
/// element (a version taken as the edits, every byte back to stock) can change such an element.
pub(crate) fn put_back_text(def: &Definition, said: &str, en: &Entry, us: bool) -> String {
    let notes: String = def
        .unchecked_notes(&en.ranges())
        .iter()
        .map(|l| format!("\nNote: {l}"))
        .collect();
    format!("{said}: {}{notes}", entry_text(def, en, us))
}

/// The edit history under the edits row: Undo and Redo, and each edit (oldest first) with its time and a button to
/// take it back alone.
fn history_rows(
    ui: &mut egui::Ui,
    def: &Definition,
    history: &History,
    edit: &mut Option<MapEdit>,
    us: bool,
) {
    if history.entries().is_empty() && history.next_redo().is_none() {
        return;
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new("Edit history (this session)").strong());
        if ui
            .add_enabled(!history.entries().is_empty(), egui::Button::new("Undo"))
            .on_hover_text("Ctrl+Z: the last edit taken back")
            .clicked()
        {
            *edit = Some(MapEdit::Undo);
        }
        if ui
            .add_enabled(history.next_redo().is_some(), egui::Button::new("Redo"))
            .on_hover_text("Ctrl+Shift+Z: the edit undone made again")
            .clicked()
        {
            *edit = Some(MapEdit::Redo);
        }
    });
    egui::ScrollArea::vertical()
        .id_salt("history")
        .max_height(110.0)
        .stick_to_bottom(true)
        .show(ui, |ui| {
            for (k, en) in history.entries().iter().enumerate() {
                ui.horizontal(|ui| {
                    let time = en.time.rsplit(' ').next().unwrap_or("");
                    ui.label(RichText::new(format!("#{} {time}", k + 1)).small().weak());
                    ui.label(RichText::new(entry_text(def, en, us)).small());
                    if ui
                        .small_button(format!("Revert #{}", k + 1))
                        .on_hover_text(
                            "Take this edit back alone, the later ones kept: refused when a later edit changed \
                             the same bytes",
                        )
                        .clicked()
                    {
                        *edit = Some(MapEdit::Revert(k));
                    }
                });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ICA-235: choosing another map drops the cells chosen in the one before (ICA-137: the rectangle too) and the
    /// value typed for them; choosing the same map again keeps them.
    #[test]
    fn another_map_drops_the_chosen_cell_and_typed_value() {
        let mut m = Maps::empty();
        let choose = |m: &mut Maps, i| {
            choose_map(
                &mut m.selected,
                &mut m.cell,
                &mut m.sel_end,
                &mut m.value_text,
                &mut m.value_exact,
                i,
            )
        };
        choose(&mut m, 0);
        m.cell = Some((1, 1));
        m.sel_end = Some((0, 0));
        m.value_text = "21.0".into();
        choose(&mut m, 0);
        assert_eq!(
            (m.selected, m.cell, m.sel_end, m.value_text.as_str()),
            (Some(0), Some((1, 1)), Some((0, 0)), "21.0")
        );
        choose(&mut m, 1);
        assert_eq!(
            (m.selected, m.cell, m.sel_end, m.value_text.as_str()),
            (Some(1), None, None, "")
        );
    }
}
