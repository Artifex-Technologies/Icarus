//! ICA-135 (option b) and ICA-140 on the Maps page, driven in-process as ICA-136's tests are (egui_kittest, a scratch
//! home, tiny files written for the tests): an edit of an emissions-classified table is warned about before it is saved
//! and logged in the version file, an edit elsewhere is not; a soft limit needs a typed reason; and a save for a module
//! cannot be made without the Review.

use super::Maps;
use crate::TestHome;
use eframe::egui::accesskit::Role;
use eframe::egui::{self, vec2, Key, Modifiers};
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use yggdrasil_ui::theme;

/// Four tables on a 0x30-byte image: "Valve target" (categorized EGR, a title that says nothing; X axis at 0x04, values
/// at 0x08), "EGR duty" (no category, values at 0x0C), "Boost" (shares Valve target's X axis, values at 0x10) and
/// "Spark" (values at 0x14, 0 to 40 deg, half a degree a step).
const DEF: &str = r#"<XDFFORMAT version="1.70">
  <XDFHEADER>
    <deftitle>Test ECU</deftitle>
    <DEFAULTS datasizeinbits="8" sigdigits="2" outputtype="1" signed="0" lsbfirst="0" float="0" />
    <CATEGORY index="0x0" name="EGR" />
  </XDFHEADER>
  <XDFTABLE uniqueid="0x1">
    <title>Valve target</title>
    <CATEGORYMEM index="0" category="1" />
    <XDFAXIS id="x"><EMBEDDEDDATA mmedaddress="0x04" mmedelementsizebits="8" mmedcolcount="2" /><indexcount>2</indexcount><decimalpl>0</decimalpl></XDFAXIS>
    <XDFAXIS id="y"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x08" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="2" /><decimalpl>0</decimalpl></XDFAXIS>
  </XDFTABLE>
  <XDFTABLE uniqueid="0x2">
    <title>EGR duty</title>
    <XDFAXIS id="x"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="y"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x0C" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="2" /><decimalpl>0</decimalpl></XDFAXIS>
  </XDFTABLE>
  <XDFTABLE uniqueid="0x3">
    <title>Boost</title>
    <XDFAXIS id="x"><EMBEDDEDDATA mmedaddress="0x04" mmedelementsizebits="8" mmedcolcount="2" /><indexcount>2</indexcount><decimalpl>0</decimalpl></XDFAXIS>
    <XDFAXIS id="y"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x10" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="2" /><decimalpl>0</decimalpl></XDFAXIS>
  </XDFTABLE>
  <XDFTABLE uniqueid="0x4">
    <title>Spark</title>
    <XDFAXIS id="x"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="y"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x14" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="2" />
      <units>deg</units><decimalpl>1</decimalpl><min>0</min><max>40</max>
      <MATH equation="X/2"><VAR id="X" /></MATH>
    </XDFAXIS>
  </XDFTABLE>
</XDFFORMAT>"#;

fn image() -> Vec<u8> {
    let mut img = vec![0u8; 0x30];
    img[0x04..0x06].copy_from_slice(&[10, 20]);
    img[0x08..0x0A].copy_from_slice(&[71, 72]);
    img[0x0C..0x0E].copy_from_slice(&[81, 82]);
    img[0x10..0x12].copy_from_slice(&[91, 92]);
    img[0x14..0x16].copy_from_slice(&[20, 30]); // 10.0 and 15.0 deg
    img
}

fn page(maps: Maps) -> Harness<'static, Maps> {
    let pal = theme::palette_for(true, None);
    Harness::builder()
        .allow_missing_glyphs() // as in window_tests: the bundled test fonts lack U+25CF
        .with_size(vec2(1280.0, 1400.0))
        .build_ui_state(
            move |ui: &mut egui::Ui, m: &mut Maps| m.page(ui, &pal),
            maps,
        )
}

/// The page on the definition and an image written into the scratch home, opened; `checksum` adds a description of one
/// sum-8 checksum (the image's last byte) so a save is for a module.
fn opened(home: &TestHome, sidecar: Option<&str>, checksum: bool) -> Harness<'static, Maps> {
    let def = home.dir.join("test.xdf");
    std::fs::write(&def, DEF).unwrap();
    let mut img = image();
    if checksum {
        img[0x2F] = img[..0x2F].iter().fold(0u8, |a, b| a.wrapping_add(*b));
        std::fs::write(
            home.dir.join("test.checksums.toml"),
            "[[checksum]]\nname = \"Calibration\"\nalgorithm = \"sum8\"\nranges = [\"0x0-0x2E\"]\nstore = \"0x2F\"\nstored_as = \"value\"\n",
        )
        .unwrap();
    }
    if let Some(text) = sidecar {
        let sha = icarus_core::moddata::sha256_hex(DEF.as_bytes());
        std::fs::write(
            home.dir.join("test.xdf.sidecar.toml"),
            text.replace("SHA", &sha),
        )
        .unwrap();
    }
    let image_path = home.dir.join("stock.bin");
    std::fs::write(&image_path, &img).unwrap();
    let mut maps = Maps::empty();
    maps.def_path = def.display().to_string();
    maps.bin_path = image_path.display().to_string();
    maps.expert = true;
    let mut h = page(maps);
    h.get_by_label("Open").click();
    h.run();
    assert!(h.state().rom.is_some(), "{}", h.state().note);
    h
}

