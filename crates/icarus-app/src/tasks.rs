//! The Tasks home (ICA-144), at the Tuning level: the common jobs as tasks, each in plain words. The definition-free
//! tasks work today; the definition tasks appear only when a recipe whose SHA-256 I verified matches the ECU
//! (`icarus_core::tasks`); a task that would write stays grayed with each missing condition said. The page itself
//! sends nothing: it hands back the task that was pressed and the window decides what that does.

use crate::card;
use eframe::egui::{self, RichText};
use icarus_core::def::Definition;
use icarus_core::tasks::{self, State, TaskKind};
use std::ops::Range;
use std::path::{Path, PathBuf};
use yggdrasil_ui::theme;

/// What the wizards work on: the definition and the image open on the Maps page, as they were when the recipe was looked for.
#[derive(Clone)]
pub struct Inputs {
    pub def: Definition,
    pub def_path: PathBuf,
    pub image: PathBuf,
    /// The image as it was read (a wizard starts from it, never from edits in progress).
    pub original: Vec<u8>,
    /// The emissions-classified ranges held for the image (`emissions::held`): a task refuses a table that reads them.
    pub held: Vec<Range<usize>>,
}

#[derive(Default)]
pub struct TasksPage {
    /// The verified recipe for the connected ECU, when there is one (none: no definition task is offered).
    pub recipe: Option<tasks::Recipe>,
    /// Why there is none, in words (shown with the grayed wizards).
    pub recipe_note: String,
    /// The files the recipe was looked for beside, and the wizards work on.
    pub inputs: Option<Inputs>,
    /// The rev limiter's title, value and units in the image, kept when the recipe is looked for.
    rev_now: Option<(String, f64, String)>,
    /// What the recipe was last looked for with (paths, the ECU's IDs): looked for again only when it changes.
    pub key: Option<String>,
    /// The task whose read is under way.
    pub running: Option<TaskKind>,
    /// What the last task said, in lines.
    pub said: Option<(TaskKind, Vec<String>)>,
    /// The rev-limiter wizard: open, the rpm typed, the version's name, and what it last said (Ok: kept; Err: refused).
    pub wizard_open: bool,
    pub rev_text: String,
    pub version_name: String,
    pub wizard_said: Option<Result<String, String>>,
}

/// The recipe file for the definition at `def_path`: `<definition file name>.taskrecipe.toml`, beside it.
pub fn recipe_path(def_path: &Path) -> PathBuf {
    let mut name = def_path.file_name().unwrap_or_default().to_os_string();
    name.push(".taskrecipe.toml");
    def_path.with_file_name(name)
}

/// The verified recipe for the definition in `inputs` and the ECU whose calibration IDs are `ecu_ids`, or why there is
/// none, in words. Verified means the definition's SHA-256 and the recipe's own are marked in the config folder `config`
/// (`guard::verify`), which `Recipe::check` requires; nothing here writes.
pub fn find_recipe(
    inputs: Option<&Inputs>,
    ecu_ids: &[String],
    config: Option<&Path>,
) -> Result<tasks::Recipe, String> {
    let i = inputs.ok_or(
        "no definition and image are open on the Maps page: open them there, then check again",
    )?;
    if ecu_ids.is_empty() {
        return Err("the connected ECU's calibration ID is not known: connect to your vehicle and let it be read".into());
    }
    let path = recipe_path(&i.def_path);
    let text = match std::fs::read(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!(
                "no recipe for this definition ({} beside it)",
                path.file_name().unwrap_or_default().to_string_lossy()
            ))
        }
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let def_bytes =
        std::fs::read(&i.def_path).map_err(|e| format!("{}: {e}", i.def_path.display()))?;
    let verified = |sha: &str| config.is_some_and(|c| icarus_core::guard::is_verified(c, sha));
    tasks::Recipe::check(&text, &def_bytes, &i.def, ecu_ids, &verified, &i.held)
}

impl TasksPage {
    /// Looks for the verified recipe again for these files and ECU IDs (`find_recipe`), unless they are what it was last
    /// looked for with (`force`: after a "Check again"). `key` says what they are. The wizards work on `inputs`.
    pub fn reload(
        &mut self,
        key: String,
        inputs: Option<Inputs>,
        ecu_ids: &[String],
        config: Option<&Path>,
    ) {
        if self.key.as_deref() == Some(key.as_str()) {
            return;
        }
        self.key = Some(key);
        match find_recipe(inputs.as_ref(), ecu_ids, config) {
            Ok(r) => {
                self.recipe = Some(r);
                self.recipe_note.clear();
            }
            Err(why) => {
                self.recipe = None;
                self.recipe_note = why;
                self.wizard_open = false;
            }
        }
        self.inputs = inputs;
        self.rev_now = self.rev_value();
    }

