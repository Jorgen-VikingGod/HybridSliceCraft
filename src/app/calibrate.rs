//! The small dialog in front of calibration prints that try a range of values: where the
//! range starts and ends, the step, and the speed or frequency the piece prints at.

use super::theme::*;
use super::*;
use crate::shapes::CalTest;
use egui::RichText;

impl App {
    /// Opens the dialog for a test, with a range that suits the chosen printer.
    pub fn ask_calibration(&mut self, test: CalTest) {
        self.cal_setup = Some(test.setup(&self.fdm_printer));
    }

    pub fn calibration_window(&mut self, ui: &mut egui::Ui) {
        use craft_ui::sections::DialogRole;
        let Some(setup) = self.cal_setup.as_mut() else { return };
        let mut open = true;
        let (unit, decimals, most) = setup.test.unit();
        let (speed, freq) = setup.test.needs();
        let buttons = vec![button("Put on the plate", DialogRole::Accept, true)];
        let answer = dialog(ui, setup.test.title(), &mut open, 380.0, buttons, |ui| {
            ui.label(RichText::new(crate::i18n::tr("Choose the values to try. Each step of the piece prints with the next value; the note on the plate says which is which.")).small().color(ui_dim()));
            let field = |ui: &mut egui::Ui, v: &mut f32, unit: &str, decimals: usize| {
                let suffix = if unit.is_empty() { String::new() } else { format!(" {unit}") };
                ui.add(egui::DragValue::new(v).range(0.0..=1000.0).speed(10f32.powi(-(decimals as i32)).max(0.001)).max_decimals(decimals).suffix(suffix));
            };
            egui::Grid::new("calibration_grid").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
                ui.label(crate::i18n::tr("From"));
                field(ui, &mut setup.start, unit, decimals);
                ui.end_row();
                ui.label(crate::i18n::tr("To"));
                field(ui, &mut setup.end, unit, decimals);
                ui.end_row();
                ui.label(crate::i18n::tr("Step"));
                field(ui, &mut setup.step, unit, decimals);
                ui.end_row();
                if speed {
                    ui.label(crate::i18n::tr("Print speed"));
                    field(ui, &mut setup.speed, "mm/s", 0);
                    ui.end_row();
                }
                if freq {
                    ui.label(crate::i18n::tr("Shaper frequency"));
                    field(ui, &mut setup.freq, "Hz", 0);
                    ui.end_row();
                }
            });
            let n = setup.values().len();
            let text = crate::i18n::tr("{n} steps, at most {most}.").replace("{n}", &n.to_string()).replace("{most}", &most.to_string());
            ui.label(RichText::new(text).small().color(ui_dim()));
        });
        if answer == Answer::Picked(0) {
            let c = setup.build();
            self.cal_setup = None;
            self.apply_calibration(c);
            return;
        }
        if !open {
            self.cal_setup = None;
        }
    }
}
