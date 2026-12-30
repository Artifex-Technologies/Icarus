//! The Maps page's guard rails (ICA-135, ICA-140): what the page knows about an image's emissions-classified bytes, the
//! definition's sidecar (soft limits, sub-levels, live link, help), whether I verified the definition by its hash, and
//! the Review screen that stands before a save for a module.

use super::{Edited, Maps};
use eframe::egui::{self, RichText};
use icarus_core::def::{Definition, Element};
use icarus_core::emissions;
use icarus_core::review::{self, Review};
use icarus_core::rom::Rom;
use icarus_core::sidecar::{self, MapNote, Sublevel};
use yggdrasil_ui::theme::Palette;

/// What the page holds for the files open.
#[derive(Default)]
pub(crate) struct GuardState {
    /// The SHA-256 of the image as read: what the emissions classification is held by.
    pub(crate) image_sha: String,
    /// The SHA-256 of the definition file's bytes (None with no definition named).
    pub(crate) def_sha: Option<String>,
    /// The definition's sidecar, when it read and only narrows.
    pub(crate) sidecar: Option<sidecar::File>,
    /// What was wrong with the sidecar, said on the page.
    pub(crate) sidecar_note: Option<String>,
    /// I verified this definition by its hash.
    pub(crate) verified: bool,
    pub(crate) config: Option<std::path::PathBuf>,
    /// The reason typed for crossing a soft limit.
    pub(crate) reason: String,
    /// Soft limits crossed, with their reasons, since the files were opened: kept in the version file.
    pub(crate) crossings: Vec<String>,
    /// The edit history's revision at which the Review was shown.
    pub(crate) reviewed: Option<u64>,
    pub(crate) review_open: bool,
    pub(crate) review_note: String,
    /// The Review last built, for the history revision and verified mark it was built at (not rebuilt every frame).
    pub(crate) review_cache: Option<(u64, bool, std::sync::Arc<Review>)>,
    /// The reason each map's soft-limit crossing was typed with, by title.
    pub(crate) reasons: std::collections::HashMap<String, String>,
}

impl GuardState {
    /// The sidecar's note about `e`.
    pub(crate) fn note_of(&self, e: &Element) -> Option<&MapNote> {
        self.sidecar.as_ref()?.map_note(e.id, &e.title)
    }

    /// The crossings of the sidecar's bands worked out again from the image as it is (after any edit, undo or redo,
    /// whichever way the bytes changed): a crossing whose bytes were put back is dropped, and one made outside the cell
    /// box says that no reason was typed for it.
    pub(crate) fn refresh_crossings(&mut self, def: &Definition, rom: &Rom) {
        let Some(file) = &self.sidecar else {
            self.crossings.clear();
            self.reasons.clear();
            return;
        };
        let original = Rom::new(rom.original().to_vec());
        let mut now: Vec<String> = Vec::new();
        let mut titles: Vec<String> = Vec::new();
        for e in &def.elements {
            let Some(n) = file.map_note(e.id, &e.title) else {
                continue;
            };
            if let Some(what) = icarus_core::guard::crossing_now(def, rom, &original, e, n) {
                let line = match self.reasons.get(&e.title) {
                    Some(r) => format!("{what}; reason: {r}"),
                    None => format!("{what}; no reason typed"),
                };
                if !now.contains(&line) {
                    now.push(line);
                }
                titles.push(e.title.clone());
            }
        }
        self.reasons.retain(|t, _| titles.contains(t));
        self.crossings = now;
    }

    /// A save for a module (checksums known) needs the Review shown at the revision being saved.
    pub(crate) fn review_missing(&self, revision: u64, checksums_known: bool) -> bool {
        checksums_known && self.reviewed != Some(revision)
    }
}

/// No recipe is verified for any map yet (recipes are built later), so no map is Guided by its base.
pub(crate) fn guided_ok(_: &Element) -> bool {
    false
}

impl Maps {
    /// Works out the guard state of the files just opened: the image's hash, the emissions classification, the sidecar
    /// (refused whole when it widens a band or lowers a level) and whether the definition is verified.
    pub(crate) fn load_guard(&mut self) {
        let mut g = GuardState {
            config: super::find::config_dir(),
            ..GuardState::default()
        };
        if let (Some(def), Some(rom)) = (&self.def, &self.rom) {
            g.image_sha = icarus_core::moddata::sha256_hex(rom.original());
            emissions::register_in(g.config.as_deref(), &g.image_sha, def);
            let path = std::path::Path::new(self.def_path.trim());
            if !self.def_path.trim().is_empty() {
                if let Ok(bytes) = std::fs::read(path) {
                    let sha = icarus_core::moddata::sha256_hex(&bytes);
                    g.verified = g
                        .config
                        .as_deref()
                        .is_some_and(|c| icarus_core::guard::is_verified(c, &sha));
                    g.def_sha = Some(sha);
                }
                if let Some(config) = &g.config {
                    match sidecar::load(path, config, sidecar::Kind::Sidecar) {
                        Ok(l) => {
                            if let Some((f, _)) = l.file {
                                match icarus_core::guard::check_sidecar(def, &f, guided_ok) {
                                    Ok(()) => g.sidecar = Some(f),
                                    Err(why) => {
                                        g.sidecar_note = Some(format!(
                                            "the sidecar's map notes are refused (a sidecar only narrows): {why}"
                                        ))
                                    }
                                }
                            }
                        }
                        Err(e) => g.sidecar_note = Some(format!("sidecar not read: {e}")),
                    }
                }
            }
        }
        self.guard = g;
    }