/// Puts `text` in the value box that holds `now` and presses Enter.
fn type_value(h: &mut Harness<'_, Maps>, now: &str, text: &str) {
    let b = h.get_by(|n| n.role() == Role::TextInput && n.value().as_deref() == Some(now));
    b.focus();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    b.type_text(text);
    h.key_press(Key::Enter);
    h.run();
}

fn choose(h: &mut Harness<'_, Maps>, map: &str, cell: &str) {
    // the definition has two categories: open the headings that are shut
    for head in ["EGR (1)", "Other (3)"] {
        if h.query_by_label(map).is_none() {
            if let Some(n) = h.query_by_label(head) {
                n.click();
                h.run();
            }
        }
    }
    h.get_by_label(map).click();
    h.run();
    h.get_by_label(cell).click();
    h.run();
}

fn warned(h: &Harness<'_, Maps>) -> bool {
    h.query_all_by_label_contains(
        "classified as emissions equipment or monitoring. Icarus does not stop you",
    )
    .count()
        > 0
}

/// ICA-135 (b): an element categorized EGR, an untagged one titled "EGR duty", another table that shares an axis with an
/// EGR table, and a paste over the bytes each show the warning before saving; an edit elsewhere shows none. After a
/// definition that drops the category and renames the table is loaded for the same image, the bytes stay classified.
#[test]
fn an_edit_of_an_emissions_table_is_warned_about_before_saving() {
    let home = TestHome::new("guard-emissions");
    let mut h = opened(&home, None, false);
    // elsewhere: no warning
    choose(&mut h, "Spark", "10.0");
    h.get_by_label("+").click();
    h.run();
    assert!(!h.state().rom.as_ref().unwrap().changes().is_empty());
    assert!(!warned(&h), "an edit elsewhere shows no warning");
    // categorized EGR (its title says nothing)
    h.get_by_label("Undo all").click();
    h.run();
    choose(&mut h, "Valve target", "71");
    h.get_by_label("+").click();
    h.run();
    assert!(
        warned(&h),
        "the EGR-categorized table's edit is warned about"
    );
    h.get_by_label_contains("\"Valve target\"");
    // untagged, titled EGR duty
    h.get_by_label("Undo all").click();
    h.run();
    assert!(!warned(&h));
    choose(&mut h, "EGR duty", "81");
    h.get_by_label("+").click();
    h.run();
    assert!(
        warned(&h),
        "the untagged element titled EGR duty is warned about"
    );
    // a table that shares the EGR table's axis: its edit of the shared breakpoint touches the classified bytes
    h.get_by_label("Undo all").click();
    h.run();
    {
        let m = h.state_mut();
        let (def, rom) = (m.def.as_ref().unwrap(), m.rom.as_mut().unwrap());
        let boost = def.element("Boost").unwrap();
        m.history
            .record(def, rom, Some(boost), "axis", "t", |rom| {
                def.set_axis(rom, boost, icarus_core::def::Side::X, 1, 25.0)
                    .map(|_| ())
            })
            .unwrap();
    }
    h.run();
    assert!(
        warned(&h),
        "an edit of a table sharing the axis is warned about"
    );
    h.get_by_label("Review").click();
    h.run();
    assert!(
        h.get_all_by_label_contains("emissions equipment or monitoring]")
            .count()
            >= 1
    );
    h.get_by_label("Undo all").click();
    h.run();
    // a paste (a block edit) over the EGR bytes through the history, as the page does it
    {
        let m = h.state_mut();
        let (def, rom) = (m.def.as_ref().unwrap(), m.rom.as_mut().unwrap());
        let e = def.element("Valve target").unwrap();
        let b = icarus_core::block::Block::new((0, 0), (0, 1));
        let v = vec![vec![5.0, 6.0]];
        m.history
            .record(def, rom, Some(e), "paste", "t", |rom| {
                def.edit_cells(rom, e, b, &icarus_core::block::Op::Values(v))
                    .map(|_| ())
            })
            .unwrap();
    }
    h.run();
    assert!(warned(&h), "a paste over the bytes is warned about");
    // the classification is held by bytes for the image: a definition without the category, and renamed, adds nothing
    // and takes nothing away
    let sha = h.state().guard.image_sha.clone();
    let renamed = DEF
        .replace("<CATEGORYMEM index=\"0\" category=\"1\" />", "")
        .replace("Valve target", "Renamed");
    let def2 = icarus_core::def::parse_any(renamed.as_bytes())
        .unwrap()
        .definition;
    icarus_core::emissions::register(&sha, &def2);
    let held = icarus_core::emissions::held(&sha);
    assert!(
        held.iter().any(|r| r.start <= 0x08 && r.end >= 0x0A),
        "{held:?}"
    );
}

