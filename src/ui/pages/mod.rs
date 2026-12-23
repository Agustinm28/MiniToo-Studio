//! The pages (§16.7–16.12).

mod claude;
mod community;
mod design;
mod faces;
mod device;
mod image;
pub(crate) mod modes;
mod screen;
mod settings;

use super::{Cx, nav, widgets as w};
use crate::ui;
use egui::{Align, Layout, Rect, Ui, UiBuilder};
use std::path::PathBuf;

#[derive(Default)]
pub struct Pages {
    image: image::State,
    screen: screen::State,
    modes: modes::State,
    studio: modes::State,
    rules: modes::State,
    claude: claude::State,
    device: device::State,
    settings: settings::State,
    community: community::State,
    design: design::State,
    faces: faces::State,
}

/// The pages of a view with a tab, with their titles. The others are inside the first one.
const TABS: [(usize, &str); 9] = [
    (ui::FACES_PAGE, "ownface.title"),
    (ui::STUDIO_PAGE, "nav.studio"),
    (ui::STORE_PAGE, "nav.store"),
    (ui::COMMUNITY_PAGE, "nav.community"),
    (ui::FAVORITES_PAGE, "faces.favorites"),
    (ui::MODES_PAGE, "nav.interactive"),
    (ui::SCREEN_PAGE, "nav.screen"),
    (ui::RULES_PAGE, "nav.rules"),
    (ui::CLAUDE_PAGE, "nav.claude"),
];

/// What the user makes, under «My faces».
const OWN: [(usize, &str, &str); 3] = [(ui::FACES_PAGE, "nav.clocks", "clock"), (ui::IMAGE_PAGE, "nav.image", "image"), (ui::DESIGN_PAGE, "nav.design", "pencil")];

impl Pages {
    /// Returns the page to go to.
    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx, page: usize) -> Option<usize> {
        let view = nav::VIEWS[nav::view_of(page)].pages;
        let tabs: Vec<_> = TABS.iter().filter(|(p, _)| view.contains(p)).collect();
        let mut rect = ui.max_rect();
        let mut go = None;
        if !tabs.is_empty() {
            let top = Rect::from_min_max(rect.min + egui::vec2(20.0, 20.0), rect.max - egui::vec2(20.0, 0.0));
            let bottom = area(ui, top, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                let own = OWN.iter().position(|o| o.0 == page);
                let current = tabs.iter().position(|t| t.0 == page).unwrap_or(0);
                let names: Vec<_> = tabs.iter().map(|t| (tr!(t.1), None)).collect();
                if let Some(i) = w::tabs(ui, &names, current) {
                    go = Some(tabs[i].0);
                }
                if let Some(own) = own {
                    let keys = OWN.iter().enumerate().map(|(i, (_, name, icon))| w::Key::new(tr!(*name)).icon(icon).flat().checked(i == own)).collect();
                    if let Some(i) = w::flow_keys(ui, None, keys, 4.0) {
                        go = Some(OWN[i].0);
                    }
                }
                ui.min_rect().bottom()
            });
            // the pages leave their own margin
            rect.min.y = bottom - 6.0;
        }
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)));
        let ui = &mut child;
        ui.shrink_clip_rect(rect);
        match page {
            ui::IMAGE_PAGE => image::show(ui, cx, &mut self.image),
            ui::SCREEN_PAGE => screen::show(ui, cx, &mut self.screen),
            ui::MODES_PAGE => modes::show(ui, cx, &mut self.modes, modes::Kind::Interactive),
            ui::STUDIO_PAGE => modes::show(ui, cx, &mut self.studio, modes::Kind::Studio),
            ui::RULES_PAGE => modes::show(ui, cx, &mut self.rules, modes::Kind::Rules),
            ui::CLAUDE_PAGE => claude::show(ui, cx, &mut self.claude),
            ui::COMMUNITY_PAGE => community::show(ui, cx, &mut self.community),
            ui::DESIGN_PAGE => design::show(ui, cx, &mut self.design),
            ui::FACES_PAGE => faces::own(ui, cx, &mut self.faces),
            ui::STORE_PAGE => faces::store(ui, cx, &mut self.faces),
            ui::FAVORITES_PAGE => faces::favorites(ui, cx, &mut self.faces),
            ui::DEVICE_PAGE => device::show(ui, cx, &mut self.device),
            _ => settings::show(ui, cx, &mut self.settings),
        }
        go
    }
}

/// A child Ui in `rect`, top-down.
pub fn area<R>(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)));
    add(&mut child)
}

/// A vertically scrolling page with 20 px margins; `max_width` limits the content.
pub fn scroll_page(ui: &mut Ui, id: &str, max_width: Option<f32>, add: impl FnOnce(&mut Ui)) {
    let full = ui.max_rect();
    let mut child = ui.new_child(UiBuilder::new().max_rect(full).layout(Layout::top_down(Align::Min)));
    egui::ScrollArea::vertical().id_salt(id).auto_shrink([false, false]).show(&mut child, |ui| {
        let w = ui.available_width();
        let inner_w = max_width.map(|m| m.min(w)).unwrap_or(w) - 40.0;
        ui.add_space(20.0);
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            ui.vertical(|ui| {
                ui.set_width(inner_w);
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 16.0);
                add(ui);
            });
        });
        ui.add_space(20.0);
    });
}

/// Opens a file dialog on another thread; `then` gets the chosen paths. Filter names are catalog
/// keys (a text that is not a key is shown as it is).
pub fn pick_files(title: &'static str, filters: &'static [(&'static str, &'static [&'static str])], multiple: bool, then: impl FnOnce(Vec<PathBuf>) + Send + 'static) {
    std::thread::spawn(move || {
        let mut d = rfd::FileDialog::new().set_title(title);
        for (name, ext) in filters {
            d = d.add_filter(tr!(*name), ext);
        }
        let files = if multiple { d.pick_files().unwrap_or_default() } else { d.pick_file().into_iter().collect() };
        if !files.is_empty() {
            then(files);
        }
    });
}

pub fn pick_folder(title: &'static str, then: impl FnOnce(PathBuf) + Send + 'static) {
    std::thread::spawn(move || {
        if let Some(dir) = rfd::FileDialog::new().set_title(title).pick_folder() {
            then(dir);
        }
    });
}

/// Image file filters for [`pick_files`] (names are catalog keys).
pub const IMAGE_FILTERS: &[(&str, &[&str])] = &[
    ("ui.files.images", &["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "avif", "jxl", "heic", "tif", "tiff"]),
    ("ui.files.all", &["*"]),
];