    /// The emissions-classified ranges the edits touch, and the titles of the maps that read them.
    pub(crate) fn emissions_in(
        &self,
        changes: &[std::ops::Range<usize>],
    ) -> (Vec<std::ops::Range<usize>>, Vec<String>) {
        let touched = emissions::touched(&self.guard.image_sha, changes);
        let titles = self
            .def
            .as_ref()
            .map(|d| emissions::titles_in(d, &touched))
            .unwrap_or_default();
        (touched, titles)
    }
}

/// The Review of the edits as the page would show them.
pub(crate) fn build_review(def: &Definition, rom: &Rom, g: &GuardState) -> Review {
    let held = emissions::held(&g.image_sha);
    review::build(def, rom, &held, g.verified)
}

/// `build_review`, kept for the history `revision` and the verified mark: the page asks every frame, the Review is
/// worked out once per change.
pub(crate) fn cached_review(
    def: &Definition,
    rom: &Rom,
    g: &mut GuardState,
    revision: u64,
) -> std::sync::Arc<Review> {
    let fresh = matches!(&g.review_cache, Some((r, v, _)) if *r == revision && *v == g.verified);
    if !fresh {
        let r = build_review(def, rom, g);
        g.review_cache = Some((revision, g.verified, std::sync::Arc::new(r)));
    }
    g.review_cache.as_ref().expect("just built").2.clone()
}

/// After an edit of the cells of `b` in `e`: refuses (the history puts the bytes back) when a cell crossed the map's
/// sidecar band and no reason is typed; with one, keeps the crossing and its reason for the version file. The reason is
/// used up by the edit it covered: the next crossing needs its own. (Edits by other ways are found by
/// `refresh_crossings`.)
pub(crate) fn soft_check(
    def: &Definition,
    rom: &Rom,
    e: &Element,
    g: &mut GuardState,
    b: icarus_core::block::Block,
) -> Result<(), icarus_core::def::DefError> {
    let cells: Vec<(usize, usize)> = (b.top..=b.bottom)
        .flat_map(|r| (b.left..=b.right).map(move |c| (r, c)))
        .collect();
    match icarus_core::guard::check_soft(def, rom, e, g.note_of(e), &cells, &g.reason) {
        Ok(Some(said)) => {
            g.reasons.insert(
                e.title.clone(),
                std::mem::take(&mut g.reason).trim().to_string(),
            );
            if !g.crossings.contains(&said) {
                g.crossings.push(said);
            }
            Ok(())
        }
        Ok(None) => Ok(()),
        Err(why) => Err(icarus_core::def::DefError::Bad(why)),
    }
}

/// The note a version file keeps: what was typed, the soft limits crossed with their reasons, and the Review's lines
/// are kept apart (`Version::review`).
pub(crate) fn version_note(typed: &str, g: &GuardState) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !typed.trim().is_empty() {
        parts.push(typed.trim().to_string());
    }
    if !g.review_note.trim().is_empty() {
        parts.push(format!("Review: {}", g.review_note.trim()));
    }
    parts.extend(
        g.crossings
            .iter()
            .map(|c| format!("Soft limit crossed: {c}")),
    );
    parts.join(" | ")
}

