//! The window (§16): navigation, the current page and the drawn MiniToo. Reads snapshots
//! from the core and sends commands; everything else here is purely local UI state.

pub mod crop_box;
mod crt;
mod device_panel;
mod nav;
pub(crate) mod pages;
pub mod pixel;
mod script;
pub mod textures;
pub mod theme;
mod titlebar;
pub mod widgets;

use crate::api::{Command, CoreHandle, Snapshot, Theme};
use egui::{Vec2, vec2};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use textures::Textures;
use theme::{Palette, pal, set_pal};

pub struct UiOptions {
    pub start_hidden: bool,
    pub debug: bool,
    pub screenshot_dir: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiExit {
    Hidden,
    Quit,
}

pub const PAGE_COUNT: usize = 11;
/// the user's own faces, where the app starts
pub const FACES_PAGE: usize = 0;
pub const SCREEN_PAGE: usize = 1;
pub const MODES_PAGE: usize = 2;
pub const CLAUDE_PAGE: usize = 3;
pub const DEVICE_PAGE: usize = 4;
pub const SETTINGS_PAGE: usize = 5;
pub const COMMUNITY_PAGE: usize = 6;
pub const RULES_PAGE: usize = 7;
pub const STUDIO_PAGE: usize = 8;
pub const STORE_PAGE: usize = 9;
pub const FAVORITES_PAGE: usize = 10;
/// Sizes include the drawn title bar, so the columns below it keep 860 / 700 px.
pub const WINDOW_SIZE: Vec2 = vec2(1340.0, 860.0 + titlebar::HEIGHT);
pub const MIN_SIZE: Vec2 = vec2(1080.0, 700.0 + titlebar::HEIGHT);
const NAV_WIDE: f32 = 224.0;
const NAV_NARROW: f32 = 80.0;
const PANEL_WIDTH: f32 = 348.0;

/// What a page gets to draw itself.
pub struct Cx<'a> {
    pub snap: &'a Snapshot,
    pub core: &'a CoreHandle,
    pub tex: &'a mut Textures,
    pub debug: bool,
    /// files are being dragged over the window
    pub drag_hover: bool,
    /// a page asks to switch the theme (applied locally at once)
    pub theme_request: Option<Theme>,
    /// a page asks to open another
    pub go: Option<usize>,
}

impl Cx<'_> {
    pub fn send(&self, cmd: Command) {
        self.core.send(cmd);
    }
}

fn shot_size() -> Option<Vec2> {
    let s = std::env::var("MINITOO_SHOT_SIZE").ok()?;
    let (w, h) = s.split_once(['x', 'X'])?;
    Some(vec2(w.trim().parse().ok()?, h.trim().parse().ok()?))
}

fn install_fonts(ctx: &egui::Context) {
    use egui::{FontData, FontFamily};
    let mut defs = egui::FontDefinitions::default();
    let fonts = [
        ("dejavu", crate::fonts::SANS_TTF),
        ("dejavu-bold", crate::fonts::SANS_BOLD_TTF),
        ("dejavu-mono", crate::fonts::MONO_TTF),
        ("dejavu-mono-bold", crate::fonts::MONO_BOLD_TTF),
    ];
    for (name, bytes) in fonts {
        defs.font_data.insert(name.to_string(), Arc::new(FontData::from_static(bytes)));
    }
    let fallback: Vec<String> = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let with = |first: &[&str]| -> Vec<String> { first.iter().map(|s| s.to_string()).chain(fallback.iter().cloned()).collect() };
    defs.families.insert(FontFamily::Proportional, with(&["dejavu"]));
    defs.families.insert(FontFamily::Monospace, with(&["dejavu-mono", "dejavu"]));
    defs.families.insert(FontFamily::Name("bold".into()), with(&["dejavu-bold", "dejavu"]));
    defs.families.insert(FontFamily::Name("mono-bold".into()), with(&["dejavu-mono-bold", "dejavu-bold"]));
    ctx.set_fonts(defs);
}

/// The shortest time between two repaints: a fast mouse asks for hundreds a second.
const FRAME: Duration = Duration::from_millis(16);
/// News from the core wait this long to share a repaint, unless they answer the user.
const NEWS: Duration = Duration::from_millis(100);
const ANSWER: Duration = Duration::from_millis(500);

