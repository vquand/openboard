//! Two-way sync through a Cloudflare D1 database, off until it is set up in Settings.
//!
//! Each push stores the whole JSON export as one row of `snapshots`; the newest 14 are kept. A
//! sync compares this machine's data with what it last synced, and the newest row with the one it
//! last saw: only one side changed, that side wins; both changed, the person picks, and the side
//! not picked is written to Backups. Writes are noticed through a connection of our own, whose
//! `data_version` moves on every write (the window's, agents', the command's), and a push waits
//! for 30 s without writes, so twenty items from an agent sync once.

use std::cell::{Cell, RefCell};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gtk::{gio, glib};
use gtk4 as gtk;
use openboard_core::{ImportMode, ProjectStore};
use serde_json::{Value, json};

use crate::A;

/// A push waits for this long without writes,
const QUIET: Duration = Duration::from_secs(30);
/// but no longer than this after the first unsynced write, so steady editing still syncs.
const LONGEST: Duration = Duration::from_secs(300);
/// How often D1 is asked whether another machine pushed.
const CHECK: Duration = Duration::from_secs(300);
const KEPT: i64 = 14;

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Config {
    pub enabled: bool,
    pub account: String,
    pub database: String,
    pub token: String,
    /// This machine's name in D1, so its own pushes don't read as another machine's.
    pub device: String,
    /// The newest snapshot this machine pushed or took, and its data's fingerprint then.
    pub last_id: i64,
    pub last_hash: u64,
}

impl Config {
    fn parse(text: &str) -> Config {
        let mut config = Config::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            match key {
                "enabled" => config.enabled = value == "true",
                "account" => config.account = value.into(),
                "database" => config.database = value.into(),
                "token" => config.token = value.into(),
                "device" => config.device = value.into(),
                "last_id" => config.last_id = value.parse().unwrap_or(0),
                "last_hash" => config.last_hash = value.parse().unwrap_or(0),
                _ => {}
            }
        }
        config
    }

    fn text(&self) -> String {
        format!(
            "enabled={}\naccount={}\ndatabase={}\ntoken={}\ndevice={}\nlast_id={}\nlast_hash={}\n",
            self.enabled, self.account, self.database, self.token, self.device, self.last_id, self.last_hash
        )
    }

    fn ready(&self) -> bool {
        self.enabled && !self.account.is_empty() && !self.database.is_empty() && !self.token.is_empty()
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Nothing,
    Push,
    Pull,
    Conflict,
}

/// What to do, given this data's fingerprint and D1's newest row (id, device).
pub fn decide(config: &Config, hash: u64, latest: Option<(i64, &str)>) -> Action {
    let local = hash != config.last_hash;
    let remote = latest.is_some_and(|(id, device)| id != config.last_id && device != config.device);
    match (local, remote) {
        (false, false) => Action::Nothing,
        (true, false) => Action::Push,
        (false, true) => Action::Pull,
        (true, true) => Action::Conflict,
    }
}

/// True once writes have been quiet long enough, or have gone on too long without a sync.
pub fn push_due(now: Instant, first: Instant, last: Instant) -> bool {
    now.duration_since(last) >= QUIET || now.duration_since(first) >= LONGEST
}

/// FNV-1a over the export without its time stamp: equal data, equal number, on every build.
pub fn fingerprint(json: &str) -> u64 {
    json.lines()
        .filter(|line| !line.contains("\"exported_at\""))
        .flat_map(|line| line.bytes().chain(*b"\n"))
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3))
}

/// What a sync found, carried back from the worker thread.
enum Step {
    Same,
    Pushed {
        id: i64,
        hash: u64,
    },
    /// Another machine's snapshot, to load here; or, with a conflict, to choose against.
    Remote {
        id: i64,
        device: String,
        json: String,
        conflict: bool,
    },
}

