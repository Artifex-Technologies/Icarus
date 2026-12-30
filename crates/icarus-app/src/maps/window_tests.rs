//! ICA-136: the Maps page driven as I use it, in-process through egui_kittest (clicks and keys on the page's own widgets,
//! found by what the accessibility tree says of them). Nothing is drawn and no window opens, so these run without a
//! display or a GPU; the definition and image are tiny files written for the tests into a scratch home (`TestHome`).
//! ICA-137: a rectangle of cells chosen with Shift-clicks and edited with the page's keys, copied and pasted, and the edit
//! history undone, redone and one edit taken back alone.

use super::edit::BIG_STEP;
use super::Maps;
use crate::TestHome;
use eframe::egui::accesskit::Role;
use eframe::egui::{self, vec2, Event, Key, Modifiers};
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use yggdrasil_ui::theme;

/// A definition written for these tests: a 2 x 2 spark map (half a degree a step, 0 to 40), a boost map whose column
/// axis's formula uses another value (an edit of it is refused while ICA-54 is open), and a 3 x 3 fuel map (the stored
/// number as it is, axes by position only), and a quarter-step trim shown at no decimals.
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
  <XDFTABLE uniqueid="0x4">
    <title>Fuel</title>
    <XDFAXIS id="x" uniqueid="0x0"><indexcount>3</indexcount></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>3</indexcount></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x18" mmedelementsizebits="8" mmedrowcount="3" mmedcolcount="3" />
      <decimalpl>0</decimalpl>
    </XDFAXIS>
  </XDFTABLE>
  <XDFTABLE uniqueid="0x5">
    <title>Trim</title>
    <XDFAXIS id="x" uniqueid="0x0"><indexcount>3</indexcount></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x22" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="3" />
      <decimalpl>0</decimalpl>
      <MATH equation="X/4"><VAR id="X" /></MATH>
    </XDFAXIS>
  </XDFTABLE>
</XDFFORMAT>"#;

/// ICA-142: a speed limit in "kph" at 0x26, one a step, its columns at coolant temperatures stored at 0x2A in "degC"
/// (the stored number less 40); added to `DEF` only for the test of units (`with_speed_limit`), so the other tests'
/// counts of maps stay as they are; and two fan temperatures in "degC", 0 to 119 °C: at 0x2D the
/// stored number less 40, and at 0x2E fiftieths above 114 (251 stored: 119.02 °C, past the maximum, as a stock image
/// can hold).
const SPEED_LIMIT: &str = r#"  <XDFTABLE uniqueid="0x6">
    <title>Speed limit</title>
    <XDFAXIS id="x">
      <EMBEDDEDDATA mmedaddress="0x2A" mmedelementsizebits="8" mmedcolcount="2" />
      <indexcount>2</indexcount>
      <units>degC</units>
      <decimalpl>0</decimalpl>
      <MATH equation="X-40"><VAR id="X" /></MATH>
    </XDFAXIS>
    <XDFAXIS id="y"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x26" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="2" />
      <units>kph</units>
      <decimalpl>0</decimalpl>
    </XDFAXIS>
  </XDFTABLE>
  <XDFCONSTANT uniqueid="0x7">
    <title>Fan on</title>
    <EMBEDDEDDATA mmedaddress="0x2D" mmedelementsizebits="8" />
    <units>degC</units>
    <decimalpl>1</decimalpl>
    <min>0</min>
    <max>119</max>
    <MATH equation="X-40"><VAR id="X" /></MATH>
  </XDFCONSTANT>
  <XDFCONSTANT uniqueid="0x8">
    <title>Fan off</title>
    <EMBEDDEDDATA mmedaddress="0x2E" mmedelementsizebits="8" />
    <units>degC</units>
    <decimalpl>1</decimalpl>
    <min>0</min>
    <max>119</max>
    <MATH equation="X*0.02+114"><VAR id="X" /></MATH>
  </XDFCONSTANT>
"#;

/// The fuel map as stored: 10 13 30 / 25 44 60 / 70 80 98.
const FUEL: [u8; 9] = [10, 13, 30, 25, 44, 60, 70, 80, 98];

/// The page on a scratch home's copy of `DEF` and a made-up image, opened with its own Open button.
fn opened(home: &TestHome) -> Harness<'static, Maps> {
    opened_with(home, DEF, &[])
}

/// `opened` with `SPEED_LIMIT` added to the definition and its bytes to the image (ICA-142).
fn with_speed_limit(home: &TestHome) -> Harness<'static, Maps> {
    let def = DEF.replace("</XDFFORMAT>", &format!("{SPEED_LIMIT}</XDFFORMAT>"));
    // 100 and 112 km/h at 60 and 90 °C
    opened_with(
        home,
        &def,
        &[
            (0x26, &[100, 112]),
            (0x2A, &[100, 130]),
            (0x2D, &[110]),
            (0x2E, &[251]),
        ],
    )
}

/// The page on a scratch home's copy of `def` and the made-up image, `more` bytes written into it, opened.
fn opened_with(home: &TestHome, def_text: &str, more: &[(usize, &[u8])]) -> Harness<'static, Maps> {
    let def = home.dir.join("test.xdf");
    std::fs::write(&def, def_text).unwrap();
    let mut img = vec![0u8; 0x30];
    img[0x00] = 2;
    img[0x04..0x06].copy_from_slice(&[10, 20]);
    img[0x08..0x0A].copy_from_slice(&[7, 9]);
    img[0x10..0x14].copy_from_slice(&[20, 30, 40, 50]); // 10.0, 15.0, 20.0, 25.0 deg
    img[0x18..0x21].copy_from_slice(&FUEL);
    img[0x22..0x25].copy_from_slice(&[43, 43, 40]); // 10.75, 10.75, 10.0: shown as 11, 11, 10
    for (at, bytes) in more {
        img[*at..*at + bytes.len()].copy_from_slice(bytes);
    }
    let image = home.dir.join("stock.bin");
    std::fs::write(&image, &img).unwrap();
    let mut maps = Maps::empty();
    maps.def_path = def.display().to_string();
    maps.bin_path = image.display().to_string();
    // the test definition gives no categories, so its maps are Expert (ICA-138)
    maps.expert = true;
    let mut h = page(maps);
    h.get_by_label("Open").click();
    h.run();
    assert!(h.state().rom.is_some(), "{}", h.state().note);
    h
}

/// The page on `maps`, as the window draws it.
fn page(maps: Maps) -> Harness<'static, Maps> {
    let pal = theme::palette_for(true, None);
    Harness::builder()
        .with_size(vec2(1280.0, 1100.0))
        .build_ui_state(
            move |ui: &mut egui::Ui, m: &mut Maps| m.page(ui, &pal),
            maps,
        )
}

/// The byte at `at` of the edited image.
fn stored(h: &Harness<'_, Maps>, at: usize) -> u8 {
    h.state().rom.as_ref().unwrap().bytes()[at]
}

/// The fuel map's stored bytes.
fn fuel(h: &Harness<'_, Maps>) -> [u8; 9] {
    h.state().rom.as_ref().unwrap().bytes()[0x18..0x21]
        .try_into()
        .unwrap()
}