/// Runs the window on the current thread until it is closed (see [`UiExit`]).
pub fn run(core: CoreHandle, opts: &UiOptions) -> UiExit {
    // started hidden: no window until something asks for it (a hidden window cannot be
    // created on every platform, Wayland included)
    if opts.start_hidden && opts.screenshot_dir.is_none() {
        let serial = core.snapshot().show_window_serial;
        loop {
            let snap = core.snapshot();
            if snap.quit {
                return UiExit::Quit;
            }
            if snap.show_window_serial != serial {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    let exit = Arc::new(Mutex::new(UiExit::Quit));
    let size = if opts.screenshot_dir.is_some() { shot_size().unwrap_or(WINDOW_SIZE) } else { WINDOW_SIZE };
    let min = if opts.screenshot_dir.is_some() { vec2(size.x.min(MIN_SIZE.x), size.y.min(MIN_SIZE.y)) } else { MIN_SIZE };
    let viewport = egui::ViewportBuilder::default()
        .with_title("MiniToo Studio")
        .with_app_id("minitoo-studio")
        .with_decorations(false)
        .with_icon({
            let img = crate::platform::tray::icon_rgba(core.snapshot().tray_icon, crate::color::Color::hex(0xd97757), 64);
            egui::IconData { width: img.width(), height: img.height(), rgba: img.into_raw() }
        })
        .with_inner_size(size)
        .with_min_inner_size(min);
    let native = eframe::NativeOptions { viewport, run_and_return: true, centered: true, ..Default::default() };
    let app_exit = exit.clone();
    let debug = opts.debug;
    let shot = opts.screenshot_dir.clone();
    let handle = core.clone();
    let result = eframe::run_native(
        "minitoo-studio",
        native,
        Box::new(move |cc| {
            install_fonts(&cc.egui_ctx);
            pixel::reset();
            cc.egui_ctx.set_theme(egui::Theme::Light);
            let ctx = cc.egui_ctx.clone();
            let acted = Arc::new(Mutex::new(Instant::now()));
            let since = acted.clone();
            core.set_repaint(Box::new(move || {
                let answer = since.lock().unwrap().elapsed() < ANSWER;
                ctx.request_repaint_after(if answer { Duration::ZERO } else { NEWS });
            }));
            Ok(Box::new(StudioApp::new(core, debug, shot, app_exit, acted)))
        }),
    );
    // it holds the context of the window, with its fonts and pictures
    handle.set_repaint(Box::new(|| {}));
    if let Err(e) = result {
        log::error!("window: {e}");
    }
    *exit.lock().unwrap()
}

struct Shot {
    dir: PathBuf,
    step: usize,
    frames: u32,
    since: Instant,
    requested: bool,
}

struct StudioApp {
    core: CoreHandle,
    debug: bool,
    page: usize,
    seen_page: usize,
    /// the page each view was left on
    left_on: [usize; nav::VIEWS.len()],
    /// the window was visible in the last pass
    watching: bool,
    theme: Theme,
    seen_theme: Theme,
    styled: Option<Theme>,
    show_serial: u64,
    tex: Textures,
    preview_modes: bool,
    preview_claude: bool,
    pages: pages::Pages,
    panel: device_panel::State,
    shot: Option<Shot>,
    script: Option<script::Script>,
    exit: Arc<Mutex<UiExit>>,
    closing: bool,
    /// when the user last clicked, typed or scrolled
    acted: Arc<Mutex<Instant>>,
    painted: Instant,
}

impl StudioApp {
    fn new(core: CoreHandle, debug: bool, shot: Option<PathBuf>, exit: Arc<Mutex<UiExit>>, acted: Arc<Mutex<Instant>>) -> Self {
        let snap = core.snapshot();
        StudioApp {
            debug: debug || snap.debug,
            page: snap.page.min(PAGE_COUNT - 1),
            seen_page: snap.page,
            left_on: nav::VIEWS.map(|v| v.pages[0]),
            watching: false,
            acted,
            painted: Instant::now(),
            theme: snap.theme,
            seen_theme: snap.theme,
            styled: None,
            show_serial: snap.show_window_serial,
            tex: Textures::default(),
            preview_modes: false,
            preview_claude: false,
            pages: pages::Pages::default(),
            panel: device_panel::State::default(),
            script: shot.as_ref().and_then(|_| std::env::var("MINITOO_UI_SCRIPT").ok()).map(|s| script::Script::parse(&s)),
            shot: shot.map(|dir| Shot { dir, step: 0, frames: 0, since: Instant::now(), requested: false }),
            exit,
            closing: false,
            core,
        }
    }

    fn set_page(&mut self, page: usize) {
        if page != self.page {
            self.page = page;
            self.core.send(Command::SetPage(page));
        }
    }

    fn set_theme(&mut self, theme: Theme) {
        if theme != self.theme {
            self.theme = theme;
            self.core.send(Command::SetTheme(theme));
        }
    }

    fn sync(&mut self, snap: &Snapshot) {
        if snap.page != self.seen_page {
            self.seen_page = snap.page;
            self.page = snap.page.min(PAGE_COUNT - 1);
        }
        if snap.theme != self.seen_theme {
            self.seen_theme = snap.theme;
            self.theme = snap.theme;
        }
        self.debug |= snap.debug;
    }

    fn update_previews(&mut self, visible: bool) {
        let modes = visible && matches!(self.page, MODES_PAGE | STUDIO_PAGE);
        let claude = visible && self.page == CLAUDE_PAGE;
        if visible != self.watching {
            self.watching = visible;
            self.core.send(Command::WatchVolume(visible));
        }
        if modes != self.preview_modes {
            self.preview_modes = modes;
            self.core.send(Command::PreviewModes(modes));
        }
        if claude != self.preview_claude {
            self.preview_claude = claude;
            self.core.send(Command::PreviewClaude(claude));
        }
    }

    fn finish(&mut self, ctx: &egui::Context, how: UiExit) {
        *self.exit.lock().unwrap() = how;
        self.update_previews(false);
        self.closing = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Saves finished captures: page cycle steps (`usize`) and script shots (`String`).
    fn save_screenshots(&mut self, ctx: &egui::Context) {
        let Some(shot) = self.shot.as_mut() else { return };
        let images: Vec<(String, Option<usize>, Arc<egui::ColorImage>)> = ctx.input(|i| {
            i.raw
                .events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Screenshot { user_data, image, .. } => {
                        let d = user_data.data.as_ref()?;
                        if let Some(step) = d.downcast_ref::<usize>() {
                            let name = if *step < PAGE_COUNT { format!("page{step}") } else { format!("dark{}", step - PAGE_COUNT) };
                            Some((name, Some(*step), image.clone()))
                        } else {
                            d.downcast_ref::<String>().map(|n| (n.clone(), None, image.clone()))
                        }
                    }
                    _ => None,
                })
                .collect()
        });
        for (name, step, image) in images {
            let [w, h] = image.size;
            let bytes: Vec<u8> = image.pixels.iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
            if let Some(img) = image::RgbaImage::from_raw(w as u32, h as u32, bytes)
                && let Err(e) = img.save(shot.dir.join(format!("{name}.png")))
            {
                log::error!("screenshot {name}: {e}");
            }
            if step == Some(shot.step) {
                shot.step += 1;
                shot.frames = 0;
                shot.requested = false;
                shot.since = Instant::now();
            }
            if let Some(sc) = self.script.as_mut()
                && sc.shooting.as_deref() == Some(name.as_str())
            {
                sc.shooting = None;
            }
        }
    }

    fn screenshot_step(&mut self, ctx: &egui::Context) {
        self.save_screenshots(ctx);
        if self.script.is_some() {
            if self.script.as_ref().is_some_and(|s| s.done()) {
                self.finish(ctx, UiExit::Quit);
            }
            ctx.request_repaint_after(Duration::from_millis(30));
            return;
        }
        let Some(shot) = self.shot.as_mut() else { return };
        let total = PAGE_COUNT * 2;
        if shot.step >= total {
            self.finish(ctx, UiExit::Quit);
            return;
        }
        let page = shot.step % PAGE_COUNT;
        let theme = if shot.step < PAGE_COUNT { Theme::Beige } else { Theme::Dark };
        let step = shot.step;
        let (frames, since, requested) = (shot.frames, shot.since, shot.requested);
        shot.frames += 1;
        if !requested && frames >= 12 && since.elapsed() > Duration::from_millis(700) {
            shot.requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::new(step)));
        }
        self.set_page(page);
        self.set_theme(theme);
        ctx.request_repaint_after(Duration::from_millis(30));
    }
}

