# Stage 1: Desktop App Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A working Windows tray app with Home, Transfers and Settings pages, and a "Share with Mdrop" Explorer entry that loads any selection into it.

**Architecture:** `mdrop-core` holds all testable logic without UI or Windows dependencies. The Tauri app is a thin layer over it. The Explorer DLL writes the selection to a share-list file and starts `mdrop.exe`, and the single running instance picks it up.

**Tech Stack:** Rust 1.99 (MSVC), Tauri 2, plain HTML/CSS/JS, `windows` crate, serde.

**Spec:** [Mdrop design](../specs/2027-01-01-mdrop-design.md)

## Global Constraints

- MIT licence. No GPL dependencies or copied GPL code.
- Target `x86_64-pc-windows-msvc`, Windows 11.
- App data lives in `%LOCALAPPDATA%\Mdrop`. Default save folder is `Downloads\Mdrop`.
- Defaults: ask before receiving on, start with Windows on, notifications on, theme `system`.
- Menu text is exactly `Share with Mdrop`.
- The UI must never show AirDrop as on in this stage. Its state is `not_installed`.
- `cargo test --workspace` and `cargo clippy --workspace -- -D warnings` pass before every commit. Push after every task.

## Review Focus

1. Selecting hundreds of files: all arrive, in one window (Task 2, Task 5).
2. Names with Sinhala text, emoji or spaces survive the Explorer handoff (Task 2).
3. A damaged settings file: the app starts with defaults and keeps the bad file as `.bad` (Task 1).
4. Shared files deleted before sending: shown as missing, no crash (Task 2).
5. Save folder on a removed drive: a clear error, and the setting is not silently changed (Task 1).

## Files

```text
Cargo.toml                      workspace
crates/mdrop-core/src/lib.rs
crates/mdrop-core/src/settings.rs   load, validate, save
crates/mdrop-core/src/share.rs      share-list files and summaries
crates/mdrop-core/src/radio.rs      radio state shown by the UI
crates/mdrop-shell/src/lib.rs       IExplorerCommand DLL
app/src-tauri/src/main.rs           startup and wiring
app/src-tauri/src/tray.rs           tray icon and menu
app/src-tauri/src/commands.rs       calls available to the UI
app/ui/index.html, style.css, app.js
scripts/dev-register-shell.ps1      adds/removes the menu entry for testing
```

---

### Task 1: Workspace and settings

**Files:** Create `Cargo.toml`, `crates/mdrop-core/{Cargo.toml,src/lib.rs,src/settings.rs}`. Tests inside `settings.rs`.

**Interfaces:**
- Produces: `enum Theme { System, Light, Dark }` (serialised lowercase); `struct Settings { device_name: String, save_dir: PathBuf, ask_before_receive: bool, start_with_windows: bool, notifications: bool, theme: Theme }`; `Settings::defaults(pc_name: &str, downloads: &Path) -> Settings`; `Settings::load(path: &Path, defaults: Settings) -> Settings`; `Settings::save(&self, path: &Path) -> io::Result<()>`; `Settings::validate(&self) -> Result<(), SettingsError>`; `enum SettingsError { EmptyName, NameTooLong, SaveDirUnavailable(PathBuf) }`.

- [ ] **Step 1:** Install the Windows 11 SDK component of Visual Studio Build Tools. Check that a one-line Rust program compiles and runs from PowerShell.
- [ ] **Step 2:** Write failing tests:
  - `defaults_match_spec`: save dir ends with `Downloads\Mdrop`, the three switches are true, theme is `System`.
  - `round_trips`: save then load returns an equal value.
  - `missing_fields_use_defaults`: loading `{"theme":"dark"}` gives `Dark` and defaults elsewhere.
  - `damaged_file_is_kept`: loading `{oops` returns defaults and `settings.json.bad` exists.
  - `rejects_bad_names`: `"  "` gives `EmptyName`; 64 bytes of UTF-8 gives `NameTooLong` (limit 63, a DNS label).
  - `reports_missing_drive`: a save dir whose drive does not exist gives `SaveDirUnavailable` and leaves `save_dir` unchanged.
- [ ] **Step 3:** Run `cargo test -p mdrop-core`. Expected: fails to compile.
- [ ] **Step 4:** Implement. `save` writes a temporary file in the same folder, then renames it.
- [ ] **Step 5:** Run `cargo test -p mdrop-core`. Expected: 6 passed.
- [ ] **Step 6:** Commit `feat(core): add settings` and push.

### Task 2: Share lists

**Files:** Create `crates/mdrop-core/src/share.rs`. Tests inside it.

**Interfaces:**
- Produces: `write_list(dir: &Path, items: &[PathBuf]) -> io::Result<PathBuf>`; `take_list(dir: &Path, file: &Path) -> io::Result<Vec<PathBuf>>` (reads, then deletes); `struct ShareItem { path: PathBuf, name: String, is_dir: bool, size: u64, missing: bool }`; `summarize(paths: &[PathBuf]) -> Vec<ShareItem>`.

- [ ] **Step 1:** Write failing tests:
  - `keeps_500_paths_in_order`.
  - `keeps_unicode`: `ඡායාරූප 📷.jpg` and a name with spaces are unchanged.
  - `take_deletes_the_list`.
  - `refuses_files_outside_dir`: a list path outside `dir` gives `InvalidInput` and is not deleted.
  - `summarizes_folder`: a folder with files of 3 and 5 bytes has `is_dir` true, `size` 8.
  - `marks_missing`: a deleted path has `missing` true.
  - `does_not_follow_links`: a junction inside a folder adds 0 bytes.
