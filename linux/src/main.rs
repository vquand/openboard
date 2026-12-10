//! OpenBoard for Linux: a GTK 4 window over the same Rust core as the Mac app.
//!
//! The window is rebuilt from the store after each change (`App::refresh`): the store is the only
//! state that matters, and a board is a few hundred widgets. Started with arguments, the same
//! executable is the `openboard` agent command and never opens a display.

mod assets;
mod dialogs;
mod icons;
mod markdown;
mod pages;
mod panel;
mod pickers;
mod sidebar;
mod sync;
mod ui;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use gtk4 as gtk;
use openboard_core::{
    CoreError, Lane, Module, Pin, PinKind, Priority, Project, ProjectStore, TaskItem, TaskKind, TaskLabel, TaskStatus,
};

#[derive(Clone, Copy, PartialEq, Default)]
pub enum View {
    Home,
    Overview,
    #[default]
    Items,
    Modules,
    Labels,
    Archived,
}

/// The Filters menu: a work item passes when it matches every part that is set.
#[derive(Clone, PartialEq, Default)]
pub struct Filter {
    pub kinds: Vec<TaskKind>,
    pub priorities: Vec<Priority>,
    pub labels: Vec<String>,
    pub module: Option<String>,
}

impl Filter {
    pub fn module(id: &str) -> Filter {
        Filter { module: Some(id.to_string()), ..Filter::default() }
    }

    pub fn label(id: &str) -> Filter {
        Filter { labels: vec![id.to_string()], ..Filter::default() }
    }

    pub fn active(&self) -> bool {
        *self != Filter::default()
    }

    pub fn matches(&self, task: &TaskItem) -> bool {
        (self.kinds.is_empty() || self.kinds.contains(&task.kind))
            && (self.priorities.is_empty() || self.priorities.contains(&task.priority))
            && (self.labels.is_empty() || self.labels.iter().any(|id| task.label_ids.contains(id)))
            && self.module.as_ref().is_none_or(|id| task.module_id.as_ref() == Some(id))
    }
}

#[derive(Default)]
pub struct State {
    pub projects: Vec<Project>,
    /// The current project's id; empty when there are no projects.
    pub pid: String,
    pub view: View,
    pub list: bool,
    pub filter: Filter,
    pub lanes: Vec<Lane>,
    pub tasks: Vec<TaskItem>,
    pub labels: Vec<TaskLabel>,
    pub modules: Vec<Module>,
    pub pins: Vec<Pin>,
    pub selected: Option<String>,
    pub history_tab: bool,
    pub sidebar: bool,
    /// 0 follows the system, 1 light, 2 dark.
    pub appearance: u8,
    pub accent: String,
    /// What cards show: id, priority, due date, labels, module.
    pub show: [bool; 5],
    pub backlog_column: bool,
    pub dense: bool,
    /// Solid cards instead of the default glass ones, which let the theme show through, as on the Mac.
    pub solid: bool,
    /// Done lanes show items finished in this many days; 0 shows all.
    pub done_days: i64,
    /// The app icon chosen in Settings, like `columns-dark`.
    pub icon: String,
    /// The window is narrow (half a screen in a tiling layout): less sits side by side.
    pub compact: bool,
    pub version: i64,
}

impl State {
    /// Hidden by Ctrl S, and while a narrow window shows the task panel.
    pub fn sidebar_shown(&self) -> bool {
        self.sidebar && !(self.compact && self.selected.is_some())
    }
}

