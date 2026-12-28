//! What Icarus found in a drive, to be named (ICA-73): the proposals `icarus obd dbc` kept, on the Modules page. The name I
//! type is the confirmation; the value then goes into the module-data set it was read with, through the rules
//! `icarus data confirm` keeps (`icarus_obd::ownset`). No vehicle is needed for it, and nothing is asked of one.

use eframe::egui::{self, RichText};
use icarus_obd::labels::{self, Proposal};
use icarus_obd::ownset::{self, Confirm};
use std::collections::HashMap;
use yggdrasil_ui::theme::Palette;

/// A finding shown: the list it is kept in, its number there and what it is.
struct Finding {
    store: String,
    n: usize,
    p: Proposal,
}

#[derive(Default)]
pub struct Findings {
    /// Read when the card is first shown, again after each naming and with "Look again".
    read: Option<Vec<Finding>>,
    /// Why a list could not be read.
    unread: Vec<String>,
    /// How many are only to read: about a frame on the bus, or not made from a set.
    others: usize,
    /// The names being typed, by list and number.
    names: HashMap<(String, usize), String>,
    said: Option<Result<String, String>>,
}

impl Findings {
    fn look(&mut self) {
        let (mut found, mut unread, mut others) = (Vec::new(), Vec::new(), 0);
        if let Some(dir) = labels::proposals_dir() {
            for store in labels::names_in(&dir) {
                match labels::load_in(&dir, &store) {
                    Err(why) => unread.push(why),
                    Ok(all) => {
                        for (i, p) in all.into_iter().enumerate() {
                            if p.status != labels::UNVERIFIED {
                                continue;
                            }
                            if p.set.is_empty() || p.field().is_err() {
                                others += 1;
                                continue;
                            }
                            found.push(Finding {
                                store: store.clone(),
                                n: i + 1,
                                p,
                            });
                        }
                    }
                }
            }
        }
        // each set's together, in the order they are kept
        found.sort_by(|a, b| a.p.set.cmp(&b.p.set));
        (self.read, self.unread, self.others) = (Some(found), unread, others);
    }

    /// Keeps finding `i` under the name typed for it.
    fn keep(&mut self, i: usize, today: &str) {
        let Some(f) = self.read.as_ref().and_then(|r| r.get(i)) else {
            return;
        };
        let key = (f.store.clone(), f.n);
        let name = self.names.get(&key).cloned().unwrap_or_default();
        let done = (|| {
            let root = icarus_obd::moddata::user_dir().ok_or("no config folder")?;
            let dir = labels::proposals_dir().ok_or("no state folder with proposals")?;
            let c = Confirm {
                set: &f.p.set,
                store: &f.store,
                n: f.n,
                shown: Some(&f.p),
                name: &name,
                id: None,
            };
            ownset::confirm(&root, &dir, &icarus_obd::moddata::checked_ids, &c, today)
        })();
        self.said = Some(done.map(|(_, n)| {
            format!(
                "\"{}\" is in the set {}. Read module data and the next recording read it. It is not checked yet: compare it \
                 with a gauge you trust first.",
                name.trim(),
                n.set
            )
        }));
        if matches!(self.said, Some(Ok(_))) {
            self.names.remove(&key);
        }
        self.look();
    }

