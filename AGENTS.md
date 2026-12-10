# Working with OpenBoard tasks

OpenBoard is a local project manager. You can read and change its work items with the `openboard`
command, or with its MCP server (`openboard mcp`). Both use the same rules as the app, every change
shows in the app within a second, and each edit is kept in the task's History.

## Names

- Projects have a key: `WEB`. Use it wherever a project is asked for (the name works too).
- Tasks have an id: `WEB-12` (project key, dash, number). Ids never change.
- Status is a lane. Use the lane name ("In Progress", "Review") or a status word:
  `backlog`, `todo`, `doing`, `done`. A project may have several lanes of one status.
- Labels and modules are named per project. Unknown names are refused with the list of real ones;
  run `openboard projects` to see them. Agents can't create labels or modules.
- Priority: `none`, `low`, `medium`, `high`, `urgent`. Type: `task`, `bug`, `feature`, `improvement`.
- Due dates are `YYYY-MM-DD`.

## Command

Every command prints JSON. Errors go to stderr with exit code 1 and say what to fix.

```
openboard projects                                  projects, keys, lanes, labels, modules
openboard tasks WEB [--status doing] [--label Bug] [--module Launch] [--all] [--archived]
                                                    open work items in board order (--all adds done,
                                                    --archived lists the archived ones instead)
openboard show WEB-12                               one item with notes and change history
openboard search "header bug" [--limit 20]          search every project
openboard add WEB "Title" [--notes …] [--status todo] [--priority high] [--type bug]
              [--due 2026-12-01] [--label Bug] [--label Design] [--module Launch] [--top]
openboard edit WEB-12 [--title …] [--notes …] [--append-notes …] [--status doing]
              [--priority …] [--type …] [--due 2026-12-01 | --no-due]
              [--label …]… [--add-label …] [--remove-label …] [--module … | --no-module]
openboard move WEB-12 "In Progress"                 same as edit --status
openboard done WEB-12                               move to the Done lane
openboard archive WEB-12                            hide it from the board; kept, with its history
openboard restore WEB-12                            bring an archived item back to its lane
openboard delete WEB-12 --yes                       delete for good (no undo); prefer archive
openboard mcp                                       run as an MCP server on stdin and stdout
```

Notes are Markdown (headings, lists, `- [ ]` checklists, quotes, code, bold, italic, links); the app shows them formatted.

`--label` repeats; on `edit` it replaces all labels, while `--add-label` and `--remove-label`
change some. `--append-notes` adds a paragraph to the notes; prefer it to rewriting `--notes`.

## MCP

Add it to Claude Code with `claude mcp add openboard -- openboard mcp`. Tools: `list_projects`,
`list_tasks`, `get_task`, `search_tasks`, `create_task`, `update_task`, `archive_task`,
`restore_task`. They take the same fields as the command, in snake_case (`append_notes`,
`add_labels`, `include_done`, `archived`). There is no delete tool: archive instead, which the user
can undo in the app.

## Good habits

- Read before you write: `show` the task, or `tasks` the lane, so you don't duplicate work.
- Keep titles short and put detail in notes. Add what you did with `append_notes`.
- Move a task to `doing` when you start it and to `done` when it's finished.
- The data is the user's own. To get rid of a duplicate or dropped item, archive it; delete only
  when the user asks.

## Where the data is

`~/Library/Application Support/OpenBoard/OpenBoard.sqlite` on a Mac, `~/.local/share/OpenBoard/OpenBoard.sqlite`
on Linux, and `%APPDATA%\OpenBoard\OpenBoard.sqlite` on Windows. Pass `--store <path>` or set
`OPENBOARD_STORE` to use another file, for example a copy in `/tmp` for trying things out.

<!-- The app's built-in guide (`openboard help`, the MCP server's instructions) ends above this line. -->

# Working on OpenBoard's code

For agents and people changing OpenBoard itself. A native macOS project manager for one person:
Rust core plus a SwiftUI app, local SQLite data, no server, no Xcode project.

## Layout