pub struct App {
    pub store: Arc<ProjectStore>,
    pub store_path: String,
    pub win: gtk::ApplicationWindow,
    pub sidebar: gtk::Box,
    pub page: gtk::Box,
    pub panel: gtk::Box,
    /// The window buttons, and the place above the task panel they move to while it is open.
    pub island: gtk::WindowHandle,
    pub island_slot: gtk::Box,
    pub island_width: gtk::SizeGroup,
    pub st: RefCell<State>,
    /// Scroll positions by name, so a rebuilt board stays where it was.
    pub scroll: RefCell<HashMap<String, gtk::Adjustment>>,
    /// What the task panel last showed; it is rebuilt only when this changes, so typing survives.
    pub panel_key: RefCell<Option<panel::Key>>,
    /// A project as the theme editor has it now, shown in place of the stored one until it closes.
    /// A project that isn't created yet has no id.
    pub preview: RefCell<Option<Project>>,
    /// Cloudflare D1 sync, off unless set up in Settings.
    pub sync: sync::Sync,
    css: gtk::CssProvider,
    last_css: RefCell<String>,
    pending: Cell<bool>,
    system: Option<gio::Settings>,
}

pub type A = Rc<App>;

fn settings_path() -> PathBuf {
    glib::user_config_dir().join("OpenBoard/settings")
}

impl App {
    pub fn task(&self, id: &str) -> Option<TaskItem> {
        self.st.borrow().tasks.iter().find(|t| t.id == id).cloned()
    }

    pub fn project(&self) -> Option<Project> {
        let s = self.st.borrow();
        s.projects.iter().find(|p| p.id == s.pid).cloned()
    }

    pub fn dark(&self) -> bool {
        match self.st.borrow().appearance {
            1 => false,
            2 => true,
            _ => self.system.as_ref().is_some_and(|s| s.string("color-scheme") == "prefer-dark"),
        }
    }

    /// The accent color: the chosen one, or the desktop's for `system`.
    pub fn accent(&self) -> ui::Rgb {
        let chosen = self.st.borrow().accent.clone();
        if chosen == "system" { self.system_accent() } else { ui::Rgb::token(&chosen) }
    }

    /// The desktop's accent color (GNOME 47 and later); blue where there is none.
    pub fn system_accent(&self) -> ui::Rgb {
        let desktop = self
            .system
            .as_ref()
            .filter(|s| s.settings_schema().is_some_and(|schema| schema.has_key("accent-color")))
            .map(|s| s.string("accent-color").to_string());
        ui::Rgb::token(desktop.as_deref().unwrap_or("blue"))
    }

    /// Loads the colors again, for the stored project or the one being previewed.
    pub fn restyle(&self) {
        let dark = self.dark();
        ui::set_dark(dark);
        let pid = self.st.borrow().pid.clone();
        let shown = self.preview.borrow().clone().filter(|p| p.id.is_empty() || p.id == pid).or_else(|| self.project());
        let css = ui::stylesheet(shown.as_ref(), dark, self.accent());
        if *self.last_css.borrow() != css {
            self.css.load_from_string(&css);
            if let Some(settings) = gtk::Settings::default() {
                settings.set_gtk_application_prefer_dark_theme(dark);
            }
            self.last_css.replace(css);
        }
    }

    pub fn adjustment(&self, name: &str) -> gtk::Adjustment {
        self.scroll.borrow_mut().entry(name.to_string()).or_default().clone()
    }

    pub fn error(&self, message: &str) {
        gtk::AlertDialog::builder().message(message).modal(true).build().show(Some(&self.win));
    }

    /// Shows a failed store call, or redraws after one that worked.
    pub fn act<T>(self: &Rc<Self>, result: Result<T, CoreError>) -> Option<T> {
        match result {
            Ok(value) => {
                self.refresh();
                Some(value)
            }
            Err(error) => {
                self.error(&error.to_string());
                None
            }
        }
    }

    /// Redraws on the next idle. Deferred so several changes draw once, and so a field that saves
    /// as it loses focus during a redraw can't start a second one inside the first.
    pub fn refresh(self: &Rc<Self>) {
        if self.pending.replace(true) {
            return;
        }
        let app = self.clone();
        glib::idle_add_local_once(move || app.rebuild());
    }

