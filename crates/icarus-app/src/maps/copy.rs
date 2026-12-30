//! Copying the map shown from another image on the Maps page (ICA-280): the other image (another tune, a version, or
//! another version of the computer with a definition of its own), the map in it, and theirs, mine, the result and the
//! difference side by side before anything is written. What is asked for is one edit in the history (`MapEdit::CopyMap`).

use super::edit::MapEdit;
use eframe::egui::{self, RichText};
use icarus_core::block::Block;
use icarus_core::copymap::{Copied, From, How, Plan};
use icarus_core::def::{fmt_num, Axis, Definition, Element, Kind, Side, Table};
use icarus_core::mapunits::{self, Shown};
use icarus_core::rom::Rom;
use yggdrasil_ui::theme;

/// The most maps listed under the search box.
const LISTED: usize = 8;

/// Which numbers the preview shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum See {
    Theirs,
    Mine,
    #[default]
    Result,
    Difference,
}

/// The other image as read, with its own definition when one was named.
struct Other {
    def: Option<Definition>,
    rom: Rom,
}

/// What a worked-out copy depends on: the edits made, my map, theirs, the cells, and whether the axes come too.
type Key = (u64, usize, usize, Option<Block>, bool);

/// The panel's state.
#[derive(Default)]
pub(crate) struct CopyFrom {
    pub(crate) image: String,
    pub(crate) def_path: String,
    other: Option<Other>,
    note: String,
    search: String,
    /// The map of theirs chosen, and my map it was chosen for: another map of mine starts with its namesake.
    picked: Option<(usize, usize)>,
    axes: bool,
    only_chosen: bool,
    see: See,
    plan: Option<(Key, Result<Plan, String>)>,
}

impl CopyFrom {
    /// For an image just opened: `image` (the one compared, if any) offered, nothing read.
    pub(crate) fn offering(image: &str) -> CopyFrom {
        CopyFrom {
            image: image.to_string(),
            ..Default::default()
        }
    }

    fn read(&mut self, rom: &Rom) {
        self.plan = None;
        self.picked = None;
        self.other = None;
        self.note = match read_other(self.image.trim(), self.def_path.trim(), rom) {
            Ok(o) => {
                self.other = Some(o);
                String::new()
            }
            Err(e) => e,
        };
    }
}

/// Reads the other image as the page's own files are read: never a backup's secret part, a regular file of bounded size.
fn read_other(image: &str, def: &str, rom: &Rom) -> Result<Other, String> {
    if image.is_empty() {
        return Err("Name the image to copy from.".into());
    }
    let path = std::path::Path::new(image);
    icarus_obd::backup::refuse_secret(path)?;
    let def = if def.is_empty() {
        None
    } else {
        let p = icarus_core::def::load(std::path::Path::new(def))
            .map_err(|e| format!("its definition: {e}"))?;
        Some(p.definition)
    };
    let bytes = if icarus_core::version::is_version_file(path) {
        icarus_core::version::load(path)?.apply(rom.original())?
    } else {
        icarus_core::identity::read(path).map_err(|e| format!("the other image: {e}"))?
    };
    Ok(Other {
        def,
        rom: Rom::new(bytes),
    })
}