- [ ] **Step 2:** Run `cargo test -p mdrop-core share`. Expected: fails to compile.
- [ ] **Step 3:** Implement. A list is a JSON array of strings in `<uuid>.json`.
- [ ] **Step 4:** Run `cargo test -p mdrop-core`. Expected: 13 passed.
- [ ] **Step 5:** Commit `feat(core): add Explorer share lists` and push.

### Task 3: App, tray and background running

**Files:** Create `crates/mdrop-core/src/radio.rs`, `app/src-tauri/{Cargo.toml,tauri.conf.json,src/main.rs,src/tray.rs,src/commands.rs}`, a minimal `app/ui/index.html`, and app icons.

**Interfaces:**
- Consumes: `Settings`, `take_list`, `summarize`.
- Produces: `enum RadioState { NotInstalled, Off, Starting, On, Error(String) }` (tagged snake_case); `parse_share_arg(args: &[String]) -> Option<PathBuf>` for `--share-list <file>`; UI commands `get_settings() -> Settings`, `save_settings(settings: Settings) -> Result<(), String>`, `get_radio_state() -> RadioState`, `summarize_paths(paths: Vec<PathBuf>) -> Vec<ShareItem>`, `take_pending_share() -> Vec<ShareItem>`; UI event `share-received`.

- [ ] **Step 1:** Write failing tests `parses_share_list_argument`, `ignores_other_arguments`, and `radio_state_json` (`NotInstalled` becomes `{"state":"not_installed"}`).
- [ ] **Step 2:** Implement the types and commands, then run `cargo test --workspace`. Expected: 16 passed.
- [ ] **Step 3:** Wire single instance, close-to-tray, autostart (launches with `--hidden`), and the tray menu: Open, AirDrop (disabled in this stage), Quit. A share received before the UI loads is held until `take_pending_share`.
- [ ] **Step 4:** Run the app and check: close hides the window and the process stays; tray click reopens it; a second launch focuses the first; Quit ends the process; `--hidden` shows no window.
- [ ] **Step 5:** Commit `feat(app): add window, tray and autostart` and push.

### Task 4: Pages and themes

**Files:** Modify `app/ui/index.html`. Create `app/ui/style.css`, `app/ui/app.js`. Use the frontend-design skill.

**Interfaces:**
- Consumes: every command and event from Task 3.

- [ ] **Step 1:** Build Home: switch disabled with the text `AirDrop isn't set up on this PC yet`, Choose files, Choose folder, drop area, selected items with remove buttons and total size, and a nearby-devices area with an empty state.
- [ ] **Step 2:** Build Transfers with its empty state, and Settings with every field from `Settings`. Validation errors appear beside the field and the old value stays saved.
- [ ] **Step 3:** Add themes with CSS variables. `system` follows Windows live.
- [ ] **Step 4:** Insert file names with `textContent` only. Check that a file named `<img src=x onerror=alert(1)>.txt`, sent as test data to the page, shows as text.
- [ ] **Step 5:** Check every page in light and dark at 900x640 and 480x640, and with the keyboard only.
- [ ] **Step 6:** Commit `feat(ui): add home, transfers and settings pages` and push.

### Task 5: Share with Mdrop in Explorer

**Files:** Create `crates/mdrop-shell/{Cargo.toml,src/lib.rs}`, `scripts/dev-register-shell.ps1`.

**Interfaces:**
- Consumes: `write_list`, and the `--share-list <file>` argument.
- Produces: `mdrop_shell.dll` exporting `DllGetClassObject` and `DllCanUnloadNow`; `dev-register-shell.ps1 [-Remove]`, which only touches `HKCU\Software\Classes`.

- [ ] **Step 1:** Write a failing test that creates the command through `DllGetClassObject` and checks that `GetTitle` is `Share with Mdrop`.
- [ ] **Step 2:** Implement `IExplorerCommand`. `Invoke` collects file-system paths from the whole `IShellItemArray`, writes one list, and starts `mdrop.exe` from the DLL's own folder. No panic may cross into Explorer.
- [ ] **Step 3:** Run `cargo test --workspace`. Expected: 17 passed.
- [ ] **Step 4:** Register for `*` and `Directory`, with the whole selection passed in one call.
- [ ] **Step 5:** Check in Explorer: one file, one folder, two folders, files with folders, and 200 files. Each opens one Mdrop window with the exact selection. Then check that `-Remove` removes the entry.
- [ ] **Step 6:** Commit `feat(shell): add Share with Mdrop to Explorer` and push.

### Task 6: Finish stage 1

**Files:** Modify `README.md`. Create `THIRD_PARTY_NOTICES.md`.

- [ ] **Step 1:** Write build and run steps, and state clearly that AirDrop transfer does not work yet.
- [ ] **Step 2:** List dependency licences and confirm that none is GPL.
- [ ] **Step 3:** Build release, run all tests and clippy, and repeat Task 3 Step 4 and Task 5 Step 5 on the release build.
- [ ] **Step 4:** Commit `docs: describe stage 1` and push.
