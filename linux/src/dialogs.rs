//! Everything that opens over the window: prompts, the work item and project forms, Settings,
//! the Ctrl K bar, export, and import.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use gtk4 as gtk;
use openboard_core::{ImportMode, NewProject, Project, TaskItem, TaskStatus, ThemeMode};

use crate::ui::{self, Glyph, Item, Rgb};
use crate::{A, View, pickers};

/// The accent colors of Settings, as in the Mac app.
const ACCENTS: [&str; 10] =
    ["system", "indigo", "blue", "purple", "pink", "red", "orange", "green", "teal", "graphite"];

/// What a row of the Ctrl K bar does.
type Run = Rc<dyn Fn()>;
/// A command of the Ctrl K bar: title, shortcut, action.
type Command = (&'static str, &'static str, fn(&A));

/// A modal window on the page colors; Escape closes it.
fn modal(app: &A, title: &str, width: i32) -> (gtk::Window, gtk::Box) {
    let window = gtk::Window::builder()
        .transient_for(&app.win)
        .modal(true)
        .title(title)
        .default_width(width)
        .resizable(false)
        .build();
    window.add_css_class("ob-dialog-ob");
    let body = ui::vbox(10);
    body.set_margin_top(16);
    body.set_margin_bottom(16);
    body.set_margin_start(16);
    body.set_margin_end(16);
    window.set_child(Some(&body));
    let keys = gtk::EventControllerKey::new();
    let weak = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape
            && let Some(window) = weak.upgrade()
        {
            window.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
    (window, body)
}

fn field(title: &str, value: &impl IsA<gtk::Widget>) -> gtk::Box {
    let row = ui::hbox(10);
    let label = ui::lbl(title, "dim");
    label.set_width_chars(10);
    row.append(&label);
    value.set_hexpand(true);
    row.append(value);
    row
}

/// Cancel and the main button, right-aligned.
fn buttons(window: &gtk::Window, action: &str, f: impl Fn() + 'static) -> gtk::Box {
    let row = ui::hbox(8);
    row.set_margin_top(6);
    row.append(&ui::spacer());
    let weak = window.downgrade();
    row.append(&ui::text_button("Cancel", "pill", move || {
        if let Some(window) = weak.upgrade() {
            window.close();
        }
    }));
    row.append(&ui::text_button(action, "pill primary", f));
    row
}

pub fn confirm(app: &A, message: &str, detail: &str, action: &str, f: impl Fn() + 'static) {
    let dialog = gtk::AlertDialog::builder()
        .message(message)
        .detail(detail)
        .buttons(["Cancel", action])
        .cancel_button(0)
        .default_button(0)
        .modal(true)
        .build();
    dialog.choose(Some(&app.win), gio::Cancellable::NONE, move |choice| {
        if choice == Ok(1) {
            f();
        }
    });
}

/// Asks for one line of text; empty answers are dropped.
pub fn prompt(app: &A, title: &str, initial: &str, f: impl Fn(String) + 'static) {
    let (window, body) = modal(app, title, 360);
    let entry = gtk::Entry::new();
    entry.set_text(initial);
    body.append(&entry);
    let (weak, field) = (window.downgrade(), entry.clone());
    let submit = Rc::new(move || {
        let text = field.text().trim().to_string();
        if let Some(window) = weak.upgrade() {
            window.close();
        }
        if !text.is_empty() {
            f(text);
        }
    });
    let on_enter = submit.clone();
    entry.connect_activate(move |_| on_enter());
    body.append(&buttons(&window, "OK", move || submit()));
    window.present();
}

/// The New work item form. `lane` picks the lane; without one it is the first To Do lane.
pub fn new_task(app: &A, lane: Option<String>) {
    let (lanes, modules) = {
        let s = app.st.borrow();
        (s.lanes.clone(), s.modules.clone())
    };
    if lanes.is_empty() {
        app.error("Create a project first.");
        return;
    }
    let (window, body) = modal(app, "New work item", 520);
    let title = gtk::Entry::new();
    title.set_placeholder_text(Some("Title"));
    body.append(&title);
    let notes = gtk::TextView::new();
    crate::markdown::attach(&notes);
    notes.set_wrap_mode(gtk::WrapMode::WordChar);
    notes.add_css_class("ob-notes");
    notes.set_size_request(-1, 110);
    body.append(&notes);

    let lane_at = lane
        .and_then(|id| lanes.iter().position(|l| l.id == id))
        .or_else(|| lanes.iter().position(|l| l.status == TaskStatus::Todo))
        .unwrap_or(0);
    let lane_names: Vec<&str> = lanes.iter().map(|l| l.name.as_str()).collect();
    let lane_menu = gtk::DropDown::from_strings(&lane_names);
    lane_menu.set_selected(lane_at as u32);
    body.append(&field("Status", &lane_menu));
    let kinds: Vec<&str> = ui::KINDS.iter().map(|k| ui::kind_title(*k)).collect();
    let kind_menu = gtk::DropDown::from_strings(&kinds);
    body.append(&field("Type", &kind_menu));
    let prios: Vec<&str> = ui::PRIOS.iter().map(|p| ui::prio_title(*p)).collect();
    let prio_menu = gtk::DropDown::from_strings(&prios);
    prio_menu.set_selected(ui::PRIOS.len() as u32 - 1);
    body.append(&field("Priority", &prio_menu));
    let mut module_names = vec!["None"];
    module_names.extend(modules.iter().map(|m| m.name.as_str()));
    let module_menu = gtk::DropDown::from_strings(&module_names);
    body.append(&field("Module", &module_menu));
    let due = gtk::Entry::new();
    due.set_placeholder_text(Some("YYYY-MM-DD"));
    body.append(&field("Due date", &due));

    let (a, weak, title_field) = (app.clone(), window.downgrade(), title.clone());
    let create = Rc::new(move || {
        let lane = &lanes[(lane_menu.selected() as usize).min(lanes.len() - 1)];
        let Some(created) = a.act(a.store.create_task(lane.id.clone(), title_field.text().to_string(), false)) else {
            return;
        };
        let buffer = notes.buffer();
        let due = due.text().trim().to_string();
        let edited = TaskItem {
            notes: buffer.text(&buffer.start_iter(), &buffer.end_iter(), true).to_string(),
            kind: ui::KINDS[(kind_menu.selected() as usize).min(3)],
            priority: ui::PRIOS[(prio_menu.selected() as usize).min(4)],
            module_id: (module_menu.selected() as usize)
                .checked_sub(1)
                .and_then(|i| modules.get(i))
                .map(|m| m.id.clone()),
            due_date: (!due.is_empty()).then_some(due),
            ..created.clone()
        };
        // The item exists either way; a refused detail (a bad date) is shown and can be fixed in the panel.
        if edited != created {
            a.act(a.store.update_task(edited));
        }
        a.open_task(&created);
        if let Some(window) = weak.upgrade() {
            window.close();
        }
    });
    let on_enter = create.clone();
    title.connect_activate(move |_| on_enter());
    body.append(&buttons(&window, "Create", move || create()));
    window.present();
}

/// The icon picker for a stored project: every pick saves at once.
pub fn change_icon(app: &A, anchor: &impl IsA<gtk::Widget>, side: gtk::PositionType, project: &Project) {
    let (a, pid) = (app.clone(), project.id.clone());
    pickers::icon_picker(anchor, side, &project.icon, move |icon| {
        // The project as it is now: its name or theme may have changed while the picker was open.
        let stored = a.st.borrow().projects.iter().find(|p| p.id == pid).cloned();
        if let Some(stored) = stored {
            a.act(a.store.update_project(Project { icon: icon.to_string(), ..stored }));
        }
    });
}

/// The theme editor beside the sidebar: the window shows every change, and closing it saves.
pub fn edit_theme(app: &A, project: &Project) {
    let (a, b, pid) = (app.clone(), app.clone(), project.id.clone());
    let anchor = if app.sidebar.is_visible() { &app.sidebar } else { &app.page };
    pickers::theme_editor(
        anchor,
        gtk::PositionType::Right,
        project.clone(),
        move |draft| {
            a.preview.replace(Some(draft.clone()));
            a.restyle();
        },
        move |draft| {
            b.preview.take();
            let stored = b.st.borrow().projects.iter().find(|p| p.id == pid).cloned();
            match (draft, stored) {
                (Some(draft), Some(stored)) => {
                    b.act(b.store.update_project(Project {
                        theme_colors: draft.theme_colors.clone(),
                        theme_mode: draft.theme_mode,
                        theme_intensity: draft.theme_intensity,
                        theme_grain: draft.theme_grain,
                        ..stored
                    }));
                }
                _ => b.restyle(),
            }
        },
    );
}

/// The project form: name, key, icon, and theme. `None` makes a new project, which starts as the
/// Mac app's does: a folder icon, the next color in the rotation, and the theme at half strength.
pub fn edit_project(app: &A, project: Option<Project>) {
    let is_new = project.is_none();
    let (window, body) = modal(app, if is_new { "New project" } else { "Project settings" }, 440);
    let draft = Rc::new(RefCell::new(project.unwrap_or_else(|| Project {
        id: String::new(),
        name: String::new(),
        notes: String::new(),
        archived: false,
        sort_order: 0,
        created_at: 0,
        key: String::new(),
        icon: "folder".into(),
        color: ui::TOKENS[app.st.borrow().projects.len() % ui::TOKENS.len()].into(),
        theme_colors: Vec::new(),
        theme_mode: ThemeMode::Auto,
        theme_intensity: 50,
        theme_grain: 0,
    })));
    let name = gtk::Entry::new();
    name.set_text(&draft.borrow().name);
    let key = gtk::Entry::new();
    key.set_text(&draft.borrow().key);
    key.set_placeholder_text(Some("From the name, like WEB"));
    key.set_max_length(5);
    body.append(&field("Name", &name));
    body.append(&field("Key", &key));

    // Icon and theme open the same pickers as the page; here they change the draft until Save.
    let looks = ui::hbox(8);
    let icon = gtk::Button::new();
    icon.set_child(Some(&ui::project_icon(&draft.borrow().icon, 24)));
    icon.add_css_class("ob-pill");
    icon.set_tooltip_text(Some("Change Icon…"));
    let d = draft.clone();
    icon.connect_clicked(move |button| {
        let (d, shown) = (d.clone(), button.clone());
        let current = d.borrow().icon.clone();
        pickers::icon_picker(button, gtk::PositionType::Bottom, &current, move |picked| {
            d.borrow_mut().icon = picked.to_string();
            shown.set_child(Some(&ui::project_icon(picked, 24)));
        });
    });
    looks.append(&icon);
    let theme = gtk::Button::with_label("Edit Theme…");
    theme.add_css_class("ob-pill");
    let (a, d) = (app.clone(), draft.clone());
    theme.connect_clicked(move |button| {
        let (a, d) = (a.clone(), d.clone());
        let current = d.borrow().clone();
        pickers::theme_editor(
            button,
            gtk::PositionType::Right,
            current,
            move |edited| {
                {
                    let mut d = d.borrow_mut();
                    d.theme_colors = edited.theme_colors.clone();
                    (d.theme_mode, d.theme_intensity, d.theme_grain) =
                        (edited.theme_mode, edited.theme_intensity, edited.theme_grain);
                }
                a.preview.replace(Some(d.borrow().clone()));
                a.restyle();
            },
            |_| {},
        );
    });
    looks.append(&theme);
    looks.append(&ui::spacer());
    body.append(&field("Look", &looks));

    // The window shows the draft's theme while the form is open, saved or not.
    let a = app.clone();
    window.connect_close_request(move |_| {
        a.preview.take();
        a.restyle();
        glib::Propagation::Proceed
    });

    let (a, weak, name_field) = (app.clone(), window.downgrade(), name.clone());
    let save = Rc::new(move || {
        let draft =
            Project { name: name_field.text().to_string(), key: key.text().to_string(), ..draft.borrow().clone() };
        let saved = if is_new {
            a.store.create_project_from(NewProject {
                name: draft.name,
                key: draft.key,
                icon: draft.icon,
                color: draft.color,
                theme_colors: draft.theme_colors,
                theme_mode: draft.theme_mode,
                theme_intensity: draft.theme_intensity,
                theme_grain: draft.theme_grain,
            })
        } else {
            a.store.update_project(draft)
        };
        if let Some(saved) = a.act(saved) {
            a.open_project(&saved.id);
            if let Some(window) = weak.upgrade() {
                window.close();
            }
        }
    });
    let on_enter = save.clone();
    name.connect_activate(move |_| on_enter());
    body.append(&buttons(&window, if is_new { "Create" } else { "Save" }, move || save()));
    window.present();
}

/// The one project menu, for the page header and a right-click on a project in the bottom bar.
pub fn project_items(app: &A, project: &Project) -> Vec<Item> {
    let mut items = Vec::new();
    let (a, p) = (app.clone(), project.clone());
    items.push(ui::item("Change Icon…", move || {
        let anchor = if a.sidebar.is_visible() { &a.sidebar } else { &a.page };
        change_icon(&a, anchor, gtk::PositionType::Right, &p);
    }));
    let (a, p) = (app.clone(), project.clone());
    items.push(ui::item("Edit Theme…", move || edit_theme(&a, &p)));
    let (a, p) = (app.clone(), project.clone());
    items.push(ui::item("Project Settings…", move || edit_project(&a, Some(p.clone()))));
    let (at, count) = {
        let s = app.st.borrow();
        (s.projects.iter().position(|p| p.id == project.id).unwrap_or(0), s.projects.len())
    };
    for (title, to) in [("Move left", at.wrapping_sub(1)), ("Move right", at + 1)] {
        if to < count {
            let (a, pid) = (app.clone(), project.id.clone());
            items.push(ui::item(title, move || {
                a.act(a.store.move_project(pid.clone(), to as u32));
            }));
        }
    }
    let (a, pid) = (app.clone(), project.id.clone());
    items.push(ui::item("Archived work items", move || {
        a.open_project(&pid);
        a.go(View::Archived);
    }));
    let (a, p) = (app.clone(), project.clone());
    items.push(ui::item("Export project…", move || export(&a, Some(p.clone()))));
    let (a, pid) = (app.clone(), project.id.clone());
    items.push(ui::item("Archive project", move || {
        a.act(a.store.set_project_archived(pid.clone(), true));
    }));
    let (a, p) = (app.clone(), project.clone());
    items.push(ui::item("Delete project…", move || {
        let (b, pid) = (a.clone(), p.id.clone());
        confirm(
            &a,
            &format!("Delete “{}”?", p.name),
            "The project and all of its work items are deleted. This can't be undone.",
            "Delete",
            move || {
                b.act(b.store.delete_project(pid.clone()));
            },
        );
    }));
    items
}

pub fn settings(app: &A) {
    let (window, body) = modal(app, "Settings", 440);
    let (appearance, accent) = {
        let s = app.st.borrow();
        (s.appearance, s.accent.clone())
    };
    let look = gtk::DropDown::from_strings(&["System", "Light", "Dark"]);
    look.set_selected(appearance.min(2) as u32);
    let a = app.clone();
    look.connect_selected_notify(move |look| {
        a.st.borrow_mut().appearance = look.selected() as u8;
        a.save_settings();
        a.refresh();
    });
    body.append(&field("Appearance", &look));

    // The Mac app's accent choices as dots; the first follows the desktop's accent color.
    let accents = ui::hbox(2);
    let dots: Rc<RefCell<Vec<(&str, gtk::Button)>>> = Rc::default();
    for choice in ACCENTS {
        let color = if choice == "system" { app.system_accent() } else { Rgb::token(choice) };
        let tip = if choice == "system" { "Use the desktop's accent color" } else { choice };
        let (a, all) = (app.clone(), dots.clone());
        let dot = ui::button(&ui::glyph(Glyph::Dot(color), 22), "bare accent", tip, move || {
            a.st.borrow_mut().accent = choice.into();
            a.save_settings();
            a.refresh();
            for (name, dot) in all.borrow().iter() {
                if *name == choice { dot.add_css_class("ob-on") } else { dot.remove_css_class("ob-on") }
            }
        });
        if choice == accent {
            dot.add_css_class("ob-on");
        }
        accents.append(&dot);
        dots.borrow_mut().push((choice, dot));
    }
    body.append(&field("Accent", &accents));

    // The app icons the binary carries: choosing one writes it where launchers look.
    let names: Vec<&str> = crate::assets::ICONS.iter().map(|(name, _)| *name).collect();
    let current = app.st.borrow().icon.clone();
    let wanted = if current.is_empty() { crate::assets::DEFAULT_ICON } else { &current };
    let choice = gtk::DropDown::from_strings(&names);
    choice.set_selected(names.iter().position(|name| *name == wanted).unwrap_or(0) as u32);
    choice.set_tooltip_text(Some("Launchers may show the new icon only after you log in again."));
    let a = app.clone();
    choice.connect_selected_notify(move |choice| {
        let Some(name) = names.get(choice.selected() as usize) else { return };
        match crate::assets::set_icon(name) {
            Ok(()) => {
                a.st.borrow_mut().icon = name.to_string();
                a.save_settings();
                a.refresh();
            }
            Err(error) => a.error(&format!("Couldn't write {}: {error}", crate::assets::icon_path().display())),
        }
    });
    body.append(&field("App icon", &choice));

    let data = ui::hbox(8);
    let a = app.clone();
    data.append(&ui::text_button("Export everything…", "pill", move || export(&a, None)));
    let a = app.clone();
    data.append(&ui::text_button("Import…", "pill", move || import(&a)));
    body.append(&field("Data", &data));
    let path = ui::wrapped(&app.store_path, "dim small", 48);
    path.set_selectable(true);
    body.append(&path);
    body.append(&ui::lbl("A JSON backup is written to Backups beside it once a day.", "dim small"));
    cloudflare_sync(app, &body);

    let archived: Vec<Project> =
        app.store.projects(true).unwrap_or_default().into_iter().filter(|p| p.archived).collect();
    if !archived.is_empty() {
        body.append(&ui::lbl("Archived projects", "strong"));
    }
    for project in archived {
        let row = ui::hbox(8);
        let name = ui::lbl(&project.name, "");
        name.set_hexpand(true);
        row.append(&name);
        let (a, target) = (app.clone(), row.clone());
        row.append(&ui::text_button("Restore", "pill", move || {
            if a.act(a.store.set_project_archived(project.id.clone(), false)).is_some() {
                target.set_visible(false);
            }
        }));
        body.append(&row);
    }
    window.present();
}

/// Settings' Cloudflare D1 part: each field saves as it changes; the sync itself runs in `sync`.
fn cloudflare_sync(app: &A, body: &gtk::Box) {
    body.append(&ui::lbl("Cloudflare sync", "strong"));
    let config = app.sync.config.borrow().clone();
    let on = gtk::Switch::new();
    on.set_active(config.enabled);
    on.set_halign(gtk::Align::Start);
    let a = app.clone();
    on.connect_active_notify(move |on| {
        a.sync.config.borrow_mut().enabled = on.is_active();
        a.sync.save();
    });
    body.append(&field("Sync", &on));

    let account = gtk::Entry::new();
    account.set_text(&config.account);
    let database = gtk::Entry::new();
    database.set_text(&config.database);
    database.set_placeholder_text(Some("D1 database id"));
    let token = gtk::PasswordEntry::new();
    token.set_text(&config.token);
    token.set_show_peek_icon(true);
    let save = {
        let (a, account, database, token) = (app.clone(), account.clone(), database.clone(), token.clone());
        move || {
            {
                let mut config = a.sync.config.borrow_mut();
                config.account = account.text().trim().to_string();
                config.database = database.text().trim().to_string();
                config.token = token.text().trim().to_string();
            }
            a.sync.save();
        }
    };
    let s = save.clone();
    account.connect_changed(move |_| s());
    let s = save.clone();
    database.connect_changed(move |_| s());
    token.connect_changed(move |_| save());
    body.append(&field("Account id", &account));
    body.append(&field("Database", &database));
    body.append(&field("API token", &token));

    let row = ui::hbox(8);
    let status = ui::wrapped(&app.sync.status(), "dim small", 36);
    status.set_hexpand(true);
    status.set_xalign(0.0);
    app.sync.label.replace(status.downgrade());
    row.append(&status);
    let a = app.clone();
    row.append(&ui::text_button("Sync now", "pill", move || crate::sync::run(&a, None)));
    body.append(&row);
    body.append(&ui::lbl(
        "The token needs D1 Edit. It is kept beside the data file, readable only by you, never in exports.",
        "dim small",
    ));
}

pub fn export(app: &A, project: Option<Project>) {
    let name = project.as_ref().map(|p| format!("OpenBoard {}.json", p.key)).unwrap_or("OpenBoard.json".into());
    let dialog = gtk::FileDialog::builder().title("Export").initial_name(name).build();
    let a = app.clone();
    dialog.save(Some(&app.win), gio::Cancellable::NONE, move |file| {
        let Some(path) = file.ok().and_then(|f| f.path()) else { return };
        let json = match &project {
            Some(p) => a.store.export_project_json(p.id.clone()),
            None => a.store.export_json(),
        };
        match json {
            Ok(json) => {
                if let Err(error) = std::fs::write(&path, json) {
                    a.error(&format!("Couldn't write {}: {error}", path.display()));
                }
            }
            Err(error) => a.error(&error.to_string()),
        }
    });
}

pub fn import(app: &A) {
    let dialog = gtk::FileDialog::builder().title("Import").build();
    let a = app.clone();
    dialog.open(Some(&app.win), gio::Cancellable::NONE, move |file| {
        let Some(path) = file.ok().and_then(|f| f.path()) else { return };
        let json = match std::fs::read_to_string(&path) {
            Ok(json) => json,
            Err(error) => return a.error(&format!("Couldn't read {}: {error}", path.display())),
        };
        let ask = gtk::AlertDialog::builder()
            .message("Import this file?")
            .detail(
                "Merge adds its items and overwrites items with the same id. Replace deletes everything here first.",
            )
            .buttons(["Cancel", "Merge", "Replace everything"])
            .cancel_button(0)
            .default_button(1)
            .modal(true)
            .build();
        let b = a.clone();
        ask.choose(Some(&a.win), gio::Cancellable::NONE, move |choice| {
            let mode = match choice {
                Ok(1) => ImportMode::Merge,
                Ok(2) => ImportMode::Replace,
                _ => return,
            };
            // Replace can't be undone from the app: keep what was here first, or don't replace.
            if mode == ImportMode::Replace && !b.write_backup("before import") {
                return b.error("Couldn't write a backup first, so nothing was replaced.");
            }
            if let Some(summary) = b.act(b.store.import_json(json.clone(), mode)) {
                b.error(&format!("Imported {} projects and {} work items.", summary.projects, summary.tasks));
            }
        });
    });
}

/// The Ctrl K bar: searches every project, and runs commands.
pub fn palette(app: &A) {
    let window = gtk::Window::builder().transient_for(&app.win).modal(true).decorated(false).default_width(560).build();
    window.add_css_class("ob-dialog-ob");
    let body = ui::vbox(6);
    body.set_margin_top(10);
    body.set_margin_bottom(10);
    body.set_margin_start(10);
    body.set_margin_end(10);
    let entry = gtk::Entry::new();
    entry.set_placeholder_text(Some("Search work items, projects, and commands"));
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::Browse);
    body.append(&entry);
    body.append(&list);
    window.set_child(Some(&body));

    let actions: Rc<RefCell<Vec<Run>>> = Rc::default();
    let fill = {
        let (a, list, actions) = (app.clone(), list.clone(), actions.clone());
        move |query: &str| {
            list.remove_all();
            let mut rows: Vec<(gtk::Widget, String, String, Run)> = Vec::new();
            let query = query.trim();
            if !query.is_empty() {
                let found = a.store.search(query.to_string(), 12).unwrap_or_default();
                let projects = a.st.borrow().projects.clone();
                for project in found.projects {
                    let (b, pid) = (a.clone(), project.id.clone());
                    rows.push((
                        ui::project_tile(&project, 16).upcast(),
                        project.name.clone(),
                        "Project".into(),
                        Rc::new(move || b.open_project(&pid)),
                    ));
                }
                for task in found.tasks {
                    let key = projects.iter().find(|p| p.id == task.project_id).map(|p| p.key.as_str()).unwrap_or("");
                    let b = a.clone();
                    rows.push((
                        ui::glyph(Glyph::Kind(task.kind), 16).upcast(),
                        task.title.clone(),
                        format!("{key}-{}", task.number),
                        Rc::new(move || b.open_task(&task)),
                    ));
                }
                for module in found.modules {
                    let b = a.clone();
                    rows.push((
                        ui::icon("cube").upcast(),
                        module.name.clone(),
                        "Module".into(),
                        Rc::new(move || {
                            b.open_project(&module.project_id);
                            b.show_items(crate::Filter::module(&module.id));
                        }),
                    ));
                }
            }
            let commands: [Command; 9] = [
                ("New work item", "Ctrl N", |a| new_task(a, None)),
                ("New project", "Ctrl Shift N", |a| edit_project(a, None)),
                ("Go to Home", "Ctrl 0", |a| a.go(View::Home)),
                ("Show as Kanban", "", |a| a.set_list(false)),
                ("Show as List", "", |a| a.set_list(true)),
                ("Hide or show the sidebar", "Ctrl S", |a| a.toggle_sidebar()),
                ("Settings", "Ctrl ,", settings),
                ("Export everything…", "Ctrl Shift E", |a| export(a, None)),
                ("Import…", "Ctrl Shift I", import),
            ];
            let wanted = query.to_lowercase();
            for (title, shortcut, run) in commands {
                if title.to_lowercase().contains(&wanted) {
                    let b = a.clone();
                    rows.push((ui::icon("chevron").upcast(), title.into(), shortcut.into(), Rc::new(move || run(&b))));
                }
            }
            let mut runs = Vec::new();
            for (icon, title, trailing, run) in rows {
                let row = ui::hbox(10);
                row.set_margin_top(5);
                row.set_margin_bottom(5);
                row.set_margin_start(6);
                row.set_margin_end(6);
                row.append(&icon);
                let label = ui::lbl(&title, "");
                label.set_hexpand(true);
                row.append(&label);
                row.append(&ui::lbl(&trailing, "dim small"));
                list.append(&row);
                runs.push(run);
            }
            actions.replace(runs);
            list.select_row(list.row_at_index(0).as_ref());
        }
    };
    fill("");
    let refill = fill.clone();
    entry.connect_changed(move |entry| refill(&entry.text()));

    let run = {
        let (weak, list, actions) = (window.downgrade(), list.clone(), actions.clone());
        Rc::new(move || {
            let index = list.selected_row().map(|row| row.index()).unwrap_or(0) as usize;
            let action = actions.borrow().get(index).cloned();
            if let Some(window) = weak.upgrade() {
                window.close();
            }
            if let Some(action) = action {
                action();
            }
        })
    };
    let on_enter = run.clone();
    entry.connect_activate(move |_| on_enter());
    let on_click = run.clone();
    list.connect_row_activated(move |_, _| on_click());

    // Up and Down move the selection while the caret stays in the field.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (weak, rows) = (window.downgrade(), list.clone());
    keys.connect_key_pressed(move |_, key, _, _| {
        let step = match key {
            gdk::Key::Escape => {
                if let Some(window) = weak.upgrade() {
                    window.close();
                }
                return glib::Propagation::Stop;
            }
            gdk::Key::Down => 1,
            gdk::Key::Up => -1,
            _ => return glib::Propagation::Proceed,
        };
        let at = rows.selected_row().map(|row| row.index()).unwrap_or(0);
        if let Some(row) = rows.row_at_index(at + step) {
            rows.select_row(Some(&row));
        }
        glib::Propagation::Stop
    });
    window.add_controller(keys);
    window.present();
}