/// ICA-135 (b): a version saved with edits in emissions-classified tables keeps the ranges in its file, with the
/// Review's lines; one saved with edits elsewhere keeps none.
#[test]
fn the_version_file_logs_emissions_edits_and_the_review() {
    let home = TestHome::new("guard-version");
    let mut h = opened(&home, None, false);
    choose(&mut h, "Valve target", "71");
    h.get_by_label("+").click();
    h.run();
    h.state_mut().version_name = "egr-test".into();
    h.state_mut().version_note = "first try".into();
    h.state_mut().guard.review_note = "looked it over".into();
    h.get_by_label("Save version").click();
    h.run();
    let text = std::fs::read_to_string(home.dir.join("stock.egr-test.version.toml"))
        .or_else(|_| {
            let (p, _) = &h.state().versions[0];
            std::fs::read_to_string(p)
        })
        .unwrap();
    assert!(text.contains("emissions = [\"0x8-0x9\"]"), "{text}");
    assert!(text.contains("Valve target: 1 cell(s) changed"), "{text}");
    assert!(
        text.contains("looked it over") && text.contains("first try"),
        "{text}"
    );
    assert!(text.contains("not verified"), "{text}");
    // elsewhere: none
    h.get_by_label("Undo all").click();
    h.run();
    choose(&mut h, "Spark", "10.0");
    h.get_by_label("+").click();
    h.run();
    h.state_mut().version_name = "spark-test".into();
    h.get_by_label("Save version").click();
    h.run();
    let spark = h
        .state()
        .versions
        .iter()
        .find(|(_, v)| v.name == "spark-test")
        .map(|(p, _)| std::fs::read_to_string(p).unwrap())
        .unwrap();
    assert!(!spark.contains("emissions"), "{spark}");
}

const SIDECAR: &str = "format_version = 3\nkind = \"sidecar\"\ndefinition_sha256 = \"SHA\"\nmaps = [{ title = \"Spark\", soft_min = 5.0, soft_max = 30.0, live = \"Spark advance\", does = \"Sets ignition timing.\", usual = \"10 to 30 deg\" }]\n";

/// ICA-140: a value past the sidecar's band is refused without a typed reason (the image unchanged), allowed with one,
/// which is kept for the version file; the sidecar's help and live link show; the hard limit still holds.
#[test]
fn a_soft_limit_needs_a_typed_reason() {
    let home = TestHome::new("guard-soft");
    let mut h = opened(&home, Some(SIDECAR), false);
    choose(&mut h, "Spark", "10.0");
    h.get_by_label_contains("About this map");
    type_value(&mut h, "10.0", "33");
    assert_eq!(h.state().rom.as_ref().unwrap().bytes()[0x14], 20);
    h.get_by_label_contains("needs a reason");
    // inside the band: fine
    type_value(&mut h, "10.0", "12");
    assert_eq!(h.state().rom.as_ref().unwrap().bytes()[0x14], 24);
    // past the hard limit even with a reason: refused as before
    h.state_mut().guard.reason = "dyno day".into();
    type_value(&mut h, "12.0", "45");
    assert_eq!(h.state().rom.as_ref().unwrap().bytes()[0x14], 24);
    // with a reason: allowed and kept
    type_value(&mut h, "12.0", "33");
    assert_eq!(h.state().rom.as_ref().unwrap().bytes()[0x14], 66);
    assert!(h.state().guard.crossings[0].contains("reason: dyno day"));
    // the reason was used up by that edit: the next crossing needs its own
    assert!(h.state().guard.reason.is_empty());
    type_value(&mut h, "33.0", "12");
    type_value(&mut h, "12.0", "34");
    assert_eq!(h.state().rom.as_ref().unwrap().bytes()[0x14], 24);
    h.get_by_label_contains("needs a reason");
    type_value(&mut h, "12.0", "33");
    h.state_mut().guard.reason = "dyno day".into();
    type_value(&mut h, "12.0", "33");
    let note = super::guard::version_note("", &h.state().guard);
    assert!(note.contains("Soft limit crossed") && note.contains("dyno day"));
}