/// Chooses the rectangle from the cell showing `from` to the one showing `to`: a click, then a Shift-click.
fn choose(h: &mut Harness<'_, Maps>, from: &str, to: &str) {
    h.get_by_label(from).click();
    h.run();
    h.get_by_label(to).click_modifiers(Modifiers::SHIFT);
    h.run();
}

fn press(h: &mut Harness<'_, Maps>, modifiers: Modifiers, key: Key) {
    h.key_press_modifiers(modifiers, key);
    h.run();
}

/// A character typed with the page's own keyboard (`modifiers` held): what the window sends for a key that types one,
/// whatever the keyboard's layout.
fn typed(h: &mut Harness<'_, Maps>, modifiers: Modifiers, text: &str) {
    h.event_modifiers(Event::Text(text.into()), modifiers);
    h.run();
}

/// ICA-136: a cell chosen on the page, then the + button, + typed (with Shift too, as on a keyboard where + is Shift
/// with =: one step either way), = typed, Page Up and Page Down (`BIG_STEP` steps), the - button, then a value typed and
/// Enter: the stored number each time, and the value box following it.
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
    typed(&mut h, Modifiers::NONE, "+");
    assert_eq!(stored(&h, 0x10), 22, "+ typed: one step");
    typed(&mut h, Modifiers::SHIFT, "+");
    assert_eq!(stored(&h, 0x10), 23, "+ typed with Shift: still one step");
    typed(&mut h, Modifiers::NONE, "=");
    assert_eq!(stored(&h, 0x10), 24, "= typed: one step");
    press(&mut h, Modifiers::NONE, Key::PageUp);
    assert_eq!(BIG_STEP, 10);
    assert_eq!(stored(&h, 0x10), 34, "Page Up: ten steps");
    assert_eq!(h.state().value_text, "17.0");
    press(&mut h, Modifiers::NONE, Key::PageDown);
    assert_eq!(stored(&h, 0x10), 24);
    typed(&mut h, Modifiers::NONE, "-");
    typed(&mut h, Modifiers::NONE, "-");
    assert_eq!(stored(&h, 0x10), 22);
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

/// ICA-146: two tables whose columns are one stored axis (100, 150, 200 at 0x0A), the values of the first at 0x14 (71, 72,
/// 73) and of the second at 0x28 (81, 82, 83); added to `DEF` for the tests of axes only.
const SHARED_AXIS: &str = r#"  <XDFTABLE uniqueid="0x10">
    <title>Shared A</title>
    <XDFAXIS id="x"><EMBEDDEDDATA mmedaddress="0x0A" mmedelementsizebits="8" mmedcolcount="3" /><indexcount>3</indexcount><decimalpl>0</decimalpl></XDFAXIS>
    <XDFAXIS id="y"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x14" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="3" /><decimalpl>0</decimalpl></XDFAXIS>
  </XDFTABLE>
  <XDFTABLE uniqueid="0x11">
    <title>Shared B</title>
    <XDFAXIS id="x"><EMBEDDEDDATA mmedaddress="0x0A" mmedelementsizebits="8" mmedcolcount="3" /><indexcount>3</indexcount><decimalpl>0</decimalpl></XDFAXIS>
    <XDFAXIS id="y"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x28" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="3" /><decimalpl>0</decimalpl></XDFAXIS>
  </XDFTABLE>
"#;

fn with_shared_axis(home: &TestHome) -> Harness<'static, Maps> {
    let def = DEF.replace("</XDFFORMAT>", &format!("{SHARED_AXIS}</XDFFORMAT>"));
    opened_with(
        home,
        &def,
        &[
            (0x0A, &[100, 150, 200]),
            (0x14, &[71, 72, 73]),
            (0x28, &[81, 82, 83]),
        ],
    )
}

/// Types `text` over the text box that holds `now`, then Enter is not pressed.
fn retype(h: &mut Harness<'_, Maps>, now: &str, text: &str) {
    let b = h.get_by(|n| n.role() == Role::TextInput && n.value().as_deref() == Some(now));
    b.focus();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    b.type_text(text);
    h.run();
}

/// ICA-146: a breakpoint of a stored axis chosen at the table's edge, typed and set: the other table that reads the same
/// bytes is named before and after, the bytes are written once (one byte changed), a breakpoint that would not rise is
/// refused with nothing stored, and a map whose axis rests on an open check (ICA-199) is refused as a cell is.
#[test]
fn a_shared_axis_breakpoint_is_edited_once_and_the_other_table_named() {
    let home = TestHome::new("maps-axis");
    let mut h = with_shared_axis(&home);
    h.get_by_label("Shared A").click();
    h.run();
    h.get_by_label("150").click();
    h.run();
    assert_eq!(h.state().look.axis, Some((icarus_core::def::Side::X, 1)));
    // named before anything is written
    h.get_by_label_contains("also read by \"Shared B\"");
    assert_eq!(stored(&h, 0x0B), 150);
    retype(&mut h, "150", "175");
    h.get_by_label("Set breakpoint").click();
    h.run();
    assert_eq!(stored(&h, 0x0B), 175);
    assert_eq!(
        h.state().rom.as_ref().unwrap().changes(),
        vec![0x0B..0x0C],
        "written once"
    );
    h.get_by_label_contains("written once; \"Shared B\" reads it too");
    // the other table shows it too
    h.get_by_label("Shared B").click();
    h.run();
    h.get_by_label("175");
    h.get_by_label("Shared A").click();
    h.run();
    // not rising: refused, nothing stored
    h.get_by_label("175").click();
    h.run();
    retype(&mut h, "175", "250");
    h.get_by_label("Set breakpoint").click();
    h.run();
    h.get_by_label_contains("breakpoints must rise");
    assert_eq!(stored(&h, 0x0B), 175);
    assert_eq!(h.state().history.entries().len(), 1);

    // the open check of ICA-199 holds for an axis too: Boost target's breakpoints use another value
    h.get_by_label("Boost target").click();
    h.run();
    h.get_by_label("20").click();
    h.run();
    retype(&mut h, "20", "30");
    h.get_by_label("Set breakpoint").click();
    h.run();
    h.get_by_label_contains("is not edited while check ICA-54 is open");
    assert_eq!(stored(&h, 0x04), 10);
}

/// ICA-146 review: a breakpoint chosen in one map is not carried to the next map chosen (it would have been set there
/// without the user choosing it), nor kept across an undo; and the stock's table for the pictures is built once.
#[test]
fn a_chosen_breakpoint_is_dropped_with_the_map_and_the_undo() {
    let home = TestHome::new("maps-axis-drop");
    let mut h = with_shared_axis(&home);
    h.get_by_label("Shared A").click();
    h.run();
    h.get_by_label("150").click();
    h.run();
    assert_eq!(h.state().look.axis, Some((icarus_core::def::Side::X, 1)));
    h.get_by_label("Shared B").click();
    h.run();
    assert_eq!(h.state().look.axis, None, "another map: nothing chosen");
    assert!(h.query_by_label_contains("Breakpoint 2 of the").is_none());
    assert_eq!(stored(&h, 0x0B), 150, "nothing was set");

    // set one, then undo it: the choice does not outlive the edit it was made for
    h.get_by_label("Shared A").click();
    h.run();
    h.get_by_label("150").click();
    h.run();
    retype(&mut h, "150", "175");
    h.get_by_label("Set breakpoint").click();
    h.run();
    assert_eq!(h.state().look.axis, Some((icarus_core::def::Side::X, 1)));
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run();
    assert_eq!(stored(&h, 0x0B), 150);
    assert_eq!(h.state().look.axis, None, "undone: the choice is dropped");

    // the pictures keep the stock's Rom and table, once: switching the view does not copy the image again
    h.get_by_label("2D").click();
    h.run();
    h.get_by_label("Percent").click();
    h.run();
    let first = h
        .state()
        .look
        .stock
        .as_ref()
        .map(|(_, r)| std::rc::Rc::as_ptr(r));
    assert!(first.is_some());
    h.run();
    h.run();
    assert_eq!(
        h.state()
            .look
            .stock
            .as_ref()
            .map(|(_, r)| std::rc::Rc::as_ptr(r)),
        first
    );
    assert!(h.state().look.ghost.is_some());
}

