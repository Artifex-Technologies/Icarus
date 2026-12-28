//! One card for a live value (ICA-279), the same on Live data and Trail gauges: its name, a large number, its unit, and the
//! last minutes as a small filled line with the latest reading marked and dashed lines at the amber and red limits. The
//! line is scaled to the value's usual range, so a steady idle looks steady; a reading outside it widens the scale. Which
//! cards are shown and their order are the vehicle's (`icarus_obd::garage::cards`). Nothing is asked of the vehicle here.

use crate::gauges::{self, Level};
use eframe::egui::{self, vec2, Color32, CornerRadius, Margin, Pos2, RichText, Sense, Stroke};
use std::collections::VecDeque;
use yggdrasil_ui::theme;

/// The readings of a value, oldest first: seconds, and the value in the vehicle's units.
pub type History = VecDeque<(f64, f64)>;

/// How long readings are kept for the line, in seconds, and how many at most.
pub const KEEP_S: f64 = 180.0;
const KEEP_MOST: usize = 4000;

/// Adds a reading and drops those too old for the line. A clock that starts again (a new connection) starts the line again.
pub fn keep(h: &mut History, at: f64, value: f64) {
    if h.back().is_some_and(|b| at < b.0) {
        h.clear();
    }
    h.push_back((at, value));
    while h.len() > KEEP_MOST || h.front().is_some_and(|f| at - f.0 > KEEP_S) {
        h.pop_front();
    }
}

/// The range a value usually moves in, in the vehicle's units; None: not known for it.
fn usual(pid: u8, unit: &str) -> Option<(f64, f64)> {
    Some(match pid {
        0x0C => (0.0, 6000.0),
        0x0D => (0.0, 130.0),
        0x05 => (0.0, 130.0),
        0x5C => (0.0, 150.0),
        0x0F => (-20.0, 90.0),
        0x46 => (-30.0, 50.0),
        0x06..=0x09 | 0x55..=0x58 => (-25.0, 25.0),
        0x2D => (-100.0, 100.0),
        0x0B => (0.0, 105.0),
        0x33 => (60.0, 105.0),
        0x0E => (-10.0, 50.0),
        0x10 => (0.0, 200.0),
        0x42 => (10.0, 16.0),
        0x44 => (0.7, 1.3),
        0x61 | 0x62 => (-25.0, 100.0),
        _ if unit == "%" => (0.0, 100.0),
        _ => return None,
    })
}

/// The scale a value's line is drawn in: its usual range, widened to hold every reading kept. With no usual range, its
/// own lowest and highest with at least a fifth of the value between them, so that noise is not drawn as a swing.
pub fn scale(pid: u8, unit: &str, h: Option<&History>) -> (f64, f64) {
    let own = h.and_then(gauges::range);
    match (usual(pid, unit), own) {
        (Some((a, b)), Some((lo, hi))) => (a.min(lo), b.max(hi)),
        (Some(u), None) => u,
        (None, Some((lo, hi))) => {
            let mid = (lo + hi) / 2.0;
            let half = ((hi - lo) / 2.0).max(mid.abs() * 0.1);
            let half = if half > 0.0 { half } else { 1.0 };
            (mid - half, mid + half)
        }
        (None, None) => (0.0, 1.0),
    }
}

/// The limits to draw across the line: those of the value's gauge that lie inside its scale.
fn limits(pid: u8, (lo, hi): (f64, f64)) -> Vec<(f64, Level)> {
    let Some(g) = gauges::GAUGES.iter().find(|g| g.pid == pid) else {
        return vec![];
    };
    [
        (g.low_act, Level::Act),
        (g.low_watch, Level::Watch),
        (g.high_watch, Level::Watch),
        (g.high_act, Level::Act),
    ]
    .into_iter()
    .filter_map(|(v, l)| v.filter(|v| (lo..=hi).contains(v)).map(|v| (v, l)))
    .collect()
}