- `core/` Rust crate `openboard-core`: models, rules, SQLite (`rusqlite`, bundled), JSON export and import. All logic and validation live here.
  - `src/store.rs` the `ProjectStore` object exported to Swift; task edits record a `TaskChange` each (the task's history). `src/db.rs` schema migrations and queries. `src/transfer.rs` export and import. `src/search.rs` the ⌘K search: every word must match somewhere (title, notes, id, labels, module, cycle, project), ranked, any script.
  - `src/agent.rs` what agents use: tools (`list_projects`, `list_tasks`, `get_task`, `search_tasks`, `create_task`, `update_task`, `archive_task`, `restore_task`, plus `delete_task` for the command only: agents archive instead) that take names people see (`WEB-12`, lane names, label names), the MCP handler, and the command-line parser. `src/bin/openboard.rs` is the `openboard` command (`openboard mcp` serves MCP on stdio). The first part of `AGENTS.md` (above its marker line) is the guide built into the binary (`openboard help`, MCP `instructions`), so keep it in step with the tools.
- `Sources/OpenBoardCore/` and `Sources/OpenBoardCoreFFI/include/` are generated by `build.sh` (UniFFI). Never edit them; they are git-ignored.
- `Sources/OpenBoard/` the SwiftUI app. `AppModel.swift` holds state and calls the store (projects, labels, modules, and lanes in `AppModel+Projects.swift`; work items, export, and import in `AppModel+Tasks.swift`); views stay thin. The loaded arrays are written only in `AppModel.swift` (`reload`, the `replaceLocally` helpers), and `attempt` wraps every store call so a failure shows as `errorMessage`. `Entry.swift` is `@main`: the app, or the agent command when started as `openboard`.
  - Window (`ContentView.swift`): no title bar and no split view. The sidebar and the page sit side by side on one background (sidebar material plus the project theme); the page is a rounded card inset by the page frame (Settings > Appearance, ⌥⌘F), so sidebar and frame read as one surface. The sidebar resizes by its edge (210 to 320 pt) and hides with ⌘S (`model.isSidebarVisible`); hidden, it takes the traffic lights with it and peeks in from the left edge. The selected work item opens in `TaskPanel` (`TaskDetailView.swift`) on the right, on the same background, with Details and History tabs. Title and notes save after a 2 s pause, on Return, on leaving the field, or with the ✓ that shows while they're unsaved; everything else saves at once. The store folds a title or notes change into the previous one to the same field within a minute (`record_text`), so History shows one entry per edit. Replacing the `.sidebar` command group drops groups placed `before: .sidebar`, so the View menu items all live in one `CommandGroup(replacing: .sidebar)`.
  - Navigation: the sidebar (`SidebarView.swift`) works like Arc's Spaces: one project page at a time (its tabs Overview, Board, Modules, Labels, then pins, modules, and labels), project icons along the bottom. `SpacePager.swift` slides pages on a two-finger swipe (a local scroll-event monitor, since SwiftUI has no trackpad swipe) or icon click; pages trail the fingers on a short spring and give way past 45 %, release plays a set-length timing curve, the content switches near the end of a slide while the pages keep their own anchor until it ends (timers, not SwiftUI animation completions, which didn't fire reliably), and only the small pager views read the offset, so nothing heavy redraws mid-slide. `SpaceTheme.swift` holds each project's theme (up to three colors, Auto/Light/Dark sidebar, intensity, grain) and blends two themes by the pager's progress over sidebar and window. `ThemeEditor.swift` is the Arc-style editor popover; it previews live and saves on close. `NewProjectPage.swift` is the New Project form: a sidebar page after the last project (`SpacePager.draftID`, a "+" page on overscroll), backed by `model.projectDraft` and saved only by Create (`create_project_from`). `ProjectMenu.swift` is the one project menu everywhere (its items are data, `ProjectMenu.items`, so `AppKit/SidebarMenuFallback.swift` can show them as an AppKit menu when a right-click in the sidebar brings up no SwiftUI menu); `SpaceBar.swift` is the bottom bar: the project list on the left, the projects in the middle as dots like Arc's (four show, more scroll; the current one shows its icon), New Project on the right; `IconPicker.swift` is Arc's space icon picker (Emoji with search and categories, Icon with filled symbols, trash to clear); project icons never sit on a color tile; a project without an icon (the picker's trash) shows a folder on pages and a dot in the bottom bar; `ProjectList.swift` is the list of all projects (⌘P, the list button in the bottom bar); `ManageProjectsView.swift` reorders, archives, and restores. `Pins.swift`: pinned tasks, cycles, and modules, and `SidebarSection` (folding titles). `PaletteCommand` (`PaletteCommands.swift`) lists the commands ⌘K can run. Liquid Glass goes through `Theme.swift`: `liquidGlass(in:)` for surfaces (cards, the task panel's groups), `glassButton()` and `glassMenu()` for buttons and menus (`GlassCapsuleButtonStyle`, a capsule of glass sized by the control size; prominent tints it with the accent; bordered on macOS 15). Every button and menu we style is glass (except the bottom bar's two end icons, bare like Arc's): icon-only ones round (`glassButton(circle: true)`, `glassMenu(circle: true)`), text ones capsules; tabs are `GlassTabs`, dates `GlassDatePicker`, the ⌘K panel and Home/Overview/Modules/Labels cards glass. No `.borderless`/link-style buttons, materials, or segmented pickers in the app's own UI. Native controls (forms, toggles, sliders, Settings, alerts) already draw in the macOS 26 style. `tools/snap.sh` can't capture glass (and pages with glass menus come out without their header), so check glass on screen. Tab views live in `ProjectView.swift` and `PlanningViews.swift`. Cycles were removed from the app; Rust still stores and exports them so old data isn't lost. Work items show as Kanban (`BoardView`, backlog as the first column) or List. `TaskPanel` is the inspector, `NewTaskSheet` the create modal, `SearchPalette` the ⌘K search across all projects (projects, work items, modules) and command bar. Notes are Markdown, edited like Obsidian's Live Preview (`Markdown.swift`): `MarkdownEditor` is an AppKit text view (TextKit 1) where the line with the caret shows its Markdown and the other lines, or all of them once focus leaves, show formatted; `MarkdownStyler` sets the styles and marks characters to hide or draw as a bullet or box, and the layout manager delegate does the hiding. Headings, lists, checklists, quotes, fenced and inline code, rules, bold, italic, strikethrough, links; ⌘B and ⌘I wrap the selection. A fenced block (```` ```yaml ````) is one rounded panel drawn behind its lines (`drawBackground`), with a copy button, the language as its label, and colors from `SyntaxHighlighter` (keywords, strings, numbers, comments, keys, tags; per line, about 25 languages). The editor is as tall as its text (`sizeThatFits`). `MARKDOWN` lines and `notes-editing-*.png` check it. `NewTaskSheet` is the work item sheet (820 wide): it creates a new item (`TaskDraft`), or edits a selected one opened from the task panel's expand button or Task › Open… (⌘O) (`TaskDraft(editing:)`, saved by `AppModel.apply`). Return in the title creates or saves. Shared card parts and menus: `TaskParts.swift`; chips, type and priority icons, palette, and `FlowLayout`: `Theme.swift`.
  - Board dragging (`BoardDrag.swift`) is a plain `DragGesture`, not system drag and drop: the lifted card is a live overlay. On release the task moves at once (lanes reflow while the overlay glides, 0.17 s on a timing curve, not a spring, so it ends on time), the real card waits invisible in its slot, and it takes the overlay's place in the same frame. System drag and drop drops its image on mouse-up and the card reappears elsewhere, which reads as a jump. Lane items carry their own bottom gap instead of stack spacing, so a collapsed dragged card leaves no gap. `tools/snap.sh` logs `DROP` lines; every gap must be 0.
  - The Dock icon (`DockIcon.swift`) is always set at run time (256 px in an 8-bit context, 256 KB), even when it matches the icon `build.sh` baked in (`OAIconStyle`, `OAIconLook`), so it never shows in macOS 26's gray box for icons it can't use as they are. The bundle's `.icns` (`AppIconBundleArt`) stays out of that box too: full-color PNGs (macOS 26 boxes grayscale ones), the tile on the 824-in-1024 grid, no shadow or outline. Check with `NSWorkspace.shared.icon(forFile:)` on a fresh copy with its own bundle id (icons are cached).
  - App icons: 10 drawn styles in black and white, each in a Light look (white tile) and a Dark look (black tile), in `AppIconArt.swift` (shared with `tools/make_icon.swift`, so SwiftUI only, no SF Symbols: their license bars icon use). Settings › Icon picks style and look; the look is the user's choice and doesn't follow the system's dark mode. `DockIcon.swift` shows the choice in the Dock. `build.sh` bakes the choice (or `APP_ICON=<style>`, `APP_ICON_LOOK=light|dark`) into the `.icns`.
  - Settings: keys, defaults, and option enums in `Settings.swift`; the window in `SettingsView.swift`, laid out like System Settings: the panes in a fixed 200 pt sidebar under a search field (⌘F), the pane on the right on one surface with its title (the toolbar background is hidden), in a 720 by 560 window; a pane taller than that scrolls. The sidebar doesn't resize or fold: `navigationSplitViewColumnWidth` (min = max; it only takes effect as the sidebar's outermost modifier) fixes its width, and `FixedSidebar` (`AppKit/`) keeps the AppKit split view item from collapsing, which SwiftUI turns back on as it updates. `SettingsCatalog.swift` lists every control with its label, pane, and search keywords; the window takes its labels from it and each row carries `.settingAnchor` (an id to scroll to and the highlight). Typing in the sidebar lists the matches by pane, and picking one, or Return for the first, opens its pane, scrolls to the row, and highlights it; ⌘K finds settings too and hands one over through `model.revealedSetting`. `SETTINGS` lines check both; per-project name, key, icon, color, and labels in `ProjectSettingsView.swift`. Views read settings with `@AppStorage`; the model reads `model.defaults`. Test runs use their own cleared defaults suite.
  - Design: task ids like `WEB-12`, type icons, colored state icons, signal-bar priorities, bordered property chips, Filters and Display menus, cycles and modules. Keep it lean: no members, views, pages, or analytics dashboards.
- `linux/` the Linux app, crate `openboard-linux`: GTK 4 through `gtk4-rs`, no libadwaita, on the same core by path. One executable, `openboard`: the window without arguments, the agent command with them.
  - `main.rs` holds `State` and `App`. There is no widget state to keep in step: `App::refresh` reloads from the store and rebuilds sidebar, page, and task panel on the next idle (a board is a few hundred widgets). Scroll positions survive through named `Adjustment`s (`App::adjustment`); the task panel is rebuilt only when what it shows changes (`panel::Key`), so typing and focus survive, and its fields save by reading the task at that moment (`App::edit_task`), never a copy from when the widget was built.
  - `assets.rs` what the binary carries: the Inter font (`fonts/`, SIL OFL), loaded for this process only through fontconfig before GTK starts, and the app icons from `site/shared/icons` for Settings; the first run of a bare binary puts the icon where launchers look.
  - `ui.rs`: widget builders, the icons (drawn with Cairo on a 16 by 16 grid in the text color: no icon theme, no image files), colors, dates, and `stylesheet`, which mixes each project's theme into opaque named colors in front of `style.css`. CSS classes carry an `ob-` prefix because desktop themes style `.card`, `.sidebar`, and `.title`; the provider sits above the user's `gtk.css` for the same reason.
  - `sync.rs` optional two-way sync through Cloudflare D1 (Settings): each push stores the whole JSON export as a row of `snapshots` (newest 14 kept), after 30 s without writes (seen through its own connection's `data_version`, so agents' writes count) or 5 min of steady ones; D1 is checked every 5 min. Only one side changed: it wins (a pull backs up first and imports with Replace); both: the person picks, and the other side goes to Backups. Settings and token in `cloudflare-sync` beside the store (0600). HTTP is `ureq` with rustls.
  - `pages.rs` Home, Overview, Kanban, List, Modules, Labels, archived items. `panel.rs` the task panel. `dialogs.rs` prompts, the work item and project forms, Settings, Ctrl K, export, import. `sidebar.rs`.
  - It draws with Cairo unless `GSK_RENDERER` is set (the numbers are in the README and beside the line in `main`). Below 1100 px wide (`State::compact`, half a screen when tiled) the sidebar gives way to an open task panel and Home stacks.
  - Check: `cd linux && cargo test && cargo clippy --all-targets`, then look at the window in light and dark with `OPENBOARD_STORE` on a copy in `/tmp`. `linux/install.sh` builds and installs for the user; in a release download it installs the binary beside it (`release.yml` packs it).
- `samples/sample-data.json` is an export file with test data (5 projects, cycles, modules, labels). A Rust test imports it, so keep it in step with the export format.
- Lanes: every project has one Backlog lane plus board lanes typed To Do, In Progress, or Done. A task's status is always its lane's type; Rust keeps them in sync.
- `site/` the website: one landing page (`index.html`, `styles.css`, `main.js`, and `theme.js`, a working copy of the theme editor that recolors a small window), plain HTML/CSS/JS with no build step, showing the app's light look. `site/shared/` holds `facts.js` (the numbers and links), `clips/` (videos), `shots/`, and `icons/`. Downloads link to `releases/latest/download/OpenBoard.dmg`.

## Toolchain

- Command Line Tools only, no Xcode. Rust via Homebrew `rustup` (keg-only: `/opt/homebrew/opt/rustup/bin`; `build.sh` adds it to PATH).
- Use `@ViewState`, not `@State`: the `@State` macro needs Xcode's SwiftUIMacros plugin. See `ViewState.swift`.
- Run cargo from inside `core/` so `core/.cargo/config.toml` (macOS 15 deployment target) and `core/uniffi.toml` apply.
- Minimum macOS 15: keep `Package.swift`, `Info.plist.in`, and `core/.cargo/config.toml` in sync.

## Build and check

- Rust tests: `cd core && cargo test`. Every rule gets a test here first. The core is formatted with `cargo fmt` (`core/rustfmt.toml`) and has no clippy warnings; CI checks both (`cargo clippy --all-targets -- -D warnings`).
- Agents: the command is the app's own executable started under the name `openboard` (`Entry.swift` checks the name and calls `run_command_line`, which is `core/src/cli.rs`; `src/bin/openboard.rs` is the same for `cargo run` and CI). `build.sh` makes `OpenBoard.app/Contents/Helpers/openboard` a link to `MacOS/OpenBoard` (not in `MacOS/`: the disk ignores case) and links `~/.local/bin/openboard` to it. As an MCP server it rests at about 2 MB. It writes the real store by default; test it with `--store` on a copy in `/tmp` (copy the `-wal` file too). The app polls `PRAGMA data_version` once a second and reloads when another connection wrote; `tools/snap.sh` checks this and logs `AGENT` and `ARCHIVE` lines. Archived tasks (`archived_at`) are left out of `tasks`, search, and the board; `archived_tasks` lists them.
- Build and install: `./build.sh` (`--open` restarts the app, `--dmg` writes `dist/OpenBoard-<version>.dmg`, `--clean` removes all build output and stops). `VERSION=x.y.z` stamps a version (the release workflow passes the tag). Release builds stay small: symbols stripped (`strip`), the snapshot and stress runners and sample data left out of shipped builds (`--dmg`; plain `./build.sh` keeps them for `tools/`), Rust at `opt-level = "s"` (10 % slower than 3 on a 4,000-task search, `"z"` was 60 %), Swift at `-Osize`, and the system SQLite instead of a bundled copy (macOS only; Linux CI bundles it). The shipped app is 3.6 MB (`./build.sh --dmg`; a local build with test tools is 3.9 MB). After changes that could move the size or idle CPU and memory, measure again and update `site/shared/facts.js` and the README table.
- Memory: `tools/stress.sh [rounds] [actions] [store]` repeats everyday actions (`Testing/StressRunner.swift`; `APP_STRESS_VIEWS=1` counts the window's AppKit views and layers) and prints footprint and malloc per round; it must level off, not climb. The opt-in actions `theme`, `icon`, `plist`, `sheets`, and `sidebar` open and close those (`popovers alive` should stay 0 or 1); `menu`, `swipe`, and `overlays` scan the sidebar with right-clicks (`RIGHTCLICK` lines) after slides, swipes, popovers, and sheets. SwiftUI's `TextField` leaks a few observers each time it joins the window, so fields shown often use `PlainTextField` (`AppKit/`), and views that show one item after another keep their identity instead of `.id(item)`. SwiftUI's `.popover` keeps every popover it showed alive (1 to 3 MB each), so popovers use `appKitPopover` (`AppKit/AppKitPopover.swift`). Board lanes stack their cards lazily. Sidebar rows are tap targets, not `Button`s (a button adds a focus view and focus ring per row). What memory measurement showed, so it isn't redone: an empty window is about 26 MB, the sidebar adds 7 to 9, Home 6 to 7, a board 13 to 15; Liquid Glass costs 0 to 3 MB, SwiftUI `Menu`s 0.4 MB on a board, and allocator settings (`MallocNanoZone`, `malloc_zone_pressure_relief`) nothing. The traffic lights sit at the roomier toolbar position (`TrafficLights` in `AppKit/MainWindow.swift` moves them, since SwiftUI drops a toolbar from a hidden title bar; `WINDOW` lines). The window opts out of Resume (`ApplePersistenceIgnoreState`, `isRestorable = false`): AppKit photographed the whole window after each change (38 MB at a time); `MainWindowSetup` saves the frame by name.
- After every UI change: `tools/snap.sh`, then look at `/tmp/OpenBoard-shots/*-light.png` and `*-dark.png`.
- Tests, seed data (`APP_SEED=1`), and snapshots run only against `APP_STORE` in `/tmp`. Their code lives in `Sources/OpenBoard/Testing/`, compiled only with `TEST_TOOLS` (`TestTools.swift`); `APP_SET=key=value,…` starts a test run with other settings. Never touch the real store in `~/Library/Application Support/OpenBoard/`.
- A change is done when `cargo test` passes, `./build.sh` shows no warnings, and you looked at the light and dark snapshots.

## Rules

- New fields get a migration appended to `MIGRATIONS` in `db.rs` with a default value, so existing data keeps loading. Bump the export `VERSION` in `transfer.rs` when the file shape changes, and keep importing older versions.
- System controls and colors only; the accent is the system accent. SF Symbols for icons inside the app, never in the app icon. `ContentUnavailableView` for empty states.
- Every action has a menu item and a keyboard shortcut (`AppCommands.swift`). ⌘S is our own Hide Sidebar item (no `SidebarCommands()`: there is no split view). SwiftUI re-reads `Commands` only when AppKit updates the menus (before a real key press or when a menu opens); `tools/snap.sh` presses shortcuts through the menu after forcing that update and logs `SHORTCUT`, `SEARCH`, `NEWPROJECT`, `PROJECTMENU`, `PROJECTLIST`, `PINS`, `COMMAND`, `RENAME`, `HISTORY`, `MODAL`, `CREATE`, `MARKDOWN`, and `EDIT` lines to check.
- One thing open over the window at a time: the search bar, every sheet, the theme and icon popovers, and the prompts are model state whose `didSet` calls `opened(_:)` (`AppModel.swift`), which closes the rest. A new one of these gets a `Presentation` case there. `MODAL` lines show ⌘K, ⌘N, and ⌥⌘P swapping, sheets included.
- Avoid `⌘⌫` and other text-editing shortcuts for destructive menu items: they fire while typing in a field.

# The Windows app

`windows/` is the native Windows port: WinUI 3 on the Windows App SDK, in C# (.NET 8), on the same Rust
core and the same SQLite file format. Its parity checklist is `windows/PARITY.md`.

- `core/src/ffi.rs` is a small C ABI over `ProjectStore`: `ob_store_open`, `ob_store_call(handle, method, args_json)`, `ob_string_free`, `ob_store_close`, plus `ob_default_store_path`, `ob_adopt_previous_data`, `ob_guide`. Every call takes and returns JSON (`{"ok":…}` or `{"error":{"kind","message"}}`), so the bridge is one function and the rules stay in Rust. A new store method gets a case there and a Rust test.
- `windows/src/OpenBoard.Core/` (net8.0, no UI): `Native.cs` (LibraryImport and a SafeHandle), `ProjectStore.cs` (typed calls), `Models.cs`, and the ports of the Swift app's logic: `AppModel.cs` (state, presentations, every action), `Settings.cs` (a JSON file beside the store), `Markdown.cs` (the Live Preview styler and syntax colors), `PaletteCommands.cs`, `Backups.cs`, `SeedData.cs`, `AppIconArt.cs` (the 10 icon styles, drawn without SF Symbols). `windows/tests/OpenBoard.Core.Tests` (xunit) runs it against the real Rust DLL; it also runs on Linux.
- `windows/src/OpenBoard.App/` is the WinUI app, built in C# with no XAML files, so it type-checks anywhere (`dotnet build -p:Platform=x64 -p:WindowsAppSDKSelfContained=false -p:RuntimeIdentifier=win-x64` fails only at the Windows-only packaging steps on Linux). It is unpackaged and self-contained. `MainWindow.cs` (Mica, a tall title bar with the menu bar and search box, the sidebar, the page card, the task panel) rebuilds views from the model a frame at a time; views that hold a focused text field don't rebuild under it. `Commands.cs` is the one table of commands: the menu bar and the keyboard accelerators come from it (macOS ⌘ is Ctrl, ⌥⌘ is Ctrl+Alt, ⌃1–9 is Alt+1–9). `Presenter.cs` shows the model's one open dialog. Colors are Fluent tokens per theme in `Ui.cs`; follow Windows controls and the system accent, never a macOS look.
- AutomationIds (`.Id("…")`) name everything the UI tests touch. `windows/tests/ui/run.ps1` drives the published app with the WinApp CLI (`winapp ui …`) in a light and a dark run against a seeded store in `%TEMP%` (`APP_STORE`, `APP_SEED=1`, `APP_SET=key=value,…`, `APP_PICK_FILE` instead of a file picker), checks the store through `openboard.exe`, and saves a screenshot of every screen.
- CI (`.github/workflows/windows.yml`) builds the core for x64 and ARM64, runs the Rust and C# tests, publishes `OpenBoard-windows-x64` and `-arm64`, runs the UI tests, and uploads the screenshots and zips; `.github/workflows/release.yml` attaches the zips to a `v*` tag's release after the DMG job creates it.