/// ICA-141: the Maps page shows values, difference (new minus old) and percent against stock: a cell edited 5 % up
/// (20.0 to 21.0) reads +5.0 in the percent view and +1.0 in the difference view, the others 0.0; the edited map is
/// marked in the list, and the 2D and 3D pictures draw with the stock behind.
#[test]
fn the_page_shows_values_difference_and_percent_against_stock() {
    let home = TestHome::new("maps-compare");
    let mut h = opened(&home);
    h.get_by_label("Spark").click();
    h.run();
    h.get_by_label("20.0").click();
    h.run();
    retype(&mut h, "20.0", "21");
    h.get_by_label("Set").click();
    h.run();
    assert_eq!(stored(&h, 0x12), 42);
    h.get_by_label("21.0");
    assert!(
        h.state().edited.marks[0],
        "the edited map is marked in the list"
    );
    assert!(!h.state().edited.marks[1]);

    h.get_by_label("Percent").click();
    h.run();
    h.get_by_label("+5.0");
    assert_eq!(h.get_all_by_label("0.0").count(), 3, "0 elsewhere");
    h.get_by_label("Difference").click();
    h.run();
    h.get_by_label("+1.0");
    assert_eq!(h.get_all_by_label("0.0").count(), 3);
    h.get_by_label("Values").click();
    h.run();
    h.get_by_label("21.0");
    // the pictures, the stock faint behind (nothing to read from them but that they draw)
    for view in ["2D", "3D"] {
        h.get_by_label(view).click();
        h.run();
        h.get_by_label("Percent").click();
        h.run();
        h.get_by_label("Values").click();
        h.run();
    }
}

/// ICA-199 on the page: a step of a map whose axis's formula uses another value is refused, the reason shown where edit
/// errors are, naming the open check, and nothing is stored: by the + button on one cell, and (ICA-137) by the + key
/// on both cells chosen, nothing kept in the edit history.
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
    choose(&mut h, "7", "9");
    assert_eq!(
        (h.state().cell, h.state().sel_end),
        (Some((0, 0)), Some((0, 1)))
    );
    typed(&mut h, Modifiers::NONE, "+");
    h.get_by_label_contains("is not edited while check ICA-54 is open");
    assert!(h.state().rom.as_ref().unwrap().changes().is_empty());
    assert!(h.state().history.entries().is_empty());
}

