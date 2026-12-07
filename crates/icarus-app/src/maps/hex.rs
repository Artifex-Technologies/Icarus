//! The Maps page's way into an image (ICA-149): the image's bytes with go-to-address, each defined element's span shaded
//! and each byte changed against stock marked; Find for a run of numbers; copies of the chosen map; and the Candidates
//! list (places that look like maps, found by `icarus_core::hunt`). Read only: nothing here edits the image. A
//! candidate becomes a definition only when it is saved as a new XDF.

use eframe::egui::{self, text::LayoutJob, Color32, FontId, RichText, TextFormat};
use icarus_core::def::{Definition, Kind};
use icarus_core::hunt::{self, Candidate, Hunt, Proposal, Search};
use icarus_core::rom::Rom;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};

const ROW: usize = 16;
const ROWS: usize = 24;

/// A candidate search running on its own thread (it can take a while on a big image): its control, its answer.
struct Job {
    hunt: Arc<Hunt>,
    done: mpsc::Receiver<Found>,
    /// A diff of two images rather than a search of one.
    diff: bool,
}

enum Found {
    Maps(Vec<Candidate>),
    Diff(Proposal),
}

impl Drop for Job {
    fn drop(&mut self) {
        // a page closed or an image replaced: the thread stops at its next check
        self.hunt.cancel();
    }
}

impl Job {
    fn start(rom: &[u8], cmp: Option<&[u8]>) -> Job {
        let hunt = Arc::new(Hunt::default());
        let (tx, done) = mpsc::channel();
        let (h, a) = (hunt.clone(), rom.to_vec());
        let b = cmp.map(<[u8]>::to_vec);
        std::thread::spawn(move || {
            let _ = tx.send(match b {
                Some(b) => Found::Diff(hunt::propose_with(&a, &b, 8, &h)),
                None => Found::Maps(hunt::find_maps_with(&a, &h)),
            });
        });
        Job {
            hunt,
            done,
            diff: cmp.is_some(),
        }
    }
}

#[derive(Default)]
pub(crate) struct HexView {
    /// The first byte shown (a multiple of `ROW`).
    pub(crate) start: usize,
    goto: String,
    find: String,
    cell_bits: u8,
    /// 0 both byte orders, 1 big-endian, 2 little-endian.
    order: u8,
    tolerance: String,
    /// What the last Find or copies search found: a line of words, and the offsets.
    said: String,
    hits: Vec<usize>,
    pub(super) candidates: Option<(Vec<Candidate>, &'static str)>,
    xdf_path: String,
    xdf_note: String,
    job: Option<Job>,
}

/// A color for the element at index `i`: the golden ratio around the hue wheel, so neighbors differ.
fn shade(i: usize) -> Color32 {
    let h = (i as f32 * 0.618_034).fract();
    let (r, g, b) = hsv(h, 0.55, 0.55);
    Color32::from_rgb(r, g, b)
}

fn hsv(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let i = (h * 6.0).floor();
    let f = h * 6.0 - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - f * s), v * (1.0 - (1.0 - f) * s));
    let (r, g, b) = match i as i32 % 6 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    ((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8)
}

fn number(s: &str) -> Option<i64> {
    let s = s.trim();
    let (neg, t) = s.strip_prefix('-').map_or((false, s), |t| (true, t));
    let n = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(h) => i64::from_str_radix(h, 16).ok()?,
        None => t.parse::<i64>().ok()?,
    };
    Some(if neg { -n } else { n })
}

impl HexView {
    pub(crate) fn new() -> HexView {
        HexView {
            cell_bits: 16,
            ..HexView::default()
        }
    }

    /// Moves the view to `at`, shown on its row.
    pub(crate) fn go(&mut self, at: usize) {
        self.start = at / ROW * ROW;
    }

    /// Find: the offsets of the numbers typed (any of the byte orders chosen), the first shown.
    fn search(&mut self, rom: &Rom) {
        let values: Option<Vec<i64>> = self.find.split_whitespace().map(number).collect();
        let Some(values) = values.filter(|v| !v.is_empty()) else {
            self.said = "Type numbers (decimal or 0x hex) separated by spaces".into();
            self.hits.clear();
            return;
        };
        let tolerance = number(&self.tolerance)
            .and_then(|t| u64::try_from(t).ok())
            .unwrap_or(0);
        let orders: &[bool] = match (self.cell_bits, self.order) {
            (8, _) | (_, 1) => &[false],
            (_, 2) => &[true],
            _ => &[false, true],
        };
        self.hits.clear();
        for le in orders {
            let found = hunt::find(
                rom.bytes(),
                &Search {
                    values: values.clone(),
                    bits: self.cell_bits,
                    le: *le,
                    tolerance,
                },
            );
            match found {
                Ok(f) => self.hits.extend(f),
                Err(e) => {
                    self.said = e;
                    self.hits.clear();
                    return;
                }
            }
        }
        self.hits.sort_unstable();
        self.hits.dedup();
        self.said = format!("{} match(es)", self.hits.len());
        if let Some(first) = self.hits.first() {
            self.go(*first);
        }
    }