    /// The card's inside. `guest`: a guest session keeps nothing, so nothing can be named.
    pub fn show(&mut self, ui: &mut egui::Ui, pal: &Palette, guest: bool) {
        if self.read.is_none() {
            self.look();
        }
        let found = self.read.as_deref().unwrap_or_default();
        ui.label(RichText::new("Values Icarus found by itself in a drive (icarus obd dbc). Each is a guess: when you know what one is, type its name to keep it. It then reads with the vehicle's other module data. Nothing is written to the vehicle.").weak());
        let mut again = false;
        match &self.said {
            Some(Ok(s)) => {
                ui.label(s);
            }
            Some(Err(s)) => {
                ui.colored_label(pal.amber, s);
            }
            None => {}
        }
        for u in &self.unread {
            ui.colored_label(pal.amber, u);
        }
        if guest {
            ui.label("A guest session keeps nothing, a name included.");
        }
        ui.horizontal(|ui| {
            again = ui.button("Look again").clicked();
            if self.others > 0 {
                ui.label(
                    RichText::new(format!(
                        "{} more only to read (icarus data proposals)",
                        self.others
                    ))
                    .small()
                    .weak(),
                );
            }
        });
        let mut keep = None;
        let mut set = "";
        egui::CollapsingHeader::new(format!("{} to name", found.len()))
            .id_salt("findings")
            .show(ui, |ui| {
                for (i, f) in found.iter().enumerate() {
                    if f.p.set != set {
                        set = &f.p.set;
                        ui.label(RichText::new(format!("In the set {set}")).strong());
                    }
                    ui.label(what(&f.p));
                    for e in &f.p.evidence {
                        ui.label(RichText::new(e).small().weak());
                    }
                    ui.label(RichText::new(&f.p.place).small().weak());
                    let name = self.names.entry((f.store.clone(), f.n)).or_default();
                    ui.horizontal(|ui| {
                        ui.add_enabled(
                            !guest,
                            egui::TextEdit::singleline(name)
                                .id_salt(("finding", &f.store, f.n))
                                .hint_text("its name"),
                        );
                        if ui
                            .add_enabled(
                                !guest && !name.trim().is_empty(),
                                egui::Button::new("Keep under this name"),
                            )
                            .clicked()
                        {
                            keep = Some(i);
                        }
                    });
                    ui.add_space(6.0);
                }
            });
        if let Some(i) = keep {
            self.keep(i, &icarus_obd::drive::today());
        } else if again {
            self.said = None;
            self.look();
        }
    }
}