    /// The rev limiter as the image holds it now, in the element's units (None: not readable here). Worked out once, when
    /// the recipe is looked for (it reads the whole image once, not every frame).
    fn rev_value(&self) -> Option<(String, f64, String)> {
        let (r, i) = (self.recipe.as_ref()?, self.inputs.as_ref()?);
        let p = r.params(TaskKind::ChangeRevLimiter)?;
        let e = i.def.element(&p.table).ok()?;
        let icarus_core::def::Kind::Constant(d) = &e.kind else {
            return None;
        };
        let rom = icarus_core::rom::Rom::new(i.original.clone());
        let v = *i.def.values(&rom, d).ok()?.first()?.first()?;
        Some((e.title.clone(), v, d.units.clone()))
    }

    /// The wizard: the rev limit typed, kept within the recipe's band and the factory redline (`tasks::change_rev_limiter`),
    /// and the change kept as a new version of the image, never over a file and never sent to the vehicle.
    fn wizard_card(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        if !self.wizard_open || self.recipe.is_none() || self.inputs.is_none() {
            return;
        }
        let band = self
            .recipe
            .as_ref()
            .and_then(|r| r.params(TaskKind::ChangeRevLimiter))
            .map(|p| (p.min, p.max, p.redline))
            .unwrap_or_default();
        let now = self.rev_now.clone();
        let mut save = false;
        card(ui, pal, TaskKind::ChangeRevLimiter.title(), |ui| {
            if let Some((title, v, units)) = &now {
                ui.label(format!(
                    "\"{title}\" is {} {units} in your image.",
                    icarus_core::def::fmt_num(*v, 0)
                ));
            }
            let word =
                |n: Option<f64>| n.map_or("-".to_string(), |n| icarus_core::def::fmt_num(n, 0));
            ui.label(format!(
                "The recipe keeps it between {} and {} rpm, and the factory redline is {} rpm: above it only at the Expert level, never here.",
                word(band.0),
                word(band.1),
                word(band.2)
            ));
            ui.horizontal(|ui| {
                let rev_name = ui.label("New rev limit (rpm)");
                ui.add(egui::TextEdit::singleline(&mut self.rev_text).desired_width(90.0))
                    .labelled_by(rev_name.id);
                let ver_name = ui.label("Name of the version");
                ui.add(egui::TextEdit::singleline(&mut self.version_name).desired_width(160.0))
                    .labelled_by(ver_name.id);
            });
            if ui
                .button("Save as a version")
                .on_hover_text("Kept beside your image as a new version (stock stays as it is). Nothing is sent to the vehicle.")
                .clicked()
            {
                save = true;
            }
            match &self.wizard_said {
                Some(Ok(t)) => {
                    ui.label(t);
                }
                Some(Err(t)) => {
                    ui.colored_label(pal.amber, t);
                }
                None => {}
            }
        });
        if save {
            self.wizard_said = Some(self.run_rev_wizard());
        }
    }

    fn run_rev_wizard(&self) -> Result<String, String> {
        let (Some(recipe), Some(i)) = (&self.recipe, &self.inputs) else {
            return Err("no verified recipe".into());
        };
        let rpm: f64 = self
            .rev_text
            .trim()
            .parse()
            .map_err(|_| "type the new rev limit in rpm, as a number".to_string())?;
        let name = self.version_name.trim();
        if name.is_empty() {
            return Err("name the version (it is kept under that name)".into());
        }
        let mut rom = icarus_core::rom::Rom::new(i.original.clone());
        let edit = tasks::change_rev_limiter(&i.def, &mut rom, recipe, rpm, false, &i.held)?;
        let note = format!(
            "{}: {} to {} (Change my rev limiter)",
            edit.title, edit.was, edit.now
        );
        // the Review of what the wizard changed, kept in the version as the Maps page and the command keep it; the
        // recipe is verified only for a definition whose hash I verified, so the Review says so
        let review = icarus_core::review::build(&i.def, &rom, &i.held, true).note_lines();
        let touched = icarus_core::emissions::touched_in(&i.held, &rom.changes());
        let (path, _) = icarus_core::version::save_edits_with(
            &rom,
            Some(&i.def),
            &i.image,
            name,
            &note,
            &review,
            &touched,
        )?;
        icarus_obd::audit::log(&format!(
            "rev limiter wizard: {} {} to {}, kept as the version \"{name}\"",
            edit.title, edit.was, edit.now
        ));
        Ok(format!(
            "\"{}\": {} to {} rpm. Kept as the version \"{name}\" in {}. Nothing was written to your vehicle.",
            edit.title,
            icarus_core::def::fmt_num(edit.was, 0),
            icarus_core::def::fmt_num(edit.now, 0),
            path.display()
        ))
    }