    fn reload(&self) {
        let mut s = self.st.borrow_mut();
        s.projects = self.store.projects(false).unwrap_or_default();
        if !s.projects.iter().any(|p| p.id == s.pid) {
            s.pid = s.projects.first().map(|p| p.id.clone()).unwrap_or_default();
        }
        let pid = s.pid.clone();
        s.lanes = self.store.lanes(pid.clone()).unwrap_or_default();
        s.tasks = self.store.tasks(pid.clone()).unwrap_or_default();
        s.labels = self.store.labels(pid.clone()).unwrap_or_default();
        s.modules = self.store.modules(pid.clone()).unwrap_or_default();
        s.pins = self.store.pins(pid).unwrap_or_default();
        s.version = self.store.data_version().unwrap_or(0);
        if let Some(id) = &s.selected
            && !s.tasks.iter().any(|t| &t.id == id)
        {
            s.selected = None;
        }
    }

    fn rebuild(self: &Rc<Self>) {
        self.pending.set(false);
        self.reload();
        self.restyle();
        self.sidebar.set_visible(self.st.borrow().sidebar_shown());
        if self.st.borrow().solid {
            self.page.remove_css_class("ob-glass");
        } else {
            self.page.add_css_class("ob-glass");
        }
        if self.st.borrow().dense {
            self.page.add_css_class("ob-dense");
        } else {
            self.page.remove_css_class("ob-dense");
        }
        sidebar::build(self);
        pages::build(self);
        panel::build(self);
    }

    pub fn save_settings(&self) {
        let s = self.st.borrow();
        let show: String = s.show.iter().map(|on| if *on { '1' } else { '0' }).collect();
        let text = format!(
            "project={}\nlist={}\nappearance={}\naccent={}\nsidebar={}\nshow={show}\nbacklog={}\ndense={}\nsolid={}\ndone={}\nicon={}\n",
            s.pid, s.list, s.appearance, s.accent, s.sidebar, s.backlog_column, s.dense, s.solid, s.done_days, s.icon
        );
        let path = settings_path();
        if let Some(folder) = path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let _ = std::fs::write(path, text);
    }

    pub fn go(self: &Rc<Self>, view: View) {
        {
            let mut s = self.st.borrow_mut();
            s.view = view;
            s.filter = Filter::default();
        }
        self.refresh();
    }

    pub fn open_project(self: &Rc<Self>, pid: &str) {
        {
            let mut s = self.st.borrow_mut();
            if s.pid != pid {
                s.pid = pid.to_string();
                s.selected = None;
                s.filter = Filter::default();
            }
            if matches!(s.view, View::Archived | View::Home) {
                s.view = View::Items;
            }
        }
        self.save_settings();
        self.refresh();
    }

    pub fn select(self: &Rc<Self>, id: Option<String>) {
        self.st.borrow_mut().selected = id;
        self.refresh();
    }

    /// Shows a work item of any project on its board.
    pub fn open_task(self: &Rc<Self>, task: &TaskItem) {
        {
            let mut s = self.st.borrow_mut();
            s.pid = task.project_id.clone();
            s.view = View::Items;
            s.filter = Filter::default();
            s.selected = Some(task.id.clone());
        }
        self.save_settings();
        self.refresh();
    }

    /// Changes the stored task, read now rather than when a widget was built, so two fields edited
    /// one after the other don't undo each other.
    pub fn edit_task(self: &Rc<Self>, id: &str, change: impl FnOnce(&mut TaskItem)) {
        let Some(mut task) = self.task(id) else { return };
        let before = task.clone();
        change(&mut task);
        if task != before {
            self.act(self.store.update_task(task));
        }
    }

    /// Shows the board with `filter` on.
    pub fn show_items(self: &Rc<Self>, filter: Filter) {
        {
            let mut s = self.st.borrow_mut();
            s.view = View::Items;
            s.filter = filter;
        }
        self.refresh();
    }

    pub fn toggle_pin(self: &Rc<Self>, kind: PinKind, id: &str, pinned: bool) {
        if pinned {
            self.act(self.store.unpin_item(kind, id.to_string()));
        } else {
            self.act(self.store.pin_item(kind, id.to_string()));
        }
    }