/// ICA-140: a sidecar that widens a band or lowers a level is refused whole, said on the page; its notes are not used.
#[test]
fn a_sidecar_that_widens_is_refused_on_the_page() {
    let home = TestHome::new("guard-widen");
    let wide = SIDECAR.replace("soft_max = 30.0", "soft_max = 50.0");
    let mut h = opened(&home, Some(&wide), false);
    assert!(h.state().guard.sidecar.is_none());
    h.get_by_label_contains("a sidecar only narrows");
    choose(&mut h, "Spark", "10.0");
    assert!(h.query_by_label_contains("About this map").is_none());
    let low = SIDECAR.replace("live =", "level = \"guided\", live =");
    let h2 = opened(&home, Some(&low), false);
    assert!(h2.state().guard.sidecar.is_none());
    assert!(h2
        .state()
        .guard
        .sidecar_note
        .as_deref()
        .unwrap()
        .contains("only raises a level"));
}

/// ICA-140 (ICA-136's harness): with checksums known a save is for a module, and it cannot be made without visiting
/// Review; the Review lists the changed map old to new with the percent, flags the unverified definition, and verifying
/// it by hash is kept in the config folder.
#[test]
fn a_save_for_a_module_cannot_skip_the_review() {
    let home = TestHome::new("guard-review");
    let mut h = opened(&home, None, true);
    choose(&mut h, "Spark", "10.0");
    h.get_by_label("+").click();
    h.run();
    let out = home.dir.join("out.bin");
    h.state_mut().save_path = out.display().to_string();
    // Save is there but cannot be used: nothing is written
    h.get_by_label("Save").click();
    h.run();
    assert!(!out.exists(), "saved without the Review");
    // visiting the Review opens it
    h.get_by_label("Review").click();
    h.run();
    h.get_by_label("Review before saving");
    h.get_by_label_contains("Spark: 1 cell(s) changed");
    h.get_by_label_contains("(+5.0%)");
    h.get_by_label_contains("not verified by hash");
    h.get_by_label("Save").click();
    h.run();
    assert!(out.exists(), "{}", h.state().save_note);
    // another edit needs the Review again for its own state of the image
    h.state_mut().guard.review_open = false;
    h.run();
    h.get_by_label("+").click();
    h.run();
    std::fs::remove_file(&out).unwrap();
    h.get_by_label("Save").click();
    h.run();
    assert!(
        !out.exists(),
        "a changed image is saved only after its Review"
    );
    // verified by hash
    h.get_by_label("Review").click();
    h.run();
    h.get_by_label("I verified this definition").click();
    h.run();
    assert!(h.state().guard.verified);
    assert!(h.query_by_label_contains("not verified by hash").is_none());
    let sha = icarus_core::moddata::sha256_hex(DEF.as_bytes());
    assert!(icarus_core::guard::is_verified(
        &super::find::config_dir().unwrap(),
        &sha
    ));
}

/// A crossing made by another way than the cell box (a hex edit, a redo) is still recorded, with no reason typed, and is
/// dropped when its bytes are put back.
#[test]
fn a_crossing_by_any_edit_is_found_and_dropped_when_undone() {
    let home = TestHome::new("guard-soft-any");
    let mut h = opened(&home, Some(SIDECAR), false);
    choose(&mut h, "Spark", "10.0");
    h.run();
    let old = h.state().rom.as_ref().unwrap().bytes()[0x14];
    {
        let m = h.state_mut();
        let (def, mut rom) = (m.def.clone().unwrap(), m.rom.take().unwrap());
        let mut b = rom.bytes().to_vec();
        b[0x14] = 66;
        rom.load_edits(&b).unwrap();
        m.guard.refresh_crossings(&def, &rom);
        assert_eq!(m.guard.crossings.len(), 1, "{:?}", m.guard.crossings);
        assert!(m.guard.crossings[0].contains("no reason typed"));
        b[0x14] = old;
        rom.load_edits(&b).unwrap();
        m.guard.refresh_crossings(&def, &rom);
        assert!(m.guard.crossings.is_empty());
        m.rom = Some(rom);
    }
}

/// The Review is built once per change, not every frame.
#[test]
fn the_review_is_cached_per_revision() {
    let home = TestHome::new("guard-review-cache");
    let mut h = opened(&home, None, true);
    choose(&mut h, "Spark", "10.0");
    h.get_by_label("+").click();
    h.run();
    h.get_by_label("Review").click();
    h.run();
    let first = h.state().guard.review_cache.as_ref().unwrap().2.clone();
    h.run();
    let again = h.state().guard.review_cache.as_ref().unwrap().2.clone();
    assert!(std::sync::Arc::ptr_eq(&first, &again));
    h.get_by_label("+").click();
    h.run();
    let next = h.state().guard.review_cache.as_ref().unwrap().2.clone();
    assert!(!std::sync::Arc::ptr_eq(&first, &next));
}