/// At most two points per pixel column pair, the lowest and the highest in it, so a short spike is never left out.
fn thin(h: &History, columns: usize) -> Vec<(f64, f64)> {
    let columns = columns.max(1);
    if h.len() <= columns * 2 {
        return h.iter().copied().collect();
    }
    let (t0, t1) = (h[0].0, h[h.len() - 1].0);
    let column =
        |t: f64| (((t - t0) / (t1 - t0).max(1e-9) * columns as f64) as usize).min(columns - 1);
    let mut out = Vec::with_capacity(columns * 2 + 1);
    let mut i = 0;
    while i < h.len() {
        let c = column(h[i].0);
        let (mut lo, mut hi) = (i, i);
        while i < h.len() && column(h[i].0) == c {
            if h[i].1 < h[lo].1 {
                lo = i;
            }
            if h[i].1 > h[hi].1 {
                hi = i;
            }
            i += 1;
        }
        out.push(h[lo.min(hi)]);
        if lo != hi {
            out.push(h[lo.max(hi)]);
        }
    }
    let last = h[h.len() - 1];
    if out.last() != Some(&last) {
        out.push(last);
    }
    out
}

/// The line of a value's readings: filled under it, the latest marked, the limits dashed.
pub fn line(
    ui: &mut egui::Ui,
    pal: &theme::Palette,
    h: &History,
    (lo, hi): (f64, f64),
    limits: &[(f64, Level)],
    height: f32,
) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, CornerRadius::same(4), pal.bg);
    let y = |v: f64| {
        rect.bottom() - 4.0 - ((v - lo) / (hi - lo).max(1e-12)) as f32 * (rect.height() - 8.0)
    };
    for (v, l) in limits {
        let color = level_color(pal, *l).gamma_multiply(0.7);
        let ends = [
            Pos2::new(rect.left(), y(*v)),
            Pos2::new(rect.right(), y(*v)),
        ];
        p.extend(egui::Shape::dashed_line(
            &ends,
            Stroke::new(1.0, color),
            5.0,
            4.0,
        ));
    }
    if h.len() < 2 {
        return;
    }
    let (t0, t1) = (h[0].0, h[h.len() - 1].0);
    let right = rect.right() - 5.0; // room for the mark
    let pts: Vec<Pos2> = thin(h, (rect.width() / 2.0) as usize)
        .into_iter()
        .map(|(t, v)| {
            let x = rect.left() + ((t - t0) / (t1 - t0).max(1e-9)) as f32 * (right - rect.left());
            Pos2::new(x, y(v))
        })
        .collect();
    let mut fill = egui::Mesh::default();
    let tint = pal.accent.gamma_multiply(0.18);
    for (i, q) in pts.iter().enumerate() {
        fill.colored_vertex(*q, tint);
        fill.colored_vertex(Pos2::new(q.x, rect.bottom()), tint);
        if i > 0 {
            let b = (i * 2) as u32;
            fill.add_triangle(b - 2, b - 1, b);
            fill.add_triangle(b - 1, b, b + 1);
        }
    }
    p.add(egui::Shape::mesh(fill));
    let end = pts[pts.len() - 1];
    p.add(egui::Shape::line(pts, Stroke::new(1.5, pal.accent)));
    p.circle_filled(end, 3.0, pal.accent);
}

/// Values drawn together in one chart (ICA-279): a title, and their standard value numbers.
pub const GROUPS: [(&str, &[u8]); 2] = [
    ("Engine", &[0x0C, 0x04, 0x11, 0x0E]),
    ("Fuel", &[0x06, 0x07, 0x08, 0x09, 0x44, 0x0A, 0x23]),
];

/// A value in a group's chart.
pub struct Series<'a> {
    pub pid: u8,
    pub raw_unit: &'static str,
    pub name: String,
    /// The value now, with its unit.
    pub now: String,
    pub history: &'a History,
}

/// The colors of a group's lines, told apart by brightness as well as hue; each line's name is in its color.
const LINES: [Color32; 7] = [
    Color32::from_rgb(0x9b, 0x7b, 0xf0),
    Color32::from_rgb(0xe8, 0x9a, 0x3c),
    Color32::from_rgb(0x3f, 0xb8, 0xa6),
    Color32::from_rgb(0xe0, 0x6a, 0x8c),
    Color32::from_rgb(0x5a, 0x9b, 0xe6),
    Color32::from_rgb(0xa8, 0xb8, 0x4a),
    Color32::from_rgb(0xb0, 0xb0, 0xb8),
];