/// What a finding is thought to be, in words: "Looks like engine speed (rpm)".
fn what(p: &Proposal) -> String {
    let unit = match p.unit.as_str() {
        "" => String::new(),
        u => format!(" ({u})"),
    };
    let sure = if p.ambiguous {
        ", or something that moves like it"
    } else {
        ""
    };
    format!("Looks like {}{unit}{sure}", p.what)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TestHome;
    use egui_kittest::{kittest::Queryable, Harness};

    /// A made-up set with one unnamed answer of two bytes, and four proposals: two to name (one past the answer's end), a
    /// frame on the bus, and one its drive no longer makes.
    fn home(tag: &str) -> TestHome {
        let home = TestHome::new(tag);
        let set = icarus_obd::moddata::user_dir().unwrap().join("truck");
        std::fs::create_dir_all(&set).unwrap();
        std::fs::write(
            set.join("set.toml"),
            "format = 1\nname = \"truck\"\nmake = \"toyota\"\n\n[source]\nfrom = \"bus capture\"\nfile = \"made-up.log\"\n\
             attribution = \"made up for a test\"\n",
        )
        .unwrap();
        std::fs::write(
            set.join("7E0.toml"),
            "format = 1\n\n[module]\nname = \"engine\"\ntx = 0x7E0\nrx = 0x7E8\n\n[[request]]\nservice = 0x22\n\
             ident = 0x1234\nmin_len = 2\nsample = \"62 12 34 5A 7B\"\n",
        )
        .unwrap();
        let dir = labels::proposals_dir().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let one = |place: &str, set: &str, status: &str| {
            format!(
                "[[proposal]]\nplace = \"{place}\"\nset = \"{set}\"\nwhat = \"coolant temperature\"\nsource = \"a drive\"\n\
                 scaling = \"x-40\"\nunit = \"°C\"\nevidence = [\"moved with it\"]\nstatus = \"{status}\"\n\n"
            )
        };
        let all = [
            one("7E0 22 1234 byte 1", "truck", labels::UNVERIFIED),
            one("7E0 22 1234 byte 0", "truck", labels::DROPPED),
            one("CAN 1A0 byte 3", "", labels::UNVERIFIED),
            one("7E0 22 1234 byte 7", "truck", labels::UNVERIFIED),
        ];
        std::fs::write(dir.join("latest.toml"), all.concat()).unwrap();
        home
    }

    fn window(guest: bool) -> Harness<'static, Findings> {
        let pal = yggdrasil_ui::theme::palette(true);
        Harness::builder().with_size([900.0, 900.0]).build_ui_state(
            move |ui, f: &mut Findings| f.show(ui, &pal, guest),
            Findings::default(),
        )
    }

    /// ICA-73's done: a finding named in the window is in the set, read as the proposal says, and no longer listed; one that
    /// cannot be kept says why and stays; nothing is kept without a name.
    #[test]
    fn a_finding_is_kept_under_the_name_typed_in_the_window() {
        let _home = home("ica73-name");
        let mut w = window(false);
        w.run();
        assert_eq!(w.state().others, 1, "the frame on the bus");
        w.get_by_label("2 to name").click();
        w.run();
        let numbers = |w: &Harness<Findings>| -> Vec<usize> {
            let r = w.state().read.as_ref().unwrap();
            r.iter().map(|f| f.n).collect()
        };
        assert_eq!(numbers(&w), [1, 4], "not the one no longer made");
        // no name: the button is there and does nothing
        w.get_all_by_label("Keep under this name")
            .next()
            .unwrap()
            .click();
        w.run();
        assert!(w.state().said.is_none());
        w.state_mut()
            .names
            .insert(("latest".into(), 1), "Engine heat".into());
        w.run();
        w.get_all_by_label("Keep under this name")
            .next()
            .unwrap()
            .click();
        w.run();
        let said = w.state().said.clone().unwrap().unwrap();
        assert!(
            said.contains("\"Engine heat\" is in the set truck"),
            "{said}"
        );
        assert_eq!(numbers(&w), [4]);
        let set = icarus_obd::moddata::user_dir().unwrap().join("truck");
        let (_, modules, _) = icarus_obd::moddata::read_dir(&set).unwrap();
        let v = modules[0].requests[0].values.last().unwrap();
        assert_eq!(
            (v.name.as_str(), v.byte, v.bits, v.add, v.unit.as_str()),
            ("Engine heat", 1, 8, -40.0, "°C")
        );
        // past the end of the answer: refused, said, and still there
        w.state_mut()
            .names
            .insert(("latest".into(), 4), "Nothing".into());
        w.run();
        w.get_by_label("Keep under this name").click();
        w.run();
        let why = w.state().said.clone().unwrap().unwrap_err();
        assert!(why.contains("knows 2 byte(s)"), "{why}");
        assert_eq!(numbers(&w), [4]);
    }

    /// Changed on disk since it was shown (a drive read again in a terminal): not confirmed as something else.
    #[test]
    fn a_finding_that_changed_since_it_was_shown_is_not_kept() {
        let _home = home("ica73-changed");
        let mut f = Findings::default();
        f.look();
        let file = labels::proposals_dir().unwrap().join("latest.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text.replacen("coolant", "oil", 1)).unwrap();
        f.names.insert(("latest".into(), 1), "Coolant".into());
        f.keep(0, "2026-12-28");
        let why = f.said.clone().unwrap().unwrap_err();
        assert!(why.contains("another one now"), "{why}");
        assert_eq!(f.read.as_ref().unwrap()[0].p.what, "oil temperature");
    }

    #[test]
    fn a_guest_session_names_nothing() {
        let _home = home("ica73-guest");
        let mut w = window(true);
        w.run();
        w.get_by_label("2 to name").click();
        w.state_mut()
            .names
            .insert(("latest".into(), 1), "Engine heat".into());
        w.run();
        w.get_all_by_label("Keep under this name")
            .next()
            .unwrap()
            .click();
        w.run();
        assert!(w.state().said.is_none());
        assert_eq!(w.state().read.as_ref().unwrap().len(), 2);
    }
}