    /// The project `step` places along the bottom bar, for a swipe.
    pub fn step_project(self: &Rc<Self>, step: i64) {
        let pid = {
            let s = self.st.borrow();
            let at = s.projects.iter().position(|p| p.id == s.pid).unwrap_or(0) as i64;
            usize::try_from(at + step).ok().and_then(|i| s.projects.get(i)).map(|p| p.id.clone())
        };
        if let Some(pid) = pid {
            self.open_project(&pid);
        }
    }

    pub fn toggle_sidebar(self: &Rc<Self>) {
        {
            let mut s = self.st.borrow_mut();
            s.sidebar = !s.sidebar;
        }
        self.save_settings();
        self.refresh();
    }

    pub fn set_list(self: &Rc<Self>, list: bool) {
        self.st.borrow_mut().list = list;
        self.save_settings();
        self.refresh();
    }

    /// Moves the selected work item `step` lanes along the board, to the end of that lane.
    pub fn move_selected(self: &Rc<Self>, step: i64) {
        let target = {
            let s = self.st.borrow();
            let Some(task) = s.selected.as_ref().and_then(|id| s.tasks.iter().find(|t| &t.id == id)) else { return };
            let Some(at) = s.lanes.iter().position(|l| l.id == task.lane_id) else { return };
            let Some(lane) = usize::try_from(at as i64 + step).ok().and_then(|i| s.lanes.get(i)) else { return };
            (task.id.clone(), lane.id.clone(), s.tasks.iter().filter(|t| t.lane_id == lane.id).count() as u32)
        };
        self.act(self.store.move_task(target.0, target.1, target.2));
    }

    pub fn done_selected(self: &Rc<Self>) {
        let selected = self.st.borrow().selected.clone();
        if let Some(id) = selected {
            self.act(self.store.set_task_status(id, TaskStatus::Done));
        }
    }

    pub fn backups(&self) -> PathBuf {
        Path::new(&self.store_path).parent().unwrap_or(Path::new(".")).join("Backups")
    }

    /// Writes a JSON export to `Backups/OpenBoard <today> <tag>.json`; false when it couldn't.
    pub fn write_backup(&self, tag: &str) -> bool {
        let folder = self.backups();
        let name = format!("OpenBoard {} {tag}", ui::today());
        let Ok(json) = self.store.export_json() else { return false };
        let written = std::fs::create_dir_all(&folder).is_ok()
            && std::fs::write(folder.join(format!("{}.json", name.trim_end())), json).is_ok();
        if !written {
            eprintln!("openboard: backup to {} failed", folder.display());
        }
        written
    }

    /// A JSON export next to the data file once a day, the newest 14 kept, as the Mac app does.
    fn back_up_if_due(&self) {
        let folder = self.backups();
        let mut names: Vec<String> = std::fs::read_dir(&folder)
            .map(|entries| entries.flatten().filter_map(|e| e.file_name().into_string().ok()).collect())
            .unwrap_or_default();
        names.retain(|name| name.ends_with(".json"));
        if names.iter().any(|name| name.starts_with(&format!("OpenBoard {}", ui::today()))) || !self.write_backup("") {
            return;
        }
        names.sort();
        for old in names.iter().rev().skip(13) {
            let _ = std::fs::remove_file(folder.join(old));
        }
    }
}

fn load_settings(state: &mut State) {
    state.sidebar = true;
    state.accent = "blue".into();
    state.show = [true; 5];
    state.backlog_column = true;
    state.done_days = 30;
    let Ok(text) = std::fs::read_to_string(settings_path()) else { return };
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        match key {
            "project" => state.pid = value.into(),
            "list" => state.list = value == "true",
            "appearance" => state.appearance = value.parse().unwrap_or(0),
            "accent" => state.accent = value.into(),
            "sidebar" => state.sidebar = value != "false",
            "show" => value.chars().zip(state.show.iter_mut()).for_each(|(c, on)| *on = c != '0'),
            "backlog" => state.backlog_column = value != "false",
            "dense" => state.dense = value == "true",
            "solid" => state.solid = value == "true",
            "done" => state.done_days = value.parse().unwrap_or(30),
            "icon" => state.icon = value.into(),
            _ => {}
        }
    }
}

