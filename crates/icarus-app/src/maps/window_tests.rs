//! ICA-136: the Maps page driven as I use it, in-process through egui_kittest (clicks and keys on the page's own widgets,
//! found by what the accessibility tree says of them). Nothing is drawn and no window opens, so these run without a
//! display or a GPU; the definition and image are tiny files written for the tests into a scratch home (`TestHome`).

use super::Maps;
use crate::TestHome;
use eframe::egui::accesskit::Role;
use eframe::egui::{self, vec2, Key, Modifiers};
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use yggdrasil_ui::theme;

/// A definition written for these tests: a 2 x 2 spark map (half a degree a step, 0 to 40), and a boost map whose
/// column axis's formula uses another value (an edit of it is refused while ICA-54 is open).
const DEF: &str = r#"<!-- Written by hand for Icarus's tests -->
<XDFFORMAT version="1.70">
  <XDFHEADER>
    <deftitle>Test ECU</deftitle>
    <DEFAULTS datasizeinbits="8" sigdigits="2" outputtype="1" signed="0" lsbfirst="0" float="0" />
  </XDFHEADER>
  <XDFTABLE uniqueid="0x1">
    <title>Spark</title>
    <XDFAXIS id="x" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x10" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="2" />
      <units>deg</units>
      <decimalpl>1</decimalpl>
      <min>0</min>
      <max>40</max>
      <MATH equation="X/2"><VAR id="X" /></MATH>
    </XDFAXIS>
  </XDFTABLE>
  <XDFCONSTANT uniqueid="0x2">
    <title>Load scale</title>
    <EMBEDDEDDATA mmedaddress="0x00" mmedelementsizebits="8" />
  </XDFCONSTANT>
  <XDFTABLE uniqueid="0x3">
    <title>Boost target</title>
    <XDFAXIS id="x">
      <EMBEDDEDDATA mmedaddress="0x04" mmedelementsizebits="8" mmedcolcount="2" />
      <indexcount>2</indexcount>
      <decimalpl>0</decimalpl>
      <MATH equation="X*Y"><VAR id="X" /><VAR id="Y" type="link" linkid="0x2" /></MATH>
    </XDFAXIS>
    <XDFAXIS id="y"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x08" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="2" />
      <decimalpl>0</decimalpl>
    </XDFAXIS>
  </XDFTABLE>
</XDFFORMAT>"#;

/// The page on a scratch home's copy of `DEF` and a made-up image, opened with its own Open button.
fn opened(home: &TestHome) -> Harness<'static, Maps> {
    let def = home.dir.join("test.xdf");
    std::fs::write(&def, DEF).unwrap();
    let mut img = vec![0u8; 0x20];
    img[0x00] = 2;
    img[0x04..0x06].copy_from_slice(&[10, 20]);
    img[0x08..0x0A].copy_from_slice(&[7, 9]);
    img[0x10..0x14].copy_from_slice(&[20, 30, 40, 50]); // 10.0, 15.0, 20.0, 25.0 deg
    let image = home.dir.join("stock.bin");
    std::fs::write(&image, &img).unwrap();
    let mut maps = Maps::empty();
    maps.def_path = def.display().to_string();
    maps.bin_path = image.display().to_string();
    let pal = theme::palette_for(true, None);
    let mut h = Harness::builder()
        .with_size(vec2(1280.0, 900.0))
        .build_ui_state(
            move |ui: &mut egui::Ui, m: &mut Maps| m.page(ui, &pal),
            maps,
        );
    h.get_by_label("Open").click();
    h.run();
    assert!(h.state().rom.is_some(), "{}", h.state().note);
    h
}

/// The byte at `at` of the edited image.
fn stored(h: &Harness<'_, Maps>, at: usize) -> u8 {
    h.state().rom.as_ref().unwrap().bytes()[at]
}

/// ICA-136: a cell chosen on the page, then + and Shift with + (the page's step button; Shift changes nothing about the
/// step today), then a value typed and Enter: the stored number each time, and the value box following it.
#[test]
fn a_cell_is_chosen_stepped_and_typed_on_the_page() {
    let home = TestHome::new("maps-page");
    let mut h = opened(&home);
    h.get_by_label("Spark").click();
    h.run();
    assert_eq!(h.state().selected, Some(0));
    h.get_by_label("10.0").click();
    h.run();
    assert_eq!(h.state().cell, Some((0, 0)));
    assert_eq!(h.state().value_text, "10.0");

    h.get_by_label("+").click();
    h.run();
    assert_eq!(stored(&h, 0x10), 21, "one step of the stored number");
    assert_eq!(h.state().value_text, "10.5");
    h.get_by_label("+").click_modifiers(Modifiers::SHIFT);
    h.run();
    assert_eq!(stored(&h, 0x10), 22, "Shift with + is one step as well");
    assert_eq!(h.state().value_text, "11.0");
    h.get_by_label("-").click();
    h.run();
    assert_eq!(stored(&h, 0x10), 21);

    // a value typed over the box's and Enter: stored through the formula (12 deg is 24)
    let value = h.get_by(|n| n.role() == Role::TextInput && n.value().as_deref() == Some("10.5"));
    value.focus();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    value.type_text("12");
    h.key_press(Key::Enter);
    h.run();
    assert_eq!(stored(&h, 0x10), 24);
    assert_eq!(h.state().value_text, "12.0");
    // past the definition's limit: refused, said where edit errors are, nothing stored
    let value = h.get_by(|n| n.role() == Role::TextInput && n.value().as_deref() == Some("12.0"));
    value.focus();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    value.type_text("45");
    h.key_press(Key::Enter);
    h.run();
    assert_eq!(stored(&h, 0x10), 24);
    h.get_by_label_contains("outside the definition's limits");
    let rom = h.state().rom.as_ref().unwrap();
    assert_eq!(rom.changes(), vec![0x10..0x11], "only that cell changed");
    assert_eq!(rom.original()[0x10], 20, "the image as read is kept");
}

/// ICA-199 on the page: a step of a map whose axis's formula uses another value is refused, the reason shown where edit
/// errors are, naming the open check, and nothing is stored.
#[test]
fn a_refused_edit_says_why_on_the_page() {
    let home = TestHome::new("maps-refused");
    let mut h = opened(&home);
    h.get_by_label("Boost target").click();
    h.run();
    h.get_by_label("9").click();
    h.run();
    assert_eq!(h.state().cell, Some((0, 1)));
    h.get_by_label("+").click();
    h.run();
    h.get_by_label_contains("\"Boost target\" is not edited while check ICA-54 is open");
    assert_eq!(stored(&h, 0x09), 9);
    assert!(h.state().rom.as_ref().unwrap().changes().is_empty());
}
