//! The "Add printer from library" dialog: makers, models and nozzles found in an installed
//! OrcaSlicer or Bambu Studio, and bringing one printer in with its filaments and print settings.

use super::theme::*;
use super::*;
use crate::library::{self, Machine, Source};
use egui::RichText;

/// What the dialog has found and what is chosen in it. The folders are looked for when the
/// dialog first opens, a maker's printers when the maker is chosen.
#[derive(Default)]
pub struct LibraryPicker {
    pub sources: Option<Vec<Source>>,
    pub source: usize,
    pub vendors: Vec<String>,
    pub vendor: String,
    pub machines: Vec<Machine>,
    pub search: String,
    pub chosen: Option<usize>,
}

impl LibraryPicker {
    fn pick_source(&mut self, i: usize) {
        self.source = i;
        self.vendors = self.sources.as_ref().and_then(|s| s.get(i)).map(library::vendors).unwrap_or_default();
        let first = self.vendors.first().cloned().unwrap_or_default();
        self.pick_vendor(first);
    }

    fn pick_vendor(&mut self, vendor: String) {
        self.machines = match self.sources.as_ref().and_then(|s| s.get(self.source)) {
            Some(src) if !vendor.is_empty() => library::machines(src, &vendor),
            _ => Vec::new(),
        };
        self.vendor = vendor;
        self.chosen = None;
    }

    /// A folder the person chose: used if it holds profiles. False if it doesn't.
    pub fn add_folder(&mut self, dir: &std::path::Path) -> bool {
        let Some(src) = library::source_at(dir) else { return false };
        let list = self.sources.get_or_insert_with(Vec::new);
        let at = match list.iter().position(|s| s.dir == src.dir) {
            Some(i) => i,
            None => {
                list.push(src);
                list.len() - 1
            }
        };
        self.pick_source(at);
        true
    }
}

/// Whether a printer row matches what was typed in the search field: every word somewhere.
fn matches(m: &Machine, search: &str) -> bool {
    let hay = format!("{} {}", m.model, m.nozzle).to_lowercase();
    search.to_lowercase().split_whitespace().all(|w| hay.contains(w))
}

impl App {
    pub fn library_window(&mut self, ui: &mut egui::Ui) {
        use craft_ui::sections::DialogRole;
        if !self.show_library {
            return;
        }
        let lib = &mut self.library;
        if lib.sources.is_none() {
            lib.sources = Some(library::find_sources());
            lib.pick_source(0);
        }
        let ctx = ui.ctx().clone();
        let mut open = true;
        let found = lib.sources.as_ref().is_some_and(|s| !s.is_empty());
        let folder = button("Choose folder…", DialogRole::Other, true).stays_open(true).tooltip(crate::i18n::tr("Point at the profiles folder of a slicer installed somewhere else").to_string());
        // Without any profiles there is nothing to add yet: only the folder button, in the first place.
        let buttons = if found { vec![button("Add printer", DialogRole::Accept, lib.chosen.is_some()), folder] } else { vec![folder] };
        let (mut new_source, mut new_vendor) = (None, None);
        let answer = dialog(ui, "Add printer from library", &mut open, 520.0, buttons, |ui| {
            if !found {
                ui.label(crate::i18n::tr("No OrcaSlicer or Bambu Studio was found on this computer. If one is installed somewhere else, for example as an AppImage, choose its profiles folder."));
                return;
            }
            ui.label(RichText::new(crate::i18n::tr("Printers from a slicer installed on this computer. The printer comes in with the filaments and print settings made for it.")).small().color(ui_dim()));
            let sources = lib.sources.as_deref().unwrap_or_default();
            egui::Grid::new("library_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                if sources.len() > 1 {
                    ui.label(crate::i18n::tr("From"));
                    egui::ComboBox::from_id_salt("library_source").selected_text(sources[lib.source].label.clone()).show_ui(ui, |ui| {
                        for (i, s) in sources.iter().enumerate() {
                            if ui.selectable_label(i == lib.source, &s.label).on_hover_text(s.dir.display().to_string()).clicked() {
                                new_source = Some(i);
                            }
                        }
                    });
                    ui.end_row();
                }
                ui.label(crate::i18n::tr("Maker"));
                egui::ComboBox::from_id_salt("library_vendor").selected_text(lib.vendor.clone()).width(260.0).height(400.0).show_ui(ui, |ui| {
                    for v in &lib.vendors {
                        if ui.selectable_label(*v == lib.vendor, v).clicked() {
                            new_vendor = Some(v.clone());
                        }
                    }
                });
                ui.end_row();
                ui.label(crate::i18n::tr("Search"));
                ui.add(egui::TextEdit::singleline(&mut lib.search).hint_text(crate::i18n::tr("Model or nozzle")).desired_width(260.0));
                ui.end_row();
            });
            ui.add_space(4.0);
            egui::ScrollArea::vertical().max_height(320.0).auto_shrink([false, true]).show(ui, |ui| {
                let mut shown = 0;
                for (i, m) in lib.machines.iter().enumerate() {
                    if !matches(m, &lib.search) {
                        continue;
                    }
                    shown += 1;
                    let text = format!("{}  ·  {} mm {}", m.model, m.nozzle, crate::i18n::tr("nozzle"));
                    if ui.selectable_label(lib.chosen == Some(i), text).on_hover_text(&m.preset).clicked() {
                        lib.chosen = Some(i);
                    }
                }
                if shown == 0 {
                    ui.label(RichText::new(crate::i18n::tr("No printers match.")).color(ui_dim()));
                }
            });
        });
        if let Some(i) = new_source {
            lib.pick_source(i);
        }
        if let Some(v) = new_vendor {
            lib.pick_vendor(v);
        }
        match answer {
            Answer::Picked(0) if found => {
                let src = lib.sources.as_ref().and_then(|s| s.get(lib.source)).cloned();
                let m = lib.chosen.and_then(|i| lib.machines.get(i)).cloned();
                if let (Some(src), Some(m)) = (src, m) {
                    let imp = library::import(&src, &lib.vendor, &m.preset);
                    if imp.printers.is_empty() {
                        self.import_notes = Some(imp.notes);
                    } else {
                        self.take_imported(&ctx, imp);
                        open = false;
                    }
                }
            }
            Answer::Picked(_) => {
                let dialog = craft_dialogs::FileDialog::folder().title("Choose the profiles folder of a slicer");
                self.dialogs.ask(dialog, dialogs::Pick::LibraryFolder);
            }
            _ => {}
        }
        self.show_library = open;
    }

    pub(super) fn library_folder_from(&mut self, ctx: &egui::Context, dir: &std::path::Path) {
        if !self.library.add_folder(dir) {
            self.toast(ctx, ToastKind::Bad, crate::i18n::tr("No printer profiles were found in that folder.").to_string());
        }
    }
}