pub struct Sync {
    pub config: RefCell<Config>,
    path: PathBuf,
    /// A connection of our own: its `data_version` moves on every write, the window's too.
    watch: Option<Arc<ProjectStore>>,
    version: Cell<i64>,
    /// The first and latest write not yet synced.
    changes: Cell<Option<(Instant, Instant)>>,
    checked: Cell<Option<Instant>>,
    /// When "Later" was picked on a conflict: no automatic sync until the next check.
    later: Cell<Option<Instant>>,
    busy: Cell<bool>,
    status: RefCell<String>,
    /// The Settings line that shows `status`, while Settings is open.
    pub label: RefCell<glib::WeakRef<gtk::Label>>,
}

impl Sync {
    pub fn new(store_path: &str) -> Sync {
        let path = Path::new(store_path).parent().unwrap_or(Path::new(".")).join("cloudflare-sync");
        let mut config = Config::parse(&std::fs::read_to_string(&path).unwrap_or_default());
        if config.device.is_empty() {
            let random = glib::uuid_string_random();
            config.device = format!("{}-{}", glib::host_name(), &random[..8]);
        }
        let watch = ProjectStore::open(store_path.to_string()).ok();
        let version = watch.as_ref().and_then(|w| w.data_version().ok()).unwrap_or(0);
        Sync {
            config: RefCell::new(config),
            path,
            watch,
            version: Cell::new(version),
            changes: Cell::new(None),
            checked: Cell::new(None),
            later: Cell::new(None),
            busy: Cell::new(false),
            status: RefCell::new("Not synced yet.".into()),
            label: RefCell::default(),
        }
    }

    /// Writes the settings, the token among them, readable only by this user.
    pub fn save(&self) {
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&self.path)
            .and_then(|mut file| file.write_all(self.config.borrow().text().as_bytes()));
        if let Err(error) = written {
            self.set_status(&format!("Couldn't save {}: {error}", self.path.display()));
        }
    }

    pub fn status(&self) -> String {
        self.status.borrow().clone()
    }

    fn set_status(&self, text: &str) {
        self.status.replace(text.into());
        if let Some(label) = self.label.borrow().upgrade() {
            label.set_label(text);
        }
    }
}

/// Called once a second: notes writes, and syncs when a push or a check is due.
pub fn tick(app: &A) {
    let sync = &app.sync;
    let now = Instant::now();
    let version = sync.watch.as_ref().and_then(|w| w.data_version().ok()).unwrap_or(0);
    if version != sync.version.replace(version) {
        let first = sync.changes.get().map_or(now, |(first, _)| first);
        sync.changes.set(Some((first, now)));
    }
    if sync.busy.get() || !sync.config.borrow().ready() {
        return;
    }
    if sync.later.get().is_some_and(|at| now.duration_since(at) < CHECK) {
        return;
    }
    let due = match sync.changes.get() {
        Some((first, last)) => push_due(now, first, last),
        None => sync.checked.get().is_none_or(|at| now.duration_since(at) >= CHECK),
    };
    if due {
        run(app, None);
    }
}

/// Syncs now; `force` skips the comparison (Push after "Keep this computer").
pub fn run(app: &A, force: Option<Action>) {
    let sync = &app.sync;
    if !sync.config.borrow().ready() {
        return sync.set_status("Turn sync on and fill in the account id, database, and API token.");
    }
    if sync.busy.replace(true) {
        return;
    }
    sync.changes.set(None);
    sync.checked.set(Some(Instant::now()));
    let json = match app.store.export_json() {
        Ok(json) => json,
        Err(error) => {
            sync.busy.set(false);
            return sync.set_status(&format!("Couldn't export: {error}"));
        }
    };
    sync.set_status("Syncing…");
    let config = sync.config.borrow().clone();
    let a = app.clone();
    glib::MainContext::default().spawn_local(async move {
        let step = gio::spawn_blocking(move || step(&config, json, force)).await;
        let step = step.unwrap_or_else(|_| Err("The sync stopped unexpectedly.".into()));
        finish(&a, step);
    });
}