/// Help for the chosen map from the sidecar: what it does, what raising or lowering does, the usual range, its band, its
/// live value and its level; and the plain-words warning when it is emissions-classified.
pub(crate) fn help_ui(
    ui: &mut egui::Ui,
    pal: &Palette,
    g: &GuardState,
    def: &Definition,
    e: &Element,
) {
    let level = icarus_core::guard::level_of(e, g.sidecar.as_ref(), guided_ok);
    let em = emissions::touched(&g.image_sha, &def.element_spans(e));
    if !em.is_empty() {
        ui.label(
            RichText::new(
                "Classified as emissions equipment or monitoring: an edit here is warned about and logged.",
            )
            .small()
            .color(pal.amber),
        );
    }
    let note = g.note_of(e);
    if note.is_none() && level == Sublevel::Expert && !g.verified {
        return;
    }
    egui::CollapsingHeader::new(
        RichText::new(format!("About this map (level: {})", level.word())).small(),
    )
    .id_salt(("about", e.id, e.title.as_str()))
    .show(ui, |ui| {
        if let Some(n) = note {
            for (label, v) in [
                ("What it does", &n.does),
                ("Raising it", &n.raise),
                ("Lowering it", &n.lower),
                ("Usual range", &n.usual),
            ] {
                if let Some(v) = v {
                    ui.label(RichText::new(format!("{label}: {v}")).small());
                }
            }
            if n.soft_min.is_some() || n.soft_max.is_some() {
                ui.label(
                    RichText::new(format!(
                        "Warning band: {} to {} (crossing it needs a reason)",
                        n.soft_min.map_or("-".into(), |m| m.to_string()),
                        n.soft_max.map_or("-".into(), |m| m.to_string())
                    ))
                    .small(),
                );
            }
            if let Some(l) = &n.live {
                ui.label(RichText::new(format!("Live value that traces it: {l}")).small());
            }
        }
        if !g.verified {
            ui.label(
                RichText::new("The definition's limits are not verified (see Review).")
                    .small()
                    .weak(),
            );
        }
    });
}

/// The Review screen: every changed map old to new with the percent, what to know, and a note that is kept in the
/// version file. Shown means visited: it marks the Review as seen at `revision`.
pub(crate) fn review_ui(
    ui: &mut egui::Ui,
    pal: &Palette,
    def: &Definition,
    rom: &Rom,
    edited: &Edited,
    g: &mut GuardState,
    revision: u64,
) {
    let shown = egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.label(RichText::new("Review before saving").strong());
        if edited.changes.is_empty() {
            ui.label("No edits to review.");
            return;
        }
        let r = cached_review(def, rom, g, revision);
        if !edited.emissions_titles.is_empty() {
            ui.label(RichText::new(emissions::warning(&edited.emissions_titles)).color(pal.amber));
        }
        if r.unverified {
            ui.label(
                RichText::new(
                    "This definition is not verified by hash: its minimums and maximums are only the file's claim. \
                     No Task uses it.",
                )
                .color(pal.amber),
            );
            if let (Some(sha), Some(config)) = (g.def_sha.clone(), g.config.clone()) {
                if ui
                    .button("I verified this definition")
                    .on_hover_text("Kept in the config folder by the definition's SHA-256, not in any file that travels with it")
                    .clicked()
                {
                    match icarus_core::guard::verify(&config, &sha) {
                        Ok(()) => g.verified = true,
                        Err(e) => {
                            ui.label(e);
                        }
                    }
                }
            }
        }
        for c in &g.crossings {
            ui.label(RichText::new(format!("Soft limit crossed: {c}")).small().color(pal.amber));
        }
        ui.label(format!(
            "{} map(s) changed, {} place(s) in the image",
            r.maps.len(),
            r.places
        ));
        for m in &r.maps {
            let head = if m.emissions {
                format!("{} [emissions equipment or monitoring]", m.line())
            } else {
                m.line()
            };
            egui::CollapsingHeader::new(head)
                .id_salt(("review", m.title.as_str()))
                .show(ui, |ui| {
                    // (those that stick out first, so the limit below never hides one)
                    let (odd, rest): (Vec<_>, Vec<_>) = m.cells.iter().partition(|c| c.odd);
                    for c in odd.into_iter().chain(rest).take(64) {
                        let pct = c.percent.map_or(String::new(), |p| format!(" ({p:+.1}%)"));
                        let (note, color) = if c.odd {
                            ("; sticks out from the cells around it", pal.amber)
                        } else {
                            ("", pal.text)
                        };
                        ui.label(
                            RichText::new(format!(
                                "{}: {} to {} {}{pct}{note}",
                                c.place(),
                                icarus_core::def::fmt_num(c.old, m.decimals),
                                icarus_core::def::fmt_num(c.new, m.decimals),
                                m.units
                            ))
                            .color(color)
                            .small(),
                        );
                    }
                    if m.cells.len() > 64 {
                        ui.label(RichText::new(format!("and {} more cell(s)", m.cells.len() - 64)).small());
                    }
                });
        }
        if r.outside_bytes > 0 {
            ui.label(format!(
                "{} changed byte(s) are in no map of the definition",
                r.outside_bytes
            ));
        }
        ui.horizontal(|ui| {
            let name = ui.label("Note for the version file");
            ui.add(egui::TextEdit::singleline(&mut g.review_note).desired_width(360.0))
                .labelled_by(name.id);
        });
    });
    // visited means on screen: a Review scrolled out of view does not count
    if ui.is_rect_visible(shown.response.rect) {
        g.reviewed = Some(revision);
    }
}