/// The panel under a table's edit row, closed until it is opened. `chosen`: the cells chosen on my map.
#[allow(clippy::too_many_arguments)]
pub(crate) fn panel(
    ui: &mut egui::Ui,
    pal: &theme::Palette,
    def: &Definition,
    rom: &Rom,
    (index, e): (usize, &Element),
    chosen: Option<Block>,
    revision: u64,
    s: &mut CopyFrom,
    edit: &mut Option<MapEdit>,
    us: bool,
) {
    let Kind::Table(t) = &e.kind else { return };
    egui::CollapsingHeader::new(RichText::new("Copy this map from another image").small())
        .id_salt("copy map")
        .show(ui, |ui| {
            files(ui, rom, s);
            let CopyFrom {
                other,
                search,
                picked,
                axes,
                only_chosen,
                see,
                plan,
                ..
            } = s;
            let Some(other) = other else { return };
            let their_def = other.def.as_ref().unwrap_or(def);
            if picked.is_none_or(|(mine, _)| mine != index) {
                *picked = their_def
                    .elements
                    .iter()
                    .position(|x| x.title == e.title && matches!(x.kind, Kind::Table(_)))
                    .map(|theirs| (index, theirs));
            }
            pick(ui, their_def, search, index, picked);
            let Some((_, theirs)) = *picked else {
                ui.label("The other image has no map of this name: search for it above.");
                return;
            };
            ui.horizontal_wrapped(|ui| {
                ui.radio_value(axes, false, "At my breakpoints")
                    .on_hover_text("where theirs differ, their map is read at my breakpoints");
                ui.radio_value(axes, true, "With its axes").on_hover_text(
                    "their breakpoints are written over mine, for every table that reads them",
                );
                ui.add_enabled(
                    chosen.is_some() && !*axes,
                    egui::Checkbox::new(only_chosen, "Only the chosen cells"),
                );
            });
            let block = chosen.filter(|_| *only_chosen && !*axes);
            let key: Key = (revision, index, theirs, block, *axes);
            if plan.as_ref().is_none_or(|(k, _)| *k != key) {
                let from = From {
                    def: their_def,
                    rom: &other.rom,
                    element: &their_def.elements[theirs],
                };
                let worked = def
                    .copy_plan(rom, e, from, block, *axes)
                    .map_err(|x| x.to_string());
                *plan = Some((key, worked));
            }
            match &plan.as_ref().expect("worked out above").1 {
                Err(why) => {
                    ui.label(RichText::new(format!("Cannot be copied: {why}")).color(pal.amber));
                }
                Ok(p) => {
                    let marked = p.held() + p.limited() > 0 || !p.sharers.is_empty();
                    let said = RichText::new(p.summary());
                    ui.label(if marked { said.color(pal.amber) } else { said });
                    ui.horizontal(|ui| {
                        for (what, name) in [
                            (See::Theirs, "Theirs"),
                            (See::Mine, "Mine"),
                            (See::Result, "Result"),
                            (See::Difference, "Difference"),
                        ] {
                            ui.selectable_value(see, what, name);
                        }
                        let writes = p.changed() > 0 || !p.axes.is_empty();
                        if ui
                            .add_enabled(writes, egui::Button::new("Copy it here"))
                            .on_hover_text("one edit: Undo takes it back")
                            .clicked()
                        {
                            let how = match p.how {
                                How::AsIs => "",
                                How::AtMine => ", read at my breakpoints",
                                How::WithAxes => ", with its axes",
                            };
                            let what = format!(
                                "copied from \"{}\"{how}",
                                their_def.elements[theirs].title
                            );
                            *edit = Some(MapEdit::CopyMap(Box::new(p.clone()), what));
                        }
                    });
                    preview(ui, pal, def, rom, t, p, *see, us);
                }
            }
        });
}

/// The other image and, when it needs one, its definition.
fn files(ui: &mut egui::Ui, rom: &Rom, s: &mut CopyFrom) {
    egui::Grid::new("copy files").num_columns(2).show(ui, |ui| {
        for (name, hint, text) in [
            (
                "From image",
                "another .bin, or a .version.toml of this one",
                &mut s.image,
            ),
            (
                "Its definition",
                "blank: the one open here",
                &mut s.def_path,
            ),
        ] {
            let l = ui.label(name);
            ui.add(
                egui::TextEdit::singleline(text)
                    .hint_text(hint)
                    .desired_width(460.0),
            )
            .labelled_by(l.id);
            ui.end_row();
        }
    });
    ui.horizontal(|ui| {
        if ui.button("Read it").clicked() {
            s.read(rom);
        }
        if !s.note.is_empty() {
            ui.label(&s.note);
        }
    });
}