fn finish(app: &A, step: Result<Step, String>) {
    let sync = &app.sync;
    let now = glib::DateTime::now_local().ok().and_then(|t| t.format("%H:%M").ok()).unwrap_or_default();
    match step {
        Err(error) => {
            eprintln!("openboard: sync: {error}");
            sync.set_status(&format!("Sync failed: {error}"));
            // Tried again after a quiet spell, not only at the next check.
            sync.changes.set(Some((Instant::now(), Instant::now())));
        }
        Ok(Step::Same) => sync.set_status(&format!("Up to date at {now}.")),
        Ok(Step::Pushed { id, hash }) => {
            remember(app, id, hash);
            sync.set_status(&format!("Pushed at {now}."));
        }
        Ok(Step::Remote { id, device, json, conflict: false }) => take(app, id, &device, &json),
        Ok(Step::Remote { id, device, json, conflict: true }) => return ask(app, id, device, json),
    }
    sync.busy.set(false);
}

fn remember(app: &A, id: i64, hash: u64) {
    {
        let mut config = app.sync.config.borrow_mut();
        config.last_id = id;
        config.last_hash = hash;
    }
    app.sync.save();
}

/// Loads another machine's snapshot over this one's data, keeping this one in Backups first.
fn take(app: &A, id: i64, device: &str, json: &str) {
    if !app.write_backup("before sync") {
        return app.sync.set_status("Couldn't write a backup first, so nothing was replaced.");
    }
    if app.act(app.store.import_json(json.to_string(), ImportMode::Replace)).is_none() {
        return app.sync.set_status(&format!("Couldn't load the data from {device}."));
    }
    let hash = app.store.export_json().map(|json| fingerprint(&json)).unwrap_or(0);
    remember(app, id, hash);
    app.sync.set_status(&format!("Took the data from {device}."));
}

fn ask(app: &A, id: i64, device: String, json: String) {
    let ask = gtk::AlertDialog::builder()
        .message("Both computers changed since the last sync")
        .detail(format!(
            "Keep the data on this computer, or take the data from {device}? The one you don't keep is saved to Backups."
        ))
        .buttons(["Later", "Keep this computer's", "Take the other's"])
        .cancel_button(0)
        .default_button(1)
        .modal(true)
        .build();
    let a = app.clone();
    ask.choose(Some(&app.win), gio::Cancellable::NONE, move |choice| {
        a.sync.busy.set(false);
        match choice {
            Ok(1) => {
                // Today's own backup first: the other computer's file below would stand in for it.
                a.write_backup("");
                let backup = a.backups().join(format!("OpenBoard {} from {device}.json", crate::ui::today()));
                if std::fs::create_dir_all(a.backups()).and_then(|()| std::fs::write(&backup, &json)).is_err() {
                    return a
                        .sync
                        .set_status("Couldn't save the other computer's data to Backups, so nothing was pushed.");
                }
                run(&a, Some(Action::Push));
            }
            Ok(2) => take(&a, id, &device, &json),
            // Asked again at the next check, not after every edit until then.
            _ => {
                a.sync.later.set(Some(Instant::now()));
                a.sync.set_status("Waiting: both computers changed.");
            }
        }
    });
}

/// The network part, on a worker thread.
fn step(config: &Config, json: String, force: Option<Action>) -> Result<Step, String> {
    let d1 = D1::new(config);
    d1.query(
        "CREATE TABLE IF NOT EXISTS snapshots (id INTEGER PRIMARY KEY AUTOINCREMENT, taken_at TEXT NOT NULL, device TEXT NOT NULL, json TEXT NOT NULL)",
        vec![],
    )?;
    let rows = d1.query("SELECT id, device FROM snapshots ORDER BY id DESC LIMIT 1", vec![])?;
    let latest = rows.first().and_then(|row| Some((row["id"].as_i64()?, row["device"].as_str()?.to_string())));
    let hash = fingerprint(&json);
    match force.unwrap_or_else(|| decide(config, hash, latest.as_ref().map(|(id, d)| (*id, d.as_str())))) {
        Action::Nothing => Ok(Step::Same),
        Action::Push => {
            let rows = d1.query(
                "INSERT INTO snapshots (taken_at, device, json) VALUES (datetime('now'), ?, ?) RETURNING id",
                vec![json!(config.device), json!(json)],
            )?;
            let id = rows.first().and_then(|row| row["id"].as_i64()).ok_or("D1 didn't return the new row.")?;
            d1.query("DELETE FROM snapshots WHERE id <= ?", vec![json!(id - KEPT)])?;
            Ok(Step::Pushed { id, hash })
        }
        action @ (Action::Pull | Action::Conflict) => {
            let (id, device) = latest.ok_or("D1 has no snapshot.")?;
            let rows = d1.query("SELECT json FROM snapshots WHERE id = ?", vec![json!(id)])?;
            let json = rows.first().and_then(|row| row["json"].as_str()).ok_or("The snapshot is gone.")?;
            Ok(Step::Remote { id, device, json: json.to_string(), conflict: action == Action::Conflict })
        }
    }
}