/// ICA-137: a rectangle chosen with a click and a Shift-click, then the page's keys: V and H interpolate (the ends
/// kept), Ctrl+I the plane (the corners kept), + and - step every cell (Page Up: ten steps), Ctrl+Z and Ctrl+Shift+Z undo
/// and redo, * sets every cell to the value in the box, Ctrl+C copies the cells with their axes and Ctrl+V pastes text
/// where its axes say. Each against the stored bytes worked out by hand.
#[test]
fn a_block_is_chosen_and_edited_with_the_keys() {
    let home = TestHome::new("maps-block");
    let mut h = opened(&home);
    h.get_by_label("Fuel").click();
    h.run();
    assert_eq!(fuel(&h), FUEL);

    // the first column, 10 / 25 / 70: V makes the middle halfway, 40
    choose(&mut h, "10", "70");
    assert_eq!(
        (h.state().cell, h.state().sel_end),
        (Some((0, 0)), Some((2, 0)))
    );
    press(&mut h, Modifiers::NONE, Key::V);
    assert_eq!(fuel(&h), [10, 13, 30, 40, 44, 60, 70, 80, 98]);
    // the middle row, 40 / 44 / 60: H makes the middle 50
    choose(&mut h, "40", "60");
    press(&mut h, Modifiers::NONE, Key::H);
    assert_eq!(fuel(&h), [10, 13, 30, 40, 50, 60, 70, 80, 98]);
    // the whole map's plane through 10, 30, 70, 98: the edges straight between them, the middle their mean (52)
    choose(&mut h, "10", "98");
    press(&mut h, Modifiers::COMMAND, Key::I);
    assert_eq!(fuel(&h), [10, 20, 30, 40, 52, 64, 70, 84, 98]);

    // every cell of the rectangle stepped: +1, +10 with Page Up, -1
    typed(&mut h, Modifiers::NONE, "+");
    assert_eq!(fuel(&h), [11, 21, 31, 41, 53, 65, 71, 85, 99]);
    press(&mut h, Modifiers::NONE, Key::PageUp);
    assert_eq!(fuel(&h), [21, 31, 41, 51, 63, 75, 81, 95, 109]);
    typed(&mut h, Modifiers::NONE, "-");
    assert_eq!(fuel(&h), [20, 30, 40, 50, 62, 74, 80, 94, 108]);
    press(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(fuel(&h), [21, 31, 41, 51, 63, 75, 81, 95, 109], "undone");
    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    assert_eq!(fuel(&h), [20, 30, 40, 50, 62, 74, 80, 94, 108], "redone");

    // the bottom row chosen from its first cell: * sets each to the value in the box (that cell's, 80)
    choose(&mut h, "80", "108");
    assert_eq!(h.state().value_text, "80");
    typed(&mut h, Modifiers::SHIFT, "*");
    assert_eq!(fuel(&h), [20, 30, 40, 50, 62, 74, 80, 80, 80]);

    // Ctrl+C (the window's copy event): the top-left 2 x 2 with its axes, as tab-separated text
    choose(&mut h, "20", "62");
    h.event(Event::Copy);
    h.step();
    let copied: Vec<&String> = h
        .output()
        .platform_output
        .commands
        .iter()
        .filter_map(|c| match c {
            egui::OutputCommand::CopyText(t) => Some(t),
            _ => None,
        })
        .collect();
    assert_eq!(copied, ["\t0\t1\n0\t20\t30\n1\t50\t62\n"]);
    h.run();
    // Ctrl+V (the window's paste event, with the clipboard's text): the values go where their axes say
    h.event(Event::Paste("\t1\t2\n2\t1\t2\n".into()));
    h.run();
    assert_eq!(fuel(&h), [20, 30, 40, 50, 62, 74, 80, 1, 2]);
    assert_eq!(
        (h.state().cell, h.state().sel_end),
        (Some((2, 1)), Some((2, 2)))
    );
    // text whose axes are not the map's: refused, saying why, nothing changed
    h.event(Event::Paste("\t5\n0\t1\n".into()));
    h.run();
    h.get_by_label_contains("Not pasted: the columns in the text (5) are not the map's (0, 1, 2)");
    // two cells are not enough to interpolate between
    press(&mut h, Modifiers::NONE, Key::H);
    h.get_by_label_contains("at least three cells");
    assert_eq!(fuel(&h), [20, 30, 40, 50, 62, 74, 80, 1, 2]);
    let rom = h.state().rom.as_ref().unwrap();
    assert_eq!(rom.changes(), vec![0x18..0x21], "only the fuel map changed");
}

/// ICA-137: the edit history on the page. Three steps (the first and third of the same cell): taking back the first
/// alone is refused, saying why; the second is taken back alone; Undo all is one more edit, undone with Ctrl+Z; a value
/// past the limits typed for a rectangle is refused as a whole and kept nowhere.
#[test]
fn the_history_undoes_and_takes_one_edit_back() {
    let home = TestHome::new("maps-history");
    let mut h = opened(&home);
    h.get_by_label("Spark").click();
    h.run();
    let spark = |h: &Harness<'_, Maps>| -> [u8; 4] {
        h.state().rom.as_ref().unwrap().bytes()[0x10..0x14]
            .try_into()
            .unwrap()
    };
    h.get_by_label("10.0").click();
    h.run();
    typed(&mut h, Modifiers::NONE, "+");
    h.get_by_label("20.0").click();
    h.run();
    typed(&mut h, Modifiers::NONE, "+");
    h.get_by_label("10.5").click();
    h.run();
    typed(&mut h, Modifiers::NONE, "+");
    assert_eq!(spark(&h), [22, 30, 41, 50]);
    assert_eq!(h.state().history.entries().len(), 3);

    h.get_by_label("Revert #1").click();
    h.run();
    h.get_by_label_contains("is not taken back alone: a later edit");
    assert_eq!(spark(&h), [22, 30, 41, 50]);
    h.get_by_label("Revert #2").click();
    h.run();
    assert_eq!(spark(&h), [22, 30, 40, 50], "the second alone taken back");
    press(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(spark(&h), [22, 30, 41, 50]);
    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    assert_eq!(spark(&h), [22, 30, 40, 50]);

    h.get_by_label("Undo all").click();
    h.run();
    assert!(h.state().rom.as_ref().unwrap().changes().is_empty());
    press(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(spark(&h), [22, 30, 40, 50], "Undo all undone");
    assert_eq!(h.state().history.entries().len(), 4);

    // 45 deg typed for the whole map is past its limit (40): refused for every cell, nothing stored or kept
    choose(&mut h, "11.0", "25.0");
    let value = h.get_by(|n| n.role() == Role::TextInput && n.value().as_deref() == Some("11.0"));
    value.focus();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    value.type_text("45");
    h.key_press(Key::Enter);
    h.run();
    h.get_by_label_contains("outside the definition's limits");
    h.get_by_label_contains("nothing was changed");
    assert_eq!(spark(&h), [22, 30, 40, 50]);
    assert_eq!(h.state().history.entries().len(), 4);
}

/// ICA-143 on the page: an image with the simulated vehicle's calibration ID planted in it, opened while that vehicle is
/// connected, is said to hold it, naming the vehicle, with the offset, size and CRC-32 and the family unknown; another
/// image holds none of its IDs. The calibrations kept for it are the scratch home's (the state folder's `sim`), made up.
#[test]
fn the_image_line_says_whose_calibration_it_is() {
    let home = TestHome::new("maps-identity");
    let sim = home.dir.join("state/icarus/sim");
    std::fs::create_dir_all(&sim).unwrap();
    std::fs::write(
        sim.join("calibrations.toml"),
        "[[calibration]]\nfirst_seen = \"2026-11-29 14:30:05\"\nlast_seen = \"2026-11-30 08:10:41\"\n\n\
         [[calibration.module]]\nmodule = \"7E8\"\nids = [\"ICARUS-SIM-CAL01\"]\n",
    )
    .unwrap();
    let mut h = opened(&home);
    h.get_by_label_contains("Image: 48 bytes (0x30), CRC-32 ");
    h.get_by_label_contains("ECU family: unknown");
    h.get_by_label_contains(
        "not known here (the image is not in a vehicle's folder and no vehicle is connected)",
    );
    let mut img = vec![0u8; 0x30];
    img[0x26..0x2E].copy_from_slice(b"MADEUP12");
    let other = home.dir.join("other.bin");
    std::fs::write(&other, &img).unwrap();
    let mut img = std::fs::read(home.dir.join("stock.bin")).unwrap();
    img.resize(0x40, 0);
    img[0x2E..0x3E].copy_from_slice(b"ICARUS-SIM-CAL01");
    let with = home.dir.join("with.bin");
    std::fs::write(&with, &img).unwrap();
    h.state_mut().vin = Some(icarus_obd::sim::VIN.into());
    h.state_mut().bin_path = with.display().to_string();
    h.get_by_label("Open").click();
    h.run();
    h.get_by_label_contains(&format!(
        "To the vehicle connected, the simulated vehicle ({}): holds this vehicle's calibration ID ICARUS-SIM-CAL01 \
         (reported by 7E8) at 0x2E",
        icarus_obd::sim::VIN
    ));
    h.get_by_label_contains("only the ID is compared, not the rest of the file");
    h.state_mut().bin_path = other.display().to_string();
    h.get_by_label("Open").click();
    h.run();
    h.get_by_label_contains(
        "none of this vehicle's calibration IDs (ICARUS-SIM-CAL01) is in the file as text",
    );
}

/// ICA-138's done: the status line is on the page before anything is open, and once a definition and an image are open
/// it says the checksums (none known for this definition), the edits (none, then one map's byte as it is made), and the
/// warning that one map of the definition is not edited while ICA-54 is open (ICA-199). A checksum description that
/// lists none (comments only) is unknown, not "OK: 0 known".
#[test]
fn the_status_line_shows() {
    let home = TestHome::new("maps-status");
    let mut h = page(Maps::empty());
    h.run();
    h.get_by_label("Nothing open: a definition and an image, then Open.");
    let mut h = opened(&home);
    h.get_by_label_contains("Checksums unknown for this definition");
    h.get_by_label_contains(" · no edits · ");
    h.get_by_label_contains(
        "Warnings: 1 map(s) in the definition not edited while check ICA-54 is open (ICA-199)",
    );
    h.get_by_label("Spark").click();
    h.run();
    h.get_by_label("10.0").click();
    h.run();
    h.get_by_label("+").click();
    h.run();
    h.get_by_label_contains(" · 1 map(s) edited, 1 byte(s) in 1 place(s) · ");
    // undone: the summary follows the history
    press(&mut h, Modifiers::COMMAND, Key::Z);
    h.get_by_label_contains(" · no edits · ");

    std::fs::write(
        icarus_core::checksum::file_for(&home.dir.join("test.xdf")),
        "# made up: no checksum described yet\n",
    )
    .unwrap();
    h.get_by_label("Open").click();
    h.run();
    assert!(h.query_by_label_contains("Checksums OK").is_none());
    h.get_by_label_contains("Checksums unknown for this definition");
}

/// ICA-138 on the page: a definition with a category (Spark under Ignition) shows that heading at the Tuning level
/// and holds the four untagged maps back, counted; Expert shows them under Other. Spark marked a favorite is kept in
/// the sidecar beside the definition (in the scratch home), by its id, and the favorites filter shows it alone. A
/// definition with no category at all shows, at Tuning, that its maps are held back and how to see them.
#[test]
fn categories_levels_and_favorites_on_the_page() {
    let home = TestHome::new("maps-tree");
    let def = home.dir.join("test.xdf");
    std::fs::write(
        &def,
        DEF.replace(
            "<deftitle>Test ECU</deftitle>",
            "<deftitle>Test ECU</deftitle>\n    <CATEGORY index=\"0x0\" name=\"Ignition\" />",
        )
        .replace(
            "<title>Spark</title>",
            "<title>Spark</title>\n    <CATEGORYMEM index=\"0\" category=\"1\" />",
        ),
    )
    .unwrap();
    std::fs::write(home.dir.join("stock.bin"), vec![0u8; 0x30]).unwrap();
    let mut maps = Maps::empty();
    maps.def_path = def.display().to_string();
    maps.bin_path = home.dir.join("stock.bin").display().to_string();
    let mut h = page(maps);
    h.get_by_label("Open").click();
    h.run();
    h.get_by_label("Ignition (1)");
    assert!(h.query_by_label("Other (4)").is_none());
    h.get_by_label_contains("1 shown; 4 more at Expert");
    h.get_by_label("Spark").click();
    h.run();
    h.get_by_label("Favorite").click();
    h.run();
    assert_eq!(
        h.state().favorites,
        [icarus_core::sidecar::Favorite {
            id: Some(1),
            title: "Spark".into()
        }]
    );
    let side = std::fs::read_to_string(home.dir.join("test.xdf.sidecar.toml")).unwrap();
    assert!(
        side.contains("favorites = [{ id = 1, title = \"Spark\" }]"),
        "{side}"
    );

    h.get_by_label("Expert").click();
    h.run();
    assert!(h.state().expert);
    h.get_by_label("Other (4)").click();
    h.run();
    h.get_by_label("Fuel");
    h.get_by_label("favorites").click();
    h.run();
    h.get_by_label_contains("1 shown");
    assert!(h.query_by_label("Fuel").is_none());
    assert!(h.query_by_label("Other (1)").is_none() && h.query_by_label("Other (4)").is_none());
    h.get_by_label("Ignition (1)");

    // the test definition as it is, with no category: at Tuning, a plain note, not an empty list alone
    h.get_by_label("favorites").click();
    h.run();
    std::fs::write(&def, DEF).unwrap();
    h.state_mut().expert = false;
    h.get_by_label("Open").click();
    h.run();
    h.get_by_label("5 map(s) have no category: choose Expert to see them.");
}

/// A single value opens at its only cell in the frame it is chosen: its value box, never "Click a cell" first.
#[test]
fn a_single_value_opens_at_its_cell_at_once() {
    let home = TestHome::new("maps-constant");
    let mut h = opened(&home);
    h.get_by_label("Load scale").click();
    h.step();
    assert!(h.query_by_label("Click a cell to change it.").is_none());
    assert_eq!(h.state().cell, Some((0, 0)));
    let shown = h.state().value_text.clone();
    assert_eq!(shown.parse::<f64>().ok(), Some(2.0));
    h.get_by(|n| n.role() == Role::TextInput && n.value().as_deref() == Some(shown.as_str()));
}

/// ICA-137: a rectangle chosen by dragging across the cells, from the cell pressed to the one let go over.
#[test]
fn a_rectangle_is_chosen_by_dragging() {
    let home = TestHome::new("maps-drag");
    let mut h = opened(&home);
    h.get_by_label("Fuel").click();
    h.run();
    let from = h.get_by_label("13").rect().center();
    let to = h.get_by_label("98").rect().center();
    h.drag_at(from);
    h.run();
    h.hover_at(to);
    h.run();
    h.drop_at(to);
    h.run();
    assert_eq!(
        (h.state().cell, h.state().sel_end),
        (Some((0, 1)), Some((2, 2)))
    );
    assert_eq!(h.state().value_text, "13");
    typed(&mut h, Modifiers::NONE, "-");
    assert_eq!(fuel(&h), [10, 12, 29, 25, 43, 59, 70, 79, 97]);
}

/// The value box keeps a cell's value in full behind its rounded text (a quarter-step trim shown at no decimals: 10.75,
/// 10.75, 10.0 shown as 11, 11, 10): * copies the first cell's 10.75, not 11, leaving that cell as it is; Enter on the
/// box untouched changes nothing; typing -5 into the box types, it does not step the cells; and a paste of 11, 11, 11
/// writes all three, saying how many changed.
#[test]
fn the_value_box_keeps_a_cells_value_in_full() {
    let home = TestHome::new("maps-exact");
    let mut h = opened(&home);
    h.get_by_label("Trim").click();
    h.run();
    let trim = |h: &Harness<'_, Maps>| -> [u8; 3] {
        h.state().rom.as_ref().unwrap().bytes()[0x22..0x25]
            .try_into()
            .unwrap()
    };
    h.get_all_by_label("11").next().unwrap().click();
    h.run();
    h.get_by_label("10").click_modifiers(Modifiers::SHIFT);
    h.run();
    assert_eq!(
        (h.state().cell, h.state().sel_end),
        (Some((0, 0)), Some((0, 2)))
    );
    assert_eq!(h.state().value_text, "11");
    typed(&mut h, Modifiers::SHIFT, "*");
    assert_eq!(
        trim(&h),
        [43, 43, 43],
        "10.75 copied, the first cell as it was"
    );
    assert_eq!(h.state().history.entries().len(), 1);

    let value = h.get_by(|n| n.role() == Role::TextInput && n.value().as_deref() == Some("11"));
    value.focus();
    h.key_press(Key::Enter);
    h.run();
    assert_eq!(trim(&h), [43, 43, 43], "Enter on the box untouched");
    assert_eq!(h.state().history.entries().len(), 1, "nothing to keep");

    let value = h.get_by(|n| n.role() == Role::TextInput && n.value().as_deref() == Some("11"));
    value.focus();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    value.type_text("-5");
    h.run();
    assert_eq!(h.state().value_text, "-5");
    assert_eq!(trim(&h), [43, 43, 43], "typed into the box, not stepped");
    // out of the box again (Escape): the page's keys and paste are the page's
    h.key_press(Key::Escape);
    h.run();

    h.event(Event::Paste("\t0\t1\t2\n0\t11\t11\t11\n".into()));
    h.run();
    assert_eq!(trim(&h), [44, 44, 44], "all three are 11 now");
    h.get_by_label_contains("Pasted 3 cell(s) where their axes say: 3 changed, 0 already held");
}

/// ICA-142 on the page, Imperial chosen: a map kept in km/h ("kph") shows mph, its axis kept in °C ("degC") shows °F;
/// 70 typed and Enter stores the nearest km/h the cell holds (113: 70 mph is 112.65 km/h), and the edit history says
/// both units. Ctrl+C copies the definition's own units, and that text pasted back changes no cell. Metric chosen
/// again, the cells and the value box are in km/h.
#[test]
fn map_values_are_shown_and_typed_in_the_units_chosen() {
    let home = TestHome::new("maps-units");
    let mut h = with_speed_limit(&home);
    h.state_mut().customary = Some(true);
    h.get_by_label("Speed limit").click();
    h.run();
    h.get_by_label("140");
    h.get_by_label("194");
    h.get_by_label("62.1");
    h.get_by_label_contains("values in mph (kept in kph); columns in °F");
    h.get_by_label("69.6").click();
    h.run();
    assert_eq!(h.state().value_text, "69.6");

    let value = h.get_by(|n| n.role() == Role::TextInput && n.value().as_deref() == Some("69.6"));
    value.focus();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    value.type_text("70");
    h.key_press(Key::Enter);
    h.run();
    assert_eq!(stored(&h, 0x27), 113, "the nearest km/h the cell holds");
    assert_eq!(h.state().value_text, "70.2");
    h.get_by_label_contains(
        "Speed limit: set to 70.0 mph (112.7 km/h), 1 cell(s): 69.6 mph (112 km/h) -> 70.2 mph (113 km/h)",
    );
    // the status line (ICA-138) counts maps and bytes: no values, so nothing in it to convert
    h.get_by_label_contains(" · 1 map(s) edited, 1 byte(s) in 1 place(s) · ");

    // copied in the definition's units and pasted back: no cell changes, nothing kept in the history
    h.key_press(Key::Escape);
    h.run();
    choose(&mut h, "62.1", "70.2");
    h.event(Event::Copy);
    h.step();
    let copied: Vec<String> = h
        .output()
        .platform_output
        .commands
        .iter()
        .filter_map(|c| match c {
            egui::OutputCommand::CopyText(t) => Some(t.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(copied, ["kph\t60\t90\n0\t100\t113\n"]);
    h.run();
    h.get_by_label_contains("in the definition's own units (kph)");
    let before = h.state().rom.as_ref().unwrap().bytes().to_vec();
    h.event(Event::Paste(copied[0].clone()));
    h.run();
    assert_eq!(h.state().rom.as_ref().unwrap().bytes(), &before[..]);
    assert_eq!(h.state().history.entries().len(), 1);
    h.get_by_label_contains("0 changed, 2 already held");

    // Metric: the box is filled again in km/h, never left holding mph
    h.state_mut().customary = Some(false);
    h.run();
    h.get_by_label("113");
    h.get_by_label("60");
    assert_eq!(h.state().value_text, "100");
}

/// ICA-142 review on the page, Imperial chosen: a value kept in °C (0 to 119) with its maximum as shown, 246.2 °F,
/// typed back is stored as the maximum, not refused for a float's hair, and so is "119 degC" typed in its own unit;
/// Scale % is refused while °C are shown as °F; and text pasted with no unit named is refused for a map shown
/// converted, saying which unit to name.
#[test]
fn limits_scale_and_unnamed_paste_on_the_page() {
    let home = TestHome::new("maps-units-review");
    let mut h = with_speed_limit(&home);
    h.state_mut().customary = Some(true);
    h.get_by_label("Fan on").click();
    h.run();
    assert_eq!(h.state().value_text, "158.0");
    let type_in = |h: &mut Harness<'_, Maps>, was: &str, text: &str| {
        let value = h.get_by(|n| n.role() == Role::TextInput && n.value().as_deref() == Some(was));
        value.focus();
        h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        value.type_text(text);
        h.key_press(Key::Enter);
        h.run();
    };
    type_in(&mut h, "158.0", "246.2");
    assert_eq!(stored(&h, 0x2D), 159, "the maximum, 119 °C");
    assert_eq!(h.state().value_text, "246.2");
    // typed past the maximum but shown as it (246.24 shows as 246.2): taken as the limit, and the history says so
    type_in(&mut h, "246.2", "100 degC");
    assert_eq!(stored(&h, 0x2D), 140);
    type_in(&mut h, "212.0", "246.24");
    assert_eq!(stored(&h, 0x2D), 159);
    h.get_by_label_contains("246.24 °F: taken as the limit, 119 °C");
    type_in(&mut h, "246.2", "100 degC");
    assert_eq!(stored(&h, 0x2D), 140);
    type_in(&mut h, "212.0", "119 degC");
    assert_eq!(stored(&h, 0x2D), 159, "119 typed in its own unit");
    // past the maximum by more than the last digit shown: refused, the limits said in °F too
    type_in(&mut h, "246.2", "246.4");
    assert_eq!(stored(&h, 0x2D), 159);
    h.get_by_label_contains("(the limits in °F: 32.0 to 246.2)");
    // a percentage of °C shown as °F: 110 typed (not Entered: that would set it), then Scale %
    assert_eq!(
        h.state().value_text,
        "246.2",
        "the box follows the cell after a refusal"
    );
    let value = h.get_by(|n| n.role() == Role::TextInput && n.value().as_deref() == Some("246.2"));
    value.focus();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    value.type_text("110");
    h.key_press(Key::Escape);
    h.run();
    assert_eq!(h.state().value_text, "110");
    let before = h.state().history.entries().len();
    h.get_by_label("Scale %").click();
    h.run();
    h.get_by_label_contains("scale works on the definition's °C values: switch to Metric to scale");
    assert_eq!(h.state().history.entries().len(), before);

    // Set on an untouched box whose cell is stored past the maximum (119.02 °C, shown as 246.2 °F): refused, as with
    // metric shown, never moved quietly to the limit
    h.get_by_label("Fan off").click();
    h.run();
    for customary in [true, false] {
        h.state_mut().customary = Some(customary);
        h.run();
        let shown = if customary { "246.2" } else { "119.0" };
        assert_eq!(h.state().value_text, shown);
        let value =
            h.get_by(|n| n.role() == Role::TextInput && n.value().as_deref() == Some(shown));
        value.focus();
        h.key_press(Key::Enter);
        h.run();
        assert_eq!(stored(&h, 0x2E), 251, "customary {customary}");
        h.get_by_label_contains("119.02 is outside the definition's limits (0 to 119)");
        h.key_press(Key::Escape);
        h.run();
    }
    h.state_mut().customary = Some(true);
    h.run();

    // a grid pasted with no unit named, for the map in kph shown as mph
    h.get_by_label("Speed limit").click();
    h.run();
    h.key_press(Key::Escape);
    h.event(Event::Paste("\t60\t90\n0\t60\t70\n".into()));
    h.run();
    h.get_by_label_contains("name the unit: kph");
    assert_eq!(stored(&h, 0x26), 100);
}

/// ICA-149: Raw shows each cell's stored number, decimal and hex, beside its value.
#[test]
fn raw_shows_the_stored_number_beside_each_value() {
    let home = TestHome::new("maps-raw");
    let mut h = opened(&home);
    h.get_by_label("Spark").click();
    h.run();
    assert!(h.query_by_label_contains("20 / 0x14").is_none());
    h.get_by_label("Raw").click();
    h.run();
    // 10.0 degrees is stored as 20 (half a degree a step)
    assert!(h.query_by_label_contains("20 / 0x14").is_some());
    assert!(h.query_by_label_contains("30 / 0x1E").is_some());
}

/// ICA-149: an image opened with no definition at all: its bytes, Find and the candidate maps, all read only.
#[test]
fn an_image_with_no_definition_opens_for_looking_into() {
    let home = TestHome::new("maps-hex");
    let mut img: Vec<u8> = (0..0x200u32).map(|i| (i * 37 % 251) as u8).collect();
    img[0x100..0x105].copy_from_slice(&[10, 20, 30, 40, 50]);
    img[0x105..0x109].copy_from_slice(&[1, 2, 3, 4]);
    for r in 0..4 {
        for c in 0..5 {
            img[0x109 + r * 5 + c] = 100 + (r * 7 + c * 5) as u8;
        }
    }
    let image = home.dir.join("x.bin");
    std::fs::write(&image, &img).unwrap();
    let mut maps = Maps::empty();
    maps.bin_path = image.display().to_string();
    let mut h = page(maps);
    h.get_by_label("Open").click();
    h.run();
    assert!(h.state().rom.is_some(), "{}", h.state().note);
    h.get_by_label_contains("Bytes, Find and candidate maps")
        .click();
    h.run();
    h.get_by_label("Find candidate maps").click();
    // the search runs on its own thread: wait for it
    for _ in 0..400 {
        h.run();
        if h.state().hex.candidates.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let (list, _) = h.state().hex.candidates.clone().expect("a list");
    assert!(list.iter().any(|c| c.data == 0x109), "{list:?}");
    assert_eq!(std::fs::read(&image).unwrap(), img, "nothing written");
}

/// ICA-156: a backup's EEPROM and immobilizer area is secret: the Maps page refuses it, whether it is opened from the
/// vault or as a copy kept anywhere else, as the image or as the image to compare with, and stays closed.
#[test]
fn the_page_refuses_a_backups_eeprom() {
    let home = TestHome::new("maps-secret");
    let dump: Vec<u8> = (0..64u8)
        .map(|i| i.wrapping_mul(7).wrapping_add(1))
        .collect();
    let (a, b) = (home.dir.join("e1.bin"), home.dir.join("e2.bin"));
    std::fs::write(&a, &dump).unwrap();
    std::fs::write(&b, &dump).unwrap();
    let st = icarus_obd::backup::import_in(
        &icarus_obd::backup::library(),
        &icarus_obd::backup::Import {
            label: "spare".into(),
            tool: "fixture-tool".into(),
            tool_version: None,
            parts: vec![
                (icarus_obd::backup::Part::Eeprom, a.clone()),
                (icarus_obd::backup::Part::Eeprom, b),
            ],
            identity: Default::default(),
        },
    )
    .unwrap();
    assert!(!st.verified, "no main flash: unverified, but kept");
    let kept = icarus_obd::backup::library().join("spare/eeprom-1.secret");
    for secret in [kept, a] {
        let mut h = opened(&home);
        h.state_mut().bin_path = secret.display().to_string();
        h.get_by_label("Open").click();
        h.run();
        assert!(h.state().rom.is_none(), "{}", h.state().note);
        assert!(h.state().note.contains("secret"), "{}", h.state().note);
        let mut h = opened(&home);
        h.state_mut().cmp_path = secret.display().to_string();
        h.get_by_label("Open").click();
        h.run();
        assert!(h.state().rom.is_none(), "{}", h.state().note);
    }
}

/// ICA-150: the drive overlay on a map: the last recording's points counted in each cell, with an edit to a cell the
/// drive never visited flagged; labeled as a table-level preview.
#[test]
fn the_drive_overlay_shows_hit_counts_and_flags_an_edit_nothing_visited() {
    let home = TestHome::new("maps-drive");
    let table = r#"  <XDFTABLE uniqueid="0x7">
    <title>Drive spark by load</title>
    <XDFAXIS id="x"><EMBEDDEDDATA mmedaddress="0x26" mmedelementsizebits="8" mmedcolcount="2" /><indexcount>2</indexcount>
      <units>rpm</units><decimalpl>0</decimalpl><MATH equation="X*100"><VAR id="X" /></MATH></XDFAXIS>
    <XDFAXIS id="y"><EMBEDDEDDATA mmedaddress="0x28" mmedelementsizebits="8" mmedrowcount="2" /><indexcount>2</indexcount>
      <units>%</units><decimalpl>0</decimalpl><MATH equation="X"><VAR id="X" /></MATH></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x2A" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="2" />
      <decimalpl>0</decimalpl></XDFAXIS>
  </XDFTABLE>
"#;
    let def = DEF.replace("</XDFFORMAT>", &format!("{table}</XDFFORMAT>"));
    let mut h = opened_with(
        &home,
        &def,
        &[(0x26, &[10, 20]), (0x28, &[20, 60]), (0x2A, &[1, 2, 3, 4])],
    );
    let log = home.dir.join("drive.csv");
    std::fs::write(
        &log,
        "time_s,\"Engine speed [rpm]\",\"Engine load [%]\"\n0,1000,20\n1,1000,22\n2,2000,60\n3,1000,5\n",
    )
    .unwrap();
    let mut last = super::find::LastLog::of("drive.csv", &[]);
    last.path = Some(log);
    h.state_mut().last_log = Some(last);
    h.get_by_label("Drive spark by load").click();
    h.run();
    h.get_by_label("Drive overlay").click();
    h.run();
    h.get_by_label_contains("not an engine simulation");
    // row 20 / column 1000 has three points (one of them below the first row, held there); row 20 / column 2000 none
    assert_eq!(h.query_all_by_label_contains("3 pts").count(), 1);
    // a flag about the axes (no cell) is a label on the page
    h.get_by_label_contains("Outside the axes");
    assert_eq!(h.query_all_by_label_contains("0 pts").count(), 2);
    // an edit of the cell nothing visited (row 20, column 2000): flagged on the page
    let mut edited = h.state().rom.as_ref().unwrap().bytes().to_vec();
    edited[0x2B] = 9;
    h.state_mut()
        .rom
        .as_mut()
        .unwrap()
        .load_edits(&edited)
        .unwrap();
    h.run();
    h.run();
    h.get_by_label_contains("4 points on the map");
    // the flag about the unvisited edited cell is in the overlay's notes for that cell (row 20, column 2000), which is
    // what its red outline and hover text come from
    let notes = h
        .state()
        .look
        .drive
        .as_ref()
        .and_then(|d| d.notes())
        .expect("the overlay is on");
    assert!(notes[0][1][0].contains("Never visited"), "{notes:?}");
}

/// ICA-145: the live trace on a map: with the window's live readings given, the cell in use carries the cursor, and it
/// moves (the old one becoming the trail) as engine speed and load do; with no readings the cursor is gone.
#[test]
fn the_live_trace_marks_the_cell_in_use_and_follows_the_readings() {
    let home = TestHome::new("maps-trace");
    let table = r#"  <XDFTABLE uniqueid="0x7">
    <title>Drive spark by load</title>
    <XDFAXIS id="x"><EMBEDDEDDATA mmedaddress="0x26" mmedelementsizebits="8" mmedcolcount="2" /><indexcount>2</indexcount>
      <units>rpm</units><decimalpl>0</decimalpl><MATH equation="X*100"><VAR id="X" /></MATH></XDFAXIS>
    <XDFAXIS id="y"><EMBEDDEDDATA mmedaddress="0x28" mmedelementsizebits="8" mmedrowcount="2" /><indexcount>2</indexcount>
      <units>%</units><decimalpl>0</decimalpl><MATH equation="X"><VAR id="X" /></MATH></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x2A" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="2" />
      <decimalpl>0</decimalpl></XDFAXIS>
  </XDFTABLE>
"#;
    let def = DEF.replace("</XDFFORMAT>", &format!("{table}</XDFFORMAT>"));
    let mut h = opened_with(
        &home,
        &def,
        &[(0x26, &[10, 20]), (0x28, &[20, 60]), (0x2A, &[1, 2, 3, 4])],
    );
    h.get_by_label("Drive spark by load").click();
    h.run();
    assert_eq!(h.query_all_by_label_contains("\u{2022} live").count(), 0);
    h.state_mut().look.trace_on = true;
    // idling: 1,050 rpm, 22 % load: the first row, first column
    h.state_mut().look.live = [(0x0C, 1050.0), (0x04, 22.0)].into();
    h.run_steps(3);
    h.get_by_label_contains("Following engine speed across, engine load down");
    assert_eq!(h.query_all_by_label_contains("\u{2022} live").count(), 1);
    assert_eq!(h.state().look.trace.now(), Some((0, 0)));
    // revved and loaded: the second row, second column; the first cell is the trail
    h.state_mut().look.live = [(0x0C, 1900.0), (0x04, 55.0)].into();
    h.run_steps(3);
    assert_eq!(h.state().look.trace.now(), Some((1, 1)));
    assert_eq!(h.state().look.trace.age((0, 0)), Some(0));
    // no readings: the cursor goes, and the page says what it waits for
    h.state_mut().look.live = Default::default();
    h.run_steps(3);
    assert_eq!(h.state().look.trace.now(), None);
    h.get_by_label_contains("Waiting for live values");
}

/// ICA-145 review: a percent axis that is not engine load (throttle) gets no cursor, whatever the readings, and the
/// page says why; a trail from another loaded definition is not kept.
#[test]
fn a_throttle_table_gets_no_live_cursor() {
    let home = TestHome::new("maps-trace-throttle");
    let table = r#"  <XDFTABLE uniqueid="0x7">
    <title>Throttle follower</title>
    <XDFAXIS id="x"><EMBEDDEDDATA mmedaddress="0x26" mmedelementsizebits="8" mmedcolcount="2" /><indexcount>2</indexcount>
      <units>rpm</units><decimalpl>0</decimalpl><MATH equation="X*100"><VAR id="X" /></MATH></XDFAXIS>
    <XDFAXIS id="y"><EMBEDDEDDATA mmedaddress="0x28" mmedelementsizebits="8" mmedrowcount="2" /><indexcount>2</indexcount>
      <units>%</units><decimalpl>0</decimalpl><MATH equation="X"><VAR id="X" /></MATH></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x2A" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="2" />
      <decimalpl>0</decimalpl></XDFAXIS>
  </XDFTABLE>
"#;
    let def = DEF.replace("</XDFFORMAT>", &format!("{table}</XDFFORMAT>"));
    let mut h = opened_with(
        &home,
        &def,
        &[(0x26, &[10, 20]), (0x28, &[20, 60]), (0x2A, &[1, 2, 3, 4])],
    );
    h.get_by_label("Throttle follower").click();
    h.run();
    h.state_mut().look.trace_on = true;
    h.state_mut().look.live = [(0x0C, 1050.0), (0x04, 22.0)].into();
    h.run_steps(3);
    assert_eq!(h.state().look.trace.now(), None);
    h.get_by_label_contains("No live value follows these axes");
    assert_eq!(h.query_all_by_label_contains("\u{2022} live").count(), 0);
}

/// ICA-280: Spark on stored columns (1000 and 2000 rpm at 0x2A), and another image where they are 2000 and 3000 rpm and
/// its values 10 30 / 20 50 deg (mine takes 40 at most), read through the panel under the map. Every byte of the edit is
/// checked: at my breakpoints the column below their range holds their first (marked), Copy it here is one edit and
/// Ctrl+Z takes it back; with its axes the breakpoints come too and 50 is held at 40, both numbers shown; only the
/// chosen cells; and a map in another unit is refused with the reason.
#[test]
fn a_map_is_copied_from_another_image_on_the_page() {
    let home = TestHome::new("maps-copy");
    let def = DEF.replacen(
        r#"<XDFAXIS id="x" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>"#,
        r#"<XDFAXIS id="x">
      <EMBEDDEDDATA mmedaddress="0x2A" mmedelementsizebits="8" mmedcolcount="2" />
      <indexcount>2</indexcount><units>rpm</units><decimalpl>0</decimalpl>
      <MATH equation="X*100"><VAR id="X" /></MATH></XDFAXIS>"#,
        1,
    );
    let mut h = opened_with(&home, &def, &[(0x2A, &[10, 20])]);
    let mut other = h.state().rom.as_ref().unwrap().bytes().to_vec();
    other[0x2A..0x2C].copy_from_slice(&[20, 30]);
    other[0x10..0x14].copy_from_slice(&[20, 60, 40, 100]);
    let from = home.dir.join("other.bin");
    std::fs::write(&from, &other).unwrap();
    let bytes = |h: &Harness<'_, Maps>| -> ([u8; 4], [u8; 2]) {
        let b = h.state().rom.as_ref().unwrap().bytes();
        (
            b[0x10..0x14].try_into().unwrap(),
            b[0x2A..0x2C].try_into().unwrap(),
        )
    };
    const STOCK: ([u8; 4], [u8; 2]) = ([20, 30, 40, 50], [10, 20]);

    h.get_by_label("Spark").click();
    h.run();
    h.get_by_label("Copy this map from another image").click();
    h.run();
    h.get_by_label("Read it").click();
    h.run();
    h.get_by_label("Name the image to copy from.");
    h.state_mut().copy.image = from.display().to_string();
    h.get_by_label("Read it").click();
    h.run();
    h.get_by_label("Their map: Spark");
    h.get_by_label_contains("2 outside their range, held at its edge");
    assert_eq!(bytes(&h), STOCK, "a preview writes nothing");
    h.get_by_label("Copy it here").click();
    h.run();
    assert_eq!(bytes(&h), ([20, 20, 40, 40], [10, 20]));
    assert_eq!(h.state().history.entries().len(), 1);
    h.get_by_label_contains("\"Spark\" copied from \"Spark\", read at my breakpoints");
    press(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(bytes(&h), STOCK);

    h.get_by_label("With its axes").click();
    h.run();
    h.get_by_label("40.0 (theirs 50.0)");
    h.get_by_label("Copy it here").click();
    h.run();
    assert_eq!(bytes(&h), ([20, 60, 40, 80], [20, 30]));
    assert_eq!(h.state().history.entries().len(), 1);
    press(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(bytes(&h), STOCK, "axes and values undone together");

    // the map's own cell, not the preview's (Theirs has no 25.0)
    h.get_by_label("At my breakpoints").click();
    h.run();
    h.get_by_label("Theirs").click();
    h.run();
    h.get_by_label("25.0").click();
    h.run();
    h.get_by_label("Only the chosen cells").click();
    h.run();
    h.get_by_label("Copy it here").click();
    h.run();
    assert_eq!(bytes(&h), ([20, 30, 40, 40], [10, 20]));

    let search = h.get_by_role_and_label(Role::TextInput, "Search their maps");
    search.focus();
    search.type_text("fue");
    h.run();
    h.get_all_by_label("Fuel").last().unwrap().click();
    h.run();
    h.get_by_label("Their map: Fuel");
    h.get_by_label_contains("not the same unit");
}