    /// Draws the page; returns the task pressed this frame. A task that reads the vehicle waits for a connection.
    pub fn page(
        &mut self,
        ui: &mut egui::Ui,
        pal: &theme::Palette,
        connected: bool,
    ) -> Option<TaskKind> {
        let mut pressed = None;
        ui.label(RichText::new("Tasks").size(19.0).strong());
        ui.label(
            RichText::new(
                "The common jobs, one at a time. Nothing here writes to your vehicle; what would stays grayed, with what is missing.",
            )
            .weak(),
        );
        ui.add_space(6.0);
        let entries = tasks::offered(self.recipe.as_ref());
        card(ui, pal, "Ready now", |ui| {
            for e in entries.iter().filter(|e| e.state == State::Ready) {
                let reads = matches!(e.kind, TaskKind::ReadIdentity | TaskKind::BeforeAfterFlash);
                let wizard = e.kind.needs_definition();
                let held_back = wizard && e.kind != TaskKind::ChangeRevLimiter;
                let on = (!reads || connected) && self.running.is_none() && !held_back;
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(on, egui::Button::new(e.kind.title()))
                        .clicked()
                    {
                        if wizard {
                            self.wizard_open = true;
                        } else {
                            pressed = Some(e.kind);
                        }
                    }
                    ui.label(e.kind.about());
                    if reads && !connected {
                        ui.colored_label(pal.amber, "Connect to your vehicle first.");
                    }
                    if held_back {
                        ui.colored_label(
                            pal.amber,
                            "Its wizard is not in the window yet (the recipe is verified; the rev limiter's is).",
                        );
                    }
                });
            }
        });
        if self.recipe.is_none() {
            ui.label(
                RichText::new(format!(
                    "The tuning wizards (rev limiter, speed limiter, speedometer, fuel trims, compare, back to stock) are grayed: {}",
                    self.recipe_note
                ))
                .weak(),
            );
            if ui
                .button("Check again")
                .on_hover_text(
                    "Looks for a verified recipe again (after opening files or verifying them)",
                )
                .clicked()
            {
                self.key = None;
            }
            ui.add_space(6.0);
        }
        self.wizard_card(ui, pal);
        card(ui, pal, "Not available yet", |ui| {
            for e in &entries {
                if let State::Grayed(why) = &e.state {
                    ui.add_enabled(false, egui::Button::new(e.kind.title()));
                    ui.label(e.kind.about());
                    for w in why {
                        ui.colored_label(pal.amber, format!("Missing: {w}"));
                    }
                    ui.add_space(4.0);
                }
            }
        });
        if let Some((kind, lines)) = &self.said {
            card(ui, pal, kind.title(), |ui| {
                for l in lines {
                    ui.label(l);
                }
            });
        }
        pressed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::{NodeT, Queryable};
    use egui_kittest::Harness;

    fn harness(page: TasksPage, connected: bool) -> Harness<'static, TasksPage> {
        Harness::builder()
            .with_size(egui::vec2(900.0, 700.0))
            .build_ui_state(
                move |ui, page: &mut TasksPage| {
                    let pal = theme::palette_for(true, None);
                    if let Some(k) = page.page(ui, &pal, connected) {
                        page.running = Some(k);
                    }
                },
                page,
            )
    }

    /// With no verified recipe: the four definition-free tasks, the two grayed with what is missing, and no wizard.
    #[test]
    fn with_no_recipe_only_the_definition_free_tasks_are_offered_and_the_writes_are_grayed() {
        let mut h = harness(TasksPage::default(), true);
        h.run();
        for t in [
            "Check my speedometer",
            "Fuel trims by airflow",
            "Before and after an outside tool's flash",
            "Read my ECU's identity",
        ] {
            assert!(h.query_by_label(t).is_some(), "{t}");
        }
        for t in [
            "Change my rev limiter",
            "Speedometer for tires and gears",
            "Fix fuel trims from a drive",
            "Compare two tunes",
            "Go back to stock",
        ] {
            assert!(h.query_by_label(t).is_none(), "{t} must not be offered");
        }
        for t in ["Back up my ECU", "Write my tune"] {
            let b = h.get_by_label(t);
            assert!(b.accesskit_node().is_disabled(), "{t} is grayed");
        }
        assert!(h.query_all_by_label_contains("Missing: ").next().is_some());
    }

    #[test]
    fn a_reading_task_waits_for_a_connection_and_a_press_is_handed_back() {
        let mut h = harness(TasksPage::default(), false);
        h.run();
        assert!(h
            .get_by_label("Read my ECU's identity")
            .accesskit_node()
            .is_disabled());
        let mut h = harness(TasksPage::default(), true);
        h.run();
        h.get_by_label("Check my speedometer").click();
        h.run();
        assert_eq!(h.state().running, Some(TaskKind::CheckSpeedometer));
    }

    // ICA-259: a verified recipe for the connected ECU is loaded, and its rev-limiter wizard edits within its band and
    // keeps a version. All made up: a one-value definition, a small image, a recipe, and the verified marks in a scratch
    // config folder.

    const DEF: &str = r#"<XDFFORMAT version="1.70">
  <XDFHEADER><deftitle>Fictional ECU</deftitle>
    <DEFAULTS datasizeinbits="8" sigdigits="2" outputtype="1" signed="0" lsbfirst="0" float="0" /></XDFHEADER>
  <XDFCONSTANT uniqueid="0x1"><title>Rev limit</title>
    <EMBEDDEDDATA mmedaddress="0x00" mmedelementsizebits="16" /><units>rpm</units>
    <MATH equation="X"><VAR id="X" /></MATH></XDFCONSTANT>