struct D1 {
    agent: ureq::Agent,
    url: String,
    token: String,
}

impl D1 {
    fn new(config: &Config) -> D1 {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(60)))
            .build()
            .into();
        let url = format!(
            "https://api.cloudflare.com/client/v4/accounts/{}/d1/database/{}/query",
            config.account.trim(),
            config.database.trim()
        );
        D1 { agent, url, token: config.token.trim().to_string() }
    }

    /// One statement; the rows it returned.
    fn query(&self, sql: &str, params: Vec<Value>) -> Result<Vec<Value>, String> {
        let body = json!({ "sql": sql, "params": params }).to_string();
        let mut response = self
            .agent
            .post(&self.url)
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("Content-Type", "application/json")
            .send(&body)
            .map_err(|error| error.to_string())?;
        let status = response.status();
        let text = response.body_mut().read_to_string().map_err(|error| error.to_string())?;
        let answer: Value = serde_json::from_str(&text).map_err(|_| format!("Cloudflare answered {status}."))?;
        if answer["success"] != true {
            let message = answer["errors"][0]["message"].as_str().unwrap_or("no reason given");
            return Err(format!("Cloudflare answered {status}: {message}"));
        }
        Ok(answer["result"][0]["results"].as_array().cloned().unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synced() -> Config {
        Config { device: "here".into(), last_id: 5, last_hash: 7, ..Config::default() }
    }

    #[test]
    fn the_side_that_changed_wins() {
        let config = synced();
        assert_eq!(decide(&config, 7, Some((5, "here"))), Action::Nothing);
        assert_eq!(decide(&config, 7, None), Action::Nothing);
        assert_eq!(decide(&config, 8, Some((5, "here"))), Action::Push);
        assert_eq!(decide(&config, 8, None), Action::Push);
        assert_eq!(decide(&config, 7, Some((6, "there"))), Action::Pull);
        assert_eq!(decide(&config, 8, Some((6, "there"))), Action::Conflict);
        // Our own push, even one we didn't get to note, is not another machine's change.
        assert_eq!(decide(&config, 7, Some((6, "here"))), Action::Nothing);
    }

    #[test]
    fn a_new_computer_asks_before_mixing_with_existing_data() {
        let config = Config { device: "new".into(), ..Config::default() };
        assert_eq!(decide(&config, 1, None), Action::Push);
        assert_eq!(decide(&config, 1, Some((3, "old"))), Action::Conflict);
    }

    #[test]
    fn a_burst_of_writes_pushes_once_it_is_quiet() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        assert!(!push_due(at(10), at(0), at(5)));
        assert!(push_due(at(35), at(0), at(5)));
        // Writes every few seconds still push after five minutes.
        assert!(!push_due(at(299), at(0), at(298)));
        assert!(push_due(at(300), at(0), at(298)));
    }

    #[test]
    fn the_fingerprint_ignores_the_export_time() {
        let a = "{\n  \"exported_at\": 1,\n  \"tasks\": []\n}";
        let b = "{\n  \"exported_at\": 2,\n  \"tasks\": []\n}";
        assert_eq!(fingerprint(a), fingerprint(b));
        assert_ne!(fingerprint(a), fingerprint(&a.replace("[]", "[1]")));
    }

    #[test]
    fn settings_read_back() {
        let config = Config {
            enabled: true,
            account: "a".into(),
            database: "d".into(),
            token: "t".into(),
            device: "here".into(),
            last_id: 3,
            last_hash: u64::MAX,
        };
        assert_eq!(Config::parse(&config.text()), config);
    }
}