/// One chart of several values over the same minutes, each line in its own value's usual range, with its color, name and
/// value now above it.
pub fn group(ui: &mut egui::Ui, pal: &theme::Palette, title: &str, all: &[Series]) {
    egui::Frame::new()
        .fill(pal.field)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).strong());
            ui.horizontal_wrapped(|ui| {
                for (s, color) in all.iter().zip(LINES) {
                    ui.label(
                        RichText::new(format!("{} {}", s.name, s.now))
                            .small()
                            .color(color),
                    );
                    ui.add_space(6.0);
                }
            });
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 90.0), Sense::hover());
            let p = ui.painter_at(rect);
            p.rect_filled(rect, CornerRadius::same(4), pal.bg);
            // the same minutes for all of them
            let ends = |f: fn(&History) -> Option<&(f64, f64)>| {
                all.iter().filter_map(move |s| f(s.history)).map(|x| x.0)
            };
            let t0 = ends(|h| h.front()).fold(f64::INFINITY, f64::min);
            let t1 = ends(|h| h.back()).fold(f64::NEG_INFINITY, f64::max);
            for (s, color) in all.iter().zip(LINES) {
                let (lo, hi) = scale(s.pid, s.raw_unit, Some(s.history));
                let pts: Vec<Pos2> = thin(s.history, (rect.width() / 2.0) as usize)
                    .into_iter()
                    .map(|(t, v)| {
                        Pos2::new(
                            rect.left() + ((t - t0) / (t1 - t0).max(1e-9)) as f32 * rect.width(),
                            rect.bottom()
                                - 4.0
                                - ((v - lo) / (hi - lo).max(1e-12)) as f32 * (rect.height() - 8.0),
                        )
                    })
                    .collect();
                if pts.len() > 1 {
                    p.add(egui::Shape::line(pts, Stroke::new(1.5, color)));
                }
            }
        });
}

fn level_color(pal: &theme::Palette, l: Level) -> Color32 {
    match l {
        Level::Fine => pal.text,
        Level::Watch => pal.amber,
        Level::Act => pal.red,
    }
}

/// What a card shows, already in the units chosen.
pub struct Card<'a> {
    pub pid: u8,
    pub name: String,
    pub value: String,
    pub unit: String,
    /// The value in the other unit, when both are chosen.
    pub also: Option<String>,
    pub level: Level,
    /// The value's unit as the vehicle gives it, and its readings.
    pub raw_unit: &'static str,
    pub history: Option<&'a History>,
    /// Smaller lines under it; an accented one is a correction.
    pub lines: Vec<(String, bool)>,
    pub about: String,
}

/// What a card's menu asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Earlier,
    Later,
    Hide,
}

/// Does what a card's menu asks to the cards' order.
pub fn apply(order: &mut Vec<u8>, pid: u8, act: Act) {
    let Some(i) = order.iter().position(|p| *p == pid) else {
        return;
    };
    match act {
        Act::Earlier if i > 0 => order.swap(i, i - 1),
        Act::Later if i + 1 < order.len() => order.swap(i, i + 1),
        Act::Hide => {
            order.remove(i);
        }
        _ => {}
    }
}

/// How many cards of at least `least` points fit beside each other in `width`.
pub fn per_row(width: f32, least: f32) -> usize {
    ((width / least).floor() as usize).clamp(1, 8)
}