    /// The panel: bytes, Find, copies of the chosen map and the candidates. `cmp` is the second image (candidates the
    /// tune changed), `chosen` the map chosen in the list.
    pub(crate) fn panel(
        &mut self,
        ui: &mut egui::Ui,
        rom: &Rom,
        def: Option<&Definition>,
        cmp: Option<&Rom>,
        chosen: Option<usize>,
    ) {
        if self.cell_bits == 0 {
            self.cell_bits = 16;
        }
        let len = rom.len();
        ui.horizontal(|ui| {
            let name = ui.label("Go to");
            let r = ui
                .add(
                    egui::TextEdit::singleline(&mut self.goto)
                        .hint_text("0x1F40")
                        .desired_width(90.0),
                )
                .labelled_by(name.id);
            if (ui.button("Go").clicked()
                || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))))
                && number(&self.goto).is_some_and(|n| n >= 0)
            {
                self.go(number(&self.goto).unwrap_or(0) as usize);
            }
            if ui.button("Earlier").clicked() {
                self.start = self.start.saturating_sub(ROW * ROWS);
            }
            if ui.button("Later").clicked() && self.start + ROW * ROWS < len {
                self.start += ROW * ROWS;
            }
            // the chosen map's own bytes
            let span = chosen.zip(def).and_then(|(i, d)| {
                let at = d.own_bytes(&d.elements[i]);
                at.iter().map(|r| r.start).min()
            });
            if ui
                .add_enabled(span.is_some(), egui::Button::new("Show the chosen map"))
                .clicked()
            {
                if let Some(s) = span {
                    self.go(s);
                }
            }
            ui.label(
                RichText::new(format!(
                    "0x{:X} to 0x{:X} of 0x{:X}",
                    self.start,
                    (self.start + ROW * ROWS).min(len),
                    len
                ))
                .weak(),
            );
        });
        // the bytes: the shading is the element whose numbers take the byte, amber text is a byte changed against stock
        let bytes = hunt::hex_bytes(rom.bytes(), rom.original(), def, self.start, ROW * ROWS);
        let font = FontId::monospace(12.0);
        for (row, chunk) in bytes.chunks(ROW).enumerate() {
            let mut job = LayoutJob::default();
            let plain = TextFormat {
                font_id: font.clone(),
                color: Color32::GRAY,
                ..Default::default()
            };
            job.append(
                &format!("{:06X}  ", self.start + row * ROW),
                0.0,
                plain.clone(),
            );
            for b in chunk {
                let fmt = TextFormat {
                    font_id: font.clone(),
                    color: if b.changed {
                        Color32::from_rgb(255, 190, 60)
                    } else {
                        Color32::WHITE
                    },
                    background: b.owner.map_or(Color32::TRANSPARENT, shade),
                    ..Default::default()
                };
                job.append(&format!("{:02X}", b.value), 0.0, fmt);
                job.append(" ", 0.0, plain.clone());
            }
            ui.label(job);
        }
        if def.is_some_and(|d| !d.elements.is_empty()) {
            ui.label(
                RichText::new("Shaded: the bytes a defined map's numbers take, one color a map. Amber: changed against stock.")
                    .small()
                    .weak(),
            );
        }
        ui.separator();
        // Find
        ui.horizontal(|ui| {
            ui.label("Find numbers");
            ui.add(
                egui::TextEdit::singleline(&mut self.find)
                    .hint_text("800 1600 0x960")
                    .desired_width(180.0),
            );
            egui::ComboBox::from_id_salt("hex cell")
                .selected_text(format!("u{}", self.cell_bits))
                .width(60.0)
                .show_ui(ui, |ui| {
                    for b in [8u8, 16, 32] {
                        ui.selectable_value(&mut self.cell_bits, b, format!("u{b}"));
                    }
                })
                .response
                .accessible_name("Cell size in bits");
            egui::ComboBox::from_id_salt("hex order")
                .selected_text(
                    ["both orders", "big-endian", "little-endian"][self.order as usize % 3],
                )
                .width(110.0)
                .show_ui(ui, |ui| {
                    for (i, n) in ["both orders", "big-endian", "little-endian"]
                        .iter()
                        .enumerate()
                    {
                        ui.selectable_value(&mut self.order, i as u8, *n);
                    }
                })
                .response
                .accessible_name("Byte order");
            let name = ui.label("within");
            ui.add(egui::TextEdit::singleline(&mut self.tolerance).desired_width(40.0))
                .labelled_by(name.id);
            if ui.button("Find").clicked() {
                self.search(rom);
            }
            // a map kept twice: the bytes of the chosen map's cells, found again
            // (a map whose cells are strided or interleaved has bytes in its span that are not its cells: no block)
            let block = chosen
                .zip(def)
                .and_then(|(i, d)| match &d.elements[i].kind {
                    Kind::Table(t) => d.packed_block(&t.z),
                    Kind::Constant(z) => d.packed_block(z),
                    Kind::Flag(_) => None,
                });
            if ui
                .add_enabled(
                    block.is_some(),
                    egui::Button::new("Find copies of this map"),
                )
                .on_disabled_hover_text(
                    "Needs a chosen table or constant whose cells are one packed block (not strided or interleaved)",
                )
                .clicked()
            {
                if let Some(b) = block {
                    self.hits = hunt::copies(rom.bytes(), b.clone());
                    self.said = format!(
                        "{} copy(ies) of the {} bytes at 0x{:X}",
                        self.hits.len(),
                        b.len(),
                        b.start
                    );
                    if let Some(first) = self.hits.first() {
                        self.go(*first);
                    }
                }
            }
        });
        if !self.said.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(&self.said).small());
                let mut goto = None;
                for h in self.hits.iter().take(24) {
                    if ui.small_button(format!("0x{h:X}")).clicked() {
                        goto = Some(*h);
                    }
                }
                if self.hits.len() > 24 {
                    ui.label(RichText::new(format!("and {} more", self.hits.len() - 24)).weak());
                }
                if let Some(h) = goto {
                    self.go(h);
                }
            });
        }
        ui.separator();
        self.candidates_ui(ui, rom, cmp);
    }

    /// Takes the answer of a search that has finished.
    fn poll(&mut self) {
        let Some(job) = &self.job else { return };
        let Ok(found) = job.done.try_recv() else {
            return;
        };
        let cut = job.hunt.cancelled();
        let limit = job.hunt.truncated();
        self.job = None;
        if cut {
            self.said = "Search cancelled".into();
            return;
        }
        match found {
            Found::Maps(list) => {
                self.candidates = Some((
                    list,
                    if limit {
                        "in the image (the search stopped at its work limit: some may be missing)"
                    } else {
                        "in the image"
                    },
                ));
            }
            Found::Diff(p) => {
                self.said = format!(
                    "{} changed run(s) in no candidate{}",
                    p.runs.len(),
                    p.runs
                        .iter()
                        .take(6)
                        .map(|r| format!(" 0x{:X}..0x{:X}", r.start, r.end))
                        .collect::<String>()
                );
                self.hits = p.runs.iter().map(|r| r.start).collect();
                self.candidates = Some((
                    p.maps,
                    if p.truncated {
                        "changed in the second image (the search stopped at its limit: some may be missing)"
                    } else {
                        "changed in the second image"
                    },
                ));
            }
        }
    }

    fn candidates_ui(&mut self, ui: &mut egui::Ui, rom: &Rom, cmp: Option<&Rom>) {
        self.poll();
        if let Some(job) = &self.job {
            let (done, total) = (
                job.hunt.done.load(Ordering::Relaxed),
                job.hunt.total.load(Ordering::Relaxed),
            );
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!(
                    "Searching{}: {}%",
                    if job.diff { " both images" } else { "" },
                    (done * 100).checked_div(total).unwrap_or(0).min(100)
                ));
                if ui.button("Cancel").clicked() {
                    job.hunt.cancel();
                }
            });
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        } else {
            ui.horizontal(|ui| {
                if ui
                    .button("Find candidate maps")
                    .on_hover_text("Rising breakpoints followed by a block of smooth cells: guesses to look at, never edited")
                    .clicked()
                {
                    self.job = Some(Job::start(rom.bytes(), None));
                }
                if let Some(c) = cmp.filter(|c| c.len() == rom.len()) {
                    if ui
                        .button("Candidates the second image changed")
                        .on_hover_text("Candidate maps (of either image) where the second image differs, with the changed runs in none")
                        .clicked()
                    {
                        self.job = Some(Job::start(rom.bytes(), Some(c.bytes())));
                    }
                }
            });
        }
        let Some((list, what)) = self.candidates.take() else {
            return;
        };
        ui.label(
            RichText::new(format!(
                "{} candidate map(s) {what} (guesses, read only)",
                list.len()
            ))
            .small(),
        );
        let mut goto = None;
        egui::ScrollArea::vertical()
            .id_salt("candidates")
            .max_height(140.0)
            .show(ui, |ui| {
                for c in list.iter().take(500) {
                    ui.horizontal(|ui| {
                        if ui.small_button("Go").clicked() {
                            goto = Some(c.span().start);
                        }
                        ui.label(
                            RichText::new(format!(
                                "{}  columns at 0x{:X} (x{}){}",
                                c.name(),
                                c.x.offset,
                                c.x.count,
                                c.y.map_or(String::new(), |y| format!(
                                    ", rows at 0x{:X} (x{})",
                                    y.offset, y.count
                                ))
                            ))
                            .small(),
                        );
                    });
                }
            });
        if let Some(a) = goto {
            self.go(a);
        }
        // saving them as a new XDF: the only way a candidate becomes a definition
        let list_len = list.len();
        ui.horizontal(|ui| {
            ui.label("Save as XDF");
            ui.add(
                egui::TextEdit::singleline(&mut self.xdf_path)
                    .hint_text("a new file, e.g. candidates.xdf")
                    .desired_width(300.0),
            );
            if ui
                .add_enabled(list_len > 0 && !self.xdf_path.trim().is_empty(), egui::Button::new("Save"))
                .clicked()
            {
                {
                    let def = hunt::to_definition("Candidate maps", &list, rom.len());
                    self.xdf_note = match icarus_core::xdf::save(
                        &def,
                        &[],
                        std::path::Path::new(self.xdf_path.trim()),
                        false,
                    ) {
                        Ok(()) => format!("Saved {list_len} candidate(s): open it as the definition to look at them"),
                        Err(e) => e,
                    };
                }
            }
        });
        if !self.xdf_note.is_empty() {
            ui.label(RichText::new(&self.xdf_note).small());
        }
        self.candidates = Some((list, what));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_numbers_read_decimal_and_hex() {
        assert_eq!(number("800"), Some(800));
        assert_eq!(number(" 0x960 "), Some(0x960));
        assert_eq!(number("-3"), Some(-3));
        assert_eq!(number("zz"), None);
    }

    #[test]
    fn find_goes_to_the_first_match_in_the_order_asked() {
        let mut img = vec![0u8; 0x400];
        img[0x123..0x127].copy_from_slice(&[0x03, 0x20, 0x06, 0x40]);
        let rom = Rom::new(img);
        let mut h = HexView::new();
        h.find = "800 1600".into();
        h.order = 1;
        h.search(&rom);
        assert_eq!(h.hits, [0x123]);
        assert_eq!(h.start, 0x120);
        h.order = 2;
        h.search(&rom);
        assert!(h.hits.is_empty());
    }

    #[test]
    fn a_number_the_cell_cannot_hold_says_so() {
        let rom = Rom::new(vec![0u8; 0x100]);
        let mut h = HexView::new();
        h.find = "70000".into();
        h.cell_bits = 16;
        h.search(&rom);
        assert!(h.hits.is_empty());
        assert!(h.said.contains("70000"), "{}", h.said);
        h.cell_bits = 8;
        h.find = "-1".into();
        h.search(&rom);
        assert!(h.said.contains("-1"), "{}", h.said);
    }

    #[test]
    fn a_search_runs_off_the_ui_thread_and_can_be_cancelled() {
        let img: Vec<u8> = (0..(1usize << 18)).map(|i| i as u8).collect();
        let mut h = HexView::new();
        h.job = Some(Job::start(&img, None));
        // cancelled at once: the answer is dropped, not shown
        h.job.as_ref().unwrap().hunt.cancel();
        for _ in 0..2000 {
            h.poll();
            if h.job.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(h.job.is_none());
        assert!(h.candidates.is_none());
        assert_eq!(h.said, "Search cancelled");
    }
}