impl eframe::App for StudioApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        pal().bg.to_normalized_gamma_f32()
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(release) = titlebar::take_pending_release(ctx) {
            raw.events.insert(0, release);
        }
        let Some(sc) = self.script.as_mut() else { return };
        match sc.hook(raw) {
            script::Action::None => {}
            script::Action::Shot(name) => ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::new(name))),
            script::Action::Page(n) => self.set_page(n.min(PAGE_COUNT - 1)),
            script::Action::Dark(d) => self.set_theme(if d { Theme::Dark } else { Theme::Beige }),
            script::Action::Close => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let snap = self.core.snapshot();
        self.sync(&snap);
        if snap.quit && !self.closing {
            self.finish(ctx, UiExit::Quit);
            return;
        }
        if snap.show_window_serial != self.show_serial {
            self.show_serial = snap.show_window_serial;
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.closing {
            let how = if snap.settings.close_to_tray && (self.shot.is_none() || self.script.is_some()) { UiExit::Hidden } else { UiExit::Quit };
            *self.exit.lock().unwrap() = how;
            self.update_previews(false);
            self.closing = true;
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.screenshot_step(&ctx);
        if ctx.input(|i| i.pointer.any_down() || i.events.iter().any(|e| !matches!(e, egui::Event::PointerMoved(_) | egui::Event::MouseMoved(_)))) {
            *self.acted.lock().unwrap() = Instant::now();
        }
        let snap = self.core.snapshot();
        let p = Palette::of(self.theme);
        set_pal(p);
        pixel::set_pixels_per_point(ctx.pixels_per_point());
        if self.styled != Some(self.theme) {
            theme::apply_style(&ctx, &p);
            self.styled = Some(self.theme);
        }

        let (dropped, hovering) = ctx.input(|i| (i.raw.dropped_files.clone(), !i.raw.hovered_files.is_empty()));
        let paths: Vec<PathBuf> = dropped.into_iter().map(|f| f.path().to_path_buf()).collect();
        if !paths.is_empty() {
            self.pages.dropped(&ctx, &self.core, paths);
            self.set_page(FACES_PAGE);
        }

        let width = ctx.content_rect().width();
        let narrow = width < 1220.0;
        let nav_w = if narrow { NAV_NARROW } else { NAV_WIDE };

        egui::Panel::top("titlebar")
            .exact_size(titlebar::HEIGHT)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(p.shell))
            .show(ui, |ui| titlebar::show(ui, "MiniToo Studio"));

        egui::Panel::left("nav")
            .exact_size(nav_w)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(p.shell))
            .show(ui, |ui| {
                let r = ui.max_rect();
                ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(r.right() - 1.0, r.top()), r.max), 0, p.shell_lo);
                let out = nav::show(ui, &snap, self.page, narrow, self.theme);
                let view = nav::view_of(self.page);
                self.left_on[view] = self.page;
                if let Some(v) = out.view {
                    self.set_page(if v == view { nav::VIEWS[v].pages[0] } else { self.left_on[v] });
                }
                if out.toggle_theme {
                    self.set_theme(if self.theme == Theme::Dark { Theme::Beige } else { Theme::Dark });
                }
            });

        egui::Panel::right("device")
            .exact_size(PANEL_WIDTH)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(p.shell))
            .show(ui, |ui| {
                let r = ui.max_rect();
                ui.painter().rect_filled(egui::Rect::from_min_max(r.min, egui::pos2(r.left() + 1.0, r.bottom())), 0, p.shell_lo);
                let mut cx = Cx { snap: &snap, core: &self.core, tex: &mut self.tex, debug: self.debug, drag_hover: hovering, theme_request: None, go: None };
                device_panel::show(ui, &mut cx, &mut self.panel);
            });

        let (mut theme_request, mut page) = (None, None);
        egui::CentralPanel::no_frame().frame(egui::Frame::NONE.fill(p.bg)).show(ui, |ui| {
            let mut cx = Cx { snap: &snap, core: &self.core, tex: &mut self.tex, debug: self.debug, drag_hover: hovering, theme_request: None, go: None };
            page = self.pages.show(ui, &mut cx, self.page).or(cx.go);
            theme_request = cx.theme_request;
        });
        if let Some(page) = page {
            self.set_page(page);
        }
        if let Some(t) = theme_request {
            self.set_theme(t);
        }
        titlebar::edges(ui);

        self.update_previews(!self.closing);
        self.tex.end_pass();
        std::thread::sleep(FRAME.saturating_sub(self.painted.elapsed()));
        self.painted = Instant::now();
    }
}