/// Draws a card; with `menu`, one that can be moved and hidden.
pub fn show(
    ui: &mut egui::Ui,
    pal: &theme::Palette,
    c: &Card,
    size: f32,
    menu: bool,
) -> Option<Act> {
    let mut act = None;
    let color = level_color(pal, c.level);
    let edge = match c.level {
        Level::Fine => Stroke::new(1.0, pal.border),
        Level::Watch => Stroke::new(2.5, pal.amber),
        Level::Act => Stroke::new(3.0, pal.red),
    };
    egui::Frame::new()
        .fill(pal.field)
        .stroke(edge)
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let room = ui.available_width() - if menu { 28.0 } else { 0.0 };
                ui.allocate_ui_with_layout(
                    vec2(room, 18.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_width(room);
                        ui.add(egui::Label::new(RichText::new(&c.name).strong()).truncate())
                            .on_hover_text(&c.about);
                    },
                );
                if menu {
                    ui.menu_button("…", |ui| {
                        for (text, a) in [
                            ("Move earlier", Act::Earlier),
                            ("Move later", Act::Later),
                            ("Hide", Act::Hide),
                        ] {
                            if ui.button(text).clicked() {
                                act = Some(a);
                                ui.close();
                            }
                        }
                    })
                    .response
                    .on_hover_text(format!("Move or hide {}", c.name));
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new(&c.value).size(size).strong().color(color));
                ui.label(RichText::new(&c.unit).size(size * 0.4).weak());
                if let Some(a) = &c.also {
                    ui.label(RichText::new(a).size(size * 0.4).weak());
                }
            });
            let s = scale(c.pid, c.raw_unit, c.history);
            let none = History::new();
            line(
                ui,
                pal,
                c.history.unwrap_or(&none),
                s,
                &limits(c.pid, s),
                44.0,
            );
            for (text, accent) in &c.lines {
                let t = RichText::new(text).small();
                ui.label(if *accent {
                    t.color(pal.accent)
                } else {
                    t.weak()
                });
            }
        });
    act
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(v: &[f64]) -> History {
        v.iter().enumerate().map(|(i, v)| (i as f64, *v)).collect()
    }

    #[test]
    fn a_steady_value_is_drawn_in_its_usual_range() {
        // an idle that wavers by 20 rpm is not drawn as a swing over the whole card
        assert_eq!(scale(0x0C, "rpm", Some(&h(&[690.0, 710.0]))), (0.0, 6000.0));
        assert_eq!(
            scale(0x0C, "rpm", Some(&h(&[690.0, 7100.0]))),
            (0.0, 7100.0),
            "never cut off"
        );
        assert_eq!(scale(0x04, "%", None), (0.0, 100.0));
        // no usual range: at least a fifth of the value from bottom to top
        let (lo, hi) = scale(0x23, "kPa", Some(&h(&[1000.0, 1010.0])));
        assert!((hi - lo - 201.0).abs() < 1e-6, "{lo} {hi}");
        assert_eq!(scale(0x23, "kPa", Some(&h(&[0.0, 0.0]))), (-1.0, 1.0));
    }

    #[test]
    fn only_limits_inside_the_scale_are_drawn() {
        assert_eq!(
            limits(0x05, (0.0, 130.0)),
            [(110.0, Level::Watch), (118.0, Level::Act)]
        );
        assert_eq!(limits(0x42, (11.8, 16.0)).len(), 3);
        assert!(limits(0x0C, (0.0, 6000.0)).is_empty());
        assert!(limits(0x23, (0.0, 1.0)).is_empty());
    }

    #[test]
    fn a_spike_stays_in_a_line_with_many_readings() {
        let mut long: History = (0..4000).map(|i| (f64::from(i) * 0.04, 1.0)).collect();
        long[1234].1 = 9.0;
        long[3999].1 = 2.0;
        let t = thin(&long, 100);
        assert!(t.len() <= 201, "{}", t.len());
        assert!(t.iter().any(|x| x.1 == 9.0));
        assert_eq!(t.last(), Some(&long[3999]));
        assert!(t.windows(2).all(|w| w[0].0 <= w[1].0));
    }

    #[test]
    fn readings_older_than_the_line_go_and_a_new_clock_starts_it_again() {
        let mut x = History::new();
        for i in 0..400 {
            keep(&mut x, f64::from(i), 1.0);
        }
        assert_eq!((x[0].0, x.len()), (219.0, 181));
        keep(&mut x, 0.5, 2.0);
        assert_eq!(
            x,
            h(&[2.0])
                .into_iter()
                .map(|(_, v)| (0.5, v))
                .collect::<History>()
        );
    }

    #[test]
    fn cards_move_and_hide() {
        let mut o = vec![0x0C, 0x05, 0x44];
        apply(&mut o, 0x05, Act::Earlier);
        assert_eq!(o, [0x05, 0x0C, 0x44]);
        apply(&mut o, 0x05, Act::Earlier);
        apply(&mut o, 0x44, Act::Later);
        apply(&mut o, 0x99, Act::Hide);
        assert_eq!(o, [0x05, 0x0C, 0x44]);
        apply(&mut o, 0x05, Act::Later);
        apply(&mut o, 0x0C, Act::Hide);
        assert_eq!(o, [0x05, 0x44]);
        assert_eq!((per_row(1000.0, 230.0), per_row(100.0, 230.0)), (4, 1));
    }
}
