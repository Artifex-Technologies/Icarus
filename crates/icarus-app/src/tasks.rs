//! The Tasks home (ICA-144), at the Tuning level: the common jobs as tasks, each in plain words. The definition-free
//! tasks work today; the definition tasks appear only when a recipe whose SHA-256 I verified matches the ECU
//! (`icarus_core::tasks`); a task that would write stays grayed with each missing condition said. The page itself
//! sends nothing: it hands back the task that was pressed and the window decides what that does.

use crate::card;
use eframe::egui::{self, RichText};
use icarus_core::tasks::{self, State, TaskKind};
use yggdrasil_ui::theme;

#[derive(Default)]
pub struct TasksPage {
    /// The verified recipe for the connected ECU, when there is one (none: no definition task is offered).
    pub recipe: Option<tasks::Recipe>,
    /// The task whose read is under way.
    pub running: Option<TaskKind>,
    /// What the last task said, in lines.
    pub said: Option<(TaskKind, Vec<String>)>,
}

impl TasksPage {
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
                let on = (!reads || connected) && self.running.is_none();
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(on, egui::Button::new(e.kind.title()))
                        .clicked()
                    {
                        pressed = Some(e.kind);
                    }
                    ui.label(e.kind.about());
                    if reads && !connected {
                        ui.colored_label(pal.amber, "Connect to your vehicle first.");
                    }
                });
            }
        });
        if self.recipe.is_none() {
            ui.label(
                RichText::new(
                    "The window does not load recipes yet, and none is verified for this ECU, so the tuning wizards (rev limiter, speed limiter, speedometer, fuel trims, compare, back to stock) are not offered.",
                )
                .weak(),
            );
            ui.add_space(6.0);
        }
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
}