fn build(application: &gtk::Application) {
    let store_path = std::env::var("OPENBOARD_STORE")
        .ok()
        .filter(|path| !path.is_empty())
        .unwrap_or_else(openboard_core::cli::default_store);
    let store = match ProjectStore::open(store_path.clone()) {
        Ok(store) => store,
        Err(error) => {
            eprintln!("openboard: {store_path}: {error}");
            application.quit();
            return;
        }
    };

    let win = gtk::ApplicationWindow::builder()
        .application(application)
        .title("OpenBoard")
        .default_width(1280)
        .default_height(800)
        .build();
    win.add_css_class("ob-ob");
    // No title bar: the page card reaches the top of the window. The sidebar carries the app name,
    // and the window buttons sit on an island of window background beside the card's header
    // (`pages::build` places it there, or above the task panel when that is open).
    let no_title = ui::hbox(0);
    no_title.set_visible(false);
    win.set_titlebar(Some(&no_title));
    let controls = gtk::WindowControls::new(gtk::PackType::End);
    // GNOME's default layout shows only close; minimize and maximize were asked for.
    controls.set_decoration_layout(Some(":minimize,maximize,close"));
    let island = gtk::WindowHandle::new();
    island.set_child(Some(&controls));
    island.add_css_class("ob-island");
    island.set_halign(gtk::Align::End);
    island.set_valign(gtk::Align::Center);
    // Keeps the gap that ends the header strip as wide as the buttons; gaps leave it as they go.
    let island_width = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
    island_width.add_widget(&island);

    let root = ui::hbox(0);
    let sidebar = ui::vbox(0);
    sidebar.add_css_class("ob-sidebar");
    sidebar.set_size_request(240, -1);
    // Rows inside expand; without this the sidebar would share spare width with the page.
    sidebar.set_hexpand(false);
    let page = ui::vbox(0);
    page.set_hexpand(true);
    let panel = ui::vbox(0);
    panel.add_css_class("ob-panel");
    panel.set_hexpand(false);
    root.append(&sidebar);
    root.append(&page);
    let island_slot = ui::vbox(0);
    let side = ui::vbox(0);
    side.append(&island_slot);
    side.append(&panel);
    root.append(&side);
    win.set_child(Some(&root));

    let css = gtk::CssProvider::new();
    if let Some(display) = gdk::Display::default() {
        // Above the user's gtk.css: desktop themes installed there restyle every button otherwise.
        gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_USER + 1);
    }
    let system = gio::SettingsSchemaSource::default()
        .and_then(|source| source.lookup("org.gnome.desktop.interface", true))
        .filter(|schema| schema.has_key("color-scheme"))
        .map(|_| gio::Settings::new("org.gnome.desktop.interface"));

    let mut state = State::default();
    load_settings(&mut state);
    assets::ensure_icon(&state.icon);
    let sync = sync::Sync::new(&store_path);
    let app = Rc::new(App {
        store,
        store_path,
        win: win.clone(),
        sidebar,
        page,
        panel,
        island,
        island_slot,
        island_width,
        st: RefCell::new(state),
        scroll: RefCell::default(),
        panel_key: RefCell::default(),
        preview: RefCell::default(),
        sync,
        css,
        last_css: RefCell::default(),
        pending: Cell::new(false),
        system,
    });

    if let Some(system) = &app.system {
        let a = app.clone();
        system.connect_changed(None, move |_, key| {
            if matches!(key, "color-scheme" | "accent-color") {
                a.refresh();
            }
        });
    }

    // The surface width, not the window's default size: a tiling compositor resizes without it.
    let a = app.clone();
    win.connect_realize(move |win| {
        let Some(surface) = win.surface() else { return };
        let a = a.clone();
        surface.connect_width_notify(move |surface| {
            let compact = surface.width() < 1100;
            if a.st.borrow().compact != compact {
                a.st.borrow_mut().compact = compact;
                a.refresh();
            }
        });
    });

    // A two-finger sideways swipe on the sidebar goes to the next project, once per swipe. A wheel
    // has no start or end, so each notch is one project.
    let swipe = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::HORIZONTAL);
    swipe.set_propagation_phase(gtk::PropagationPhase::Capture);
    let travelled = Rc::new(Cell::new(0.0));
    let reset = travelled.clone();
    swipe.connect_scroll_begin(move |_| reset.set(0.0));
    let a = app.clone();
    swipe.connect_scroll(move |swipe, dx, _| {
        let surface = swipe.unit() == gdk::ScrollUnit::Surface;
        let total: f64 = travelled.get() + dx;
        // NaN marks a swipe that already switched; it stays NaN until the next one begins.
        if surface && total.abs() > 90.0 {
            travelled.set(f64::NAN);
            a.step_project(total.signum() as i64);
        } else if surface {
            travelled.set(total);
        } else if dx != 0.0 {
            a.step_project(dx.signum() as i64);
        }
        glib::Propagation::Proceed
    });
    app.sidebar.add_controller(swipe);

    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let a = app.clone();
    keys.connect_key_pressed(move |_, key, _, mods| {
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
        let alt = mods.contains(gdk::ModifierType::ALT_MASK);
        let name = key.to_lower().name().map(|n| n.to_string()).unwrap_or_default();
        match (name.as_str(), ctrl, shift, alt) {
            ("k", true, false, false) => dialogs::palette(&a),
            ("n", true, true, false) => dialogs::edit_project(&a, None),
            ("n", true, false, false) => dialogs::new_task(&a, None),
            ("0", true, false, false) => a.go(View::Home),
            ("s", true, false, false) => a.toggle_sidebar(),
            ("comma", true, false, false) => dialogs::settings(&a),
            ("e", true, true, false) => dialogs::export(&a, None),
            ("i", true, true, false) => dialogs::import(&a),
            ("bracketright", true, false, false) => a.move_selected(1),
            ("bracketleft", true, false, false) => a.move_selected(-1),
            ("Return", true, false, false) => a.done_selected(),
            ("Escape", false, false, false) if a.st.borrow().selected.is_some() => a.select(None),
            (digit, false, false, true) if matches!(digit, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9") => {
                let index = digit.parse::<usize>().unwrap_or(1) - 1;
                let pid = a.st.borrow().projects.get(index).map(|p| p.id.clone());
                if let Some(pid) = pid {
                    a.open_project(&pid);
                }
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    win.add_controller(keys);

    // Agents write through their own connection; `data_version` moves only then. One cheap query a
    // second while the window exists, a backup check once an hour, and the sync's own check.
    let a = app.clone();
    let ticks = Cell::new(0u32);
    glib::timeout_add_seconds_local(1, move || {
        if a.store.data_version().unwrap_or(0) != a.st.borrow().version {
            a.refresh();
        }
        if ticks.replace(ticks.get() + 1).is_multiple_of(3600) {
            a.back_up_if_due();
        }
        sync::tick(&a);
        glib::ControlFlow::Continue
    });

    app.rebuild();
    win.present();
}

fn main() -> glib::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        std::process::exit(openboard_core::cli::run(args));
    }
    // Flat fills and text need no GPU. Measured on an RTX 5060 with a 22-item board: the default
    // GPU renderer rests at 206 MB (46 MB of video memory, 0.5 % CPU), Cairo at 69 MB and 0.1 %.
    // `GSK_RENDERER=gl openboard` brings the GPU back.
    if std::env::var_os("GSK_RENDERER").is_none() {
        // Safe here: the first thing the process does, before GTK or any thread starts.
        unsafe { std::env::set_var("GSK_RENDERER", "cairo") };
    }
    assets::load_font();
    // Every window, dialogs too, carries the app id, so the desktop file and window rules match.
    glib::set_prgname(Some("io.github.igorsyrbu.OpenBoard"));
    let application = gtk::Application::builder().application_id("io.github.igorsyrbu.OpenBoard").build();
    application.connect_activate(|application| match application.active_window() {
        Some(window) => window.present(),
        None => build(application),
    });
    application.run_with_args::<&str>(&[])
}