/// The map of theirs: its name, and a search for another.
fn pick(
    ui: &mut egui::Ui,
    their_def: &Definition,
    search: &mut String,
    index: usize,
    picked: &mut Option<(usize, usize)>,
) {
    ui.horizontal(|ui| {
        if let Some((_, i)) = picked {
            ui.label(format!("Their map: {}", their_def.elements[*i].title));
        }
        ui.add(
            egui::TextEdit::singleline(search)
                .hint_text("another of their maps")
                .desired_width(220.0),
        )
        .accessible_name("Search their maps");
    });
    let wanted = search.trim().to_lowercase();
    if wanted.is_empty() {
        return;
    }
    let mut found = their_def.elements.iter().enumerate().filter(|(_, x)| {
        matches!(x.kind, Kind::Table(_)) && x.title.to_lowercase().contains(&wanted)
    });
    let mut chosen = None;
    for (i, x) in found.by_ref().take(LISTED) {
        if ui.selectable_label(false, &x.title).clicked() {
            chosen = Some(i);
        }
    }
    let more = found.count();
    if more > 0 {
        ui.label(RichText::new(format!("and {more} more: type more of the name")).weak());
    }
    if let Some(i) = chosen {
        *picked = Some((index, i));
        search.clear();
    }
}

/// One cell as `see` shows it.
fn cell_text(c: &Copied, see: See, sh: &Shown, decimals: u8) -> String {
    let show = |v: f64| fmt_num(sh.to_shown(v), sh.decimals(decimals));
    match see {
        See::Theirs => show(c.theirs),
        See::Mine => show(c.mine),
        See::Result if c.limited => format!("{} (theirs {})", show(c.result), show(c.theirs)),
        See::Result => show(c.result),
        See::Difference => {
            mapunits::signed(sh.to_shown_delta(c.result - c.mine), sh.decimals(decimals))
        }
    }
}

/// The copy's cells on the breakpoints they will have. Amber: past the end of their axes, or held at my table's limit.
#[allow(clippy::too_many_arguments)]
fn preview(
    ui: &mut egui::Ui,
    pal: &theme::Palette,
    def: &Definition,
    rom: &Rom,
    t: &Table,
    p: &Plan,
    see: See,
    us: bool,
) {
    let sh = Shown::new(&t.z.units, us);
    let edges = mapunits::table(def, rom, t, us).ok();
    let label = |side: Side, axis: &Axis, i: usize| -> String {
        if let Some(a) = p.axes.iter().find(|a| a.side == side) {
            let ash = Shown::new(def.axis_units(axis), us);
            let decimals = Definition::stored_axis(t, side).map_or(0, |d| d.decimals);
            return fmt_num(ash.to_shown(a.result[i]), ash.decimals(decimals));
        }
        edges
            .as_ref()
            .and_then(|v| {
                if side == Side::X {
                    v.x.get(i)
                } else {
                    v.y.get(i)
                }
            })
            .cloned()
            .unwrap_or_default()
    };
    egui::ScrollArea::both()
        .id_salt("copy preview")
        .max_height(260.0)
        .show(ui, |ui| {
            egui::Grid::new("copy cells").striped(true).show(ui, |ui| {
                ui.label(RichText::new(&sh.unit).weak());
                for c in p.block.left..=p.block.right {
                    ui.label(RichText::new(label(Side::X, &t.x, c)).weak());
                }
                ui.end_row();
                for (r, row) in p.cells.iter().enumerate() {
                    ui.label(RichText::new(label(Side::Y, &t.y, p.block.top + r)).weak());
                    for c in row {
                        let text = RichText::new(cell_text(c, see, &sh, t.z.decimals));
                        if c.held || c.limited {
                            ui.label(text.color(pal.amber)).on_hover_text(
                                match (c.held, c.limited) {
                                    (_, false) => "outside their range: the value at its edge",
                                    (false, _) => "past what this table takes: held at its limit",
                                    _ => "outside their range, and past what this table takes",
                                },
                            );
                        } else {
                            ui.label(text);
                        }
                    }
                    ui.end_row();
                }
            });
        });
}