</XDFFORMAT>"#;
    const ECU: &str = "FICTIONAL-CAL-1";

    struct Rig {
        dir: icarus_obd::TestDir,
        config: icarus_obd::TestDir,
        inputs: Inputs,
    }

    impl Rig {
        fn new(tag: &str) -> Rig {
            let dir = icarus_obd::TestDir::new(&format!("app-tasks-{tag}"));
            let config = icarus_obd::TestDir::new(&format!("app-tasks-{tag}-config"));
            let def_path = dir.join("test.xdf");
            std::fs::write(&def_path, DEF).unwrap();
            let image = dir.join("stock.bin");
            let mut img = vec![0u8; 0x20];
            img[0..2].copy_from_slice(&5000u16.to_be_bytes());
            std::fs::write(&image, &img).unwrap();
            let def = icarus_core::def::parse_any(DEF.as_bytes())
                .unwrap()
                .definition;
            let inputs = Inputs {
                def,
                def_path,
                image,
                original: img,
                held: vec![],
            };
            Rig {
                dir,
                config,
                inputs,
            }
        }

        fn recipe(&self, text: Option<&str>) {
            let text = text.map(str::to_string).unwrap_or_else(|| {
                format!(
                    "format_version = 1\nkind = \"task-recipe\"\ndefinition_sha256 = \"{}\"\necu_ids = [\"{ECU}\"]\n\
                     [[task]]\nkind = \"rev-limiter\"\ntable = \"Rev limit\"\nmin = 1000\nmax = 7000\nredline = 6000\n",
                    icarus_core::moddata::sha256_hex(DEF.as_bytes())
                )
            });
            std::fs::write(recipe_path(&self.inputs.def_path), text).unwrap();
        }

        fn verify_both(&self) {
            for p in [&self.inputs.def_path, &recipe_path(&self.inputs.def_path)] {
                let sha = icarus_core::moddata::sha256_hex(&std::fs::read(p).unwrap());
                icarus_core::guard::verify(&self.config, &sha).unwrap();
            }
        }

        fn page(&self, ids: &[&str]) -> TasksPage {
            let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
            let mut page = TasksPage::default();
            page.reload(
                "k".into(),
                Some(self.inputs.clone()),
                &ids,
                Some(&self.config),
            );
            page
        }
    }

    /// With no recipe, an unverified one, or one for another ECU, the wizards stay out and the page says why in words;
    /// with a verified one for this ECU the rev limiter is offered.
    #[test]
    fn a_recipe_is_loaded_only_when_verified_for_this_ecu_and_otherwise_the_reason_is_said() {
        let rig = Rig::new("load");
        let p = rig.page(&[ECU]);
        assert!(p.recipe.is_none());
        assert!(
            p.recipe_note.contains("no recipe for this definition"),
            "{}",
            p.recipe_note
        );
        rig.recipe(None);
        let p = rig.page(&[ECU]);
        assert!(
            p.recipe_note.contains("not one I verified"),
            "{}",
            p.recipe_note
        );
        rig.verify_both();
        let p = rig.page(&["SOME-OTHER-CAL"]);
        assert!(
            p.recipe_note.contains("not for this ECU"),
            "{}",
            p.recipe_note
        );
        let p = rig.page(&[]);
        assert!(
            p.recipe_note.contains("calibration ID is not known"),
            "{}",
            p.recipe_note
        );
        let mut none = TasksPage::default();
        none.reload("none".into(), None, &[ECU.to_string()], Some(&rig.config));
        assert!(
            none.recipe_note.contains("Maps page"),
            "{}",
            none.recipe_note
        );
        let p = rig.page(&[ECU]);
        assert!(p.recipe.is_some(), "{}", p.recipe_note);
        let mut h = harness(p, true);
        h.run();
        assert!(!h
            .get_by_label("Change my rev limiter")
            .accesskit_node()
            .is_disabled());
        // the page without one says why, under the grayed wizards
        let mut h = harness(rig.page(&["SOME-OTHER-CAL"]), true);
        h.run();
        assert!(h.query_by_label("Change my rev limiter").is_none());
        h.get_by_label_contains("are grayed: the recipe is not for this ECU");
    }

    /// The wizard in the window: a rev limit within the band is kept as a version (the image stays as it was, nothing is
    /// sent anywhere); one above the factory redline is refused and nothing is kept; no name is refused.
    #[test]
    fn the_rev_limiter_wizard_keeps_a_version_within_its_band_and_refuses_the_rest() {
        let rig = Rig::new("wizard");
        rig.recipe(None);
        rig.verify_both();
        let mut h = harness(rig.page(&[ECU]), true);
        h.run();
        h.get_by_label("Change my rev limiter").click();
        h.run();
        h.get_by_label_contains("is 5000 rpm in your image");
        h.get_by_label_contains("between 1000 and 7000 rpm");
        let image = rig.inputs.image.clone();
        let kept = || icarus_core::version::list(&image, &rig.inputs.original);
        // above the redline (inside the band's maximum): refused
        h.state_mut().rev_text = "6500".into();
        h.state_mut().version_name = "too high".into();
        h.get_by_label("Save as a version").click();
        h.run();
        assert!(
            matches!(h.state().wizard_said, Some(Err(_))),
            "{:?}",
            h.state().wizard_said
        );
        assert!(kept().is_empty(), "nothing kept");
        // no name
        h.state_mut().rev_text = "5500".into();
        h.state_mut().version_name = "  ".into();
        h.get_by_label("Save as a version").click();
        h.run();
        assert!(matches!(&h.state().wizard_said, Some(Err(w)) if w.contains("name the version")));
        // within the band and the redline
        h.state_mut().version_name = "Higher".into();
        h.get_by_label("Save as a version").click();
        h.run();
        let said = h.state().wizard_said.clone().unwrap().unwrap();
        assert!(
            said.contains("5000 to 5500 rpm")
                && said.contains("Nothing was written to your vehicle"),
            "{said}"
        );
        let versions = kept();
        assert_eq!(versions.len(), 1);
        assert_eq!(versions[0].1.name, "Higher");
        assert!(
            versions[0].1.review.iter().any(|l| l.contains("Rev limit")),
            "the version carries its Review: {:?}",
            versions[0].1.review
        );
        let bytes = versions[0].1.apply(&rig.inputs.original).unwrap();
        assert_eq!(&bytes[0..2], &5500u16.to_be_bytes());
        // the image itself is as it was
        assert_eq!(
            std::fs::read(&rig.inputs.image).unwrap(),
            rig.inputs.original
        );
        drop(rig.dir);
    }
}
