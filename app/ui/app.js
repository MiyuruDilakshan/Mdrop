"use strict";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);

let settings;
let items = [];
let shareId = 0;

// Pages

function showPage(name) {
  for (const page of document.querySelectorAll("main > section")) page.hidden = page.id !== name;
  for (const button of document.querySelectorAll("nav button")) {
    if (button.dataset.page === name) button.setAttribute("aria-current", "page");
    else button.removeAttribute("aria-current");
  }
}
for (const button of document.querySelectorAll("nav button")) {
  button.addEventListener("click", () => showPage(button.dataset.page));
}

// Theme

const darkWindows = matchMedia("(prefers-color-scheme: dark)");
function applyTheme() {
  const theme = settings?.theme ?? "system";
  const dark = theme === "dark" || (theme === "system" && darkWindows.matches);
  document.documentElement.dataset.theme = dark ? "dark" : "light";
}
darkWindows.addEventListener("change", applyTheme);
applyTheme();

// AirDrop state

const RADIO_TEXT = {
  off: ["Off", "Turn on AirDrop to notice nearby iPhones, iPads and Macs."],
  on: ["On. Sending and receiving files isn't ready yet.", "Listening for Apple devices that want to share."],
  nearby: ["On. Sending and receiving files isn't ready yet.", "An Apple device close by wants to share."],
};
let recheck;
function showRadio(radio) {
  const [status, pond] = RADIO_TEXT[radio.state] ?? [radio.message, "AirDrop is off because of a problem."];
  const on = radio.state === "on" || radio.state === "nearby";
  $("radio-text").textContent = status;
  $("pond-text").textContent = pond;
  $("radio-switch").setAttribute("aria-checked", String(on));
  $("radio-switch").disabled = false;
  $("pond").classList.toggle("looking", on);
  // Nothing tells us when a device goes quiet, so look again.
  clearTimeout(recheck);
  if (radio.state === "nearby") recheck = setTimeout(refreshRadio, 3000);
}
async function refreshRadio() {
  showRadio(await invoke("get_radio_state"));
}
$("radio-switch").addEventListener("click", async () => {
  const on = $("radio-switch").getAttribute("aria-checked") !== "true";
  $("radio-switch").disabled = true;
  try {
    showRadio(await invoke("set_airdrop", { on }));
  } catch (reason) {
    showRadio({ state: "error", message: String(reason) });
  }
});
listen("radio-changed", refreshRadio);

// Files to send

function formatSize(bytes) {
  const units = ["bytes", "KB", "MB", "GB", "TB"];
  let unit = 0;
  while (bytes >= 1024 && unit < units.length - 1) {
    bytes /= 1024;
    unit += 1;
  }
  if (unit === 0) return bytes === 1 ? "1 byte" : `${bytes} bytes`;
  return `${bytes.toFixed(bytes < 10 ? 1 : 0)} ${units[unit]}`;
}

function showItems() {
  const ready = items.filter((item) => !item.missing);
  const measured = ready.every((item) => item.size !== null);
  const total = ready.reduce((sum, item) => sum + item.size, 0);
  $("outbox-title").textContent = items.length
    ? `${ready.length} ${ready.length === 1 ? "item" : "items"} to send, ${measured ? formatSize(total) : "measuring size"}`
    : "Nothing selected to send";
  $("outbox-hint").hidden = items.length > 0;
  $("clear").hidden = items.length === 0;
  $("items").replaceChildren(...items.map((item) => {
    const row = document.createElement("li");
    row.classList.toggle("missing", item.missing);
    const name = document.createElement("span");
    name.className = "name";
    name.textContent = item.name;
    name.title = item.path;
    const size = document.createElement("span");
    size.className = "size";
    if (item.missing) size.textContent = "Not found";
    else if (item.size === null) size.textContent = "Folder, measuring";
    else size.textContent = (item.is_dir ? "Folder, " : "") + formatSize(item.size);
    const remove = document.createElement("button");
    remove.type = "button";
    remove.className = "plain";
    remove.textContent = "Remove";
    remove.setAttribute("aria-label", `Remove ${item.name}`);
    remove.addEventListener("click", () => {
      items = items.filter((other) => other !== item);
      showItems();
    });
    row.append(name, size, remove);
    return row;
  }));
}

function addItems(added) {
  const known = new Set(items.map((item) => item.path));
  items = items.concat(added.filter((item) => !known.has(item.path)));
  $("outbox-error").textContent = "";
  showItems();
}

async function addPaths(getPaths) {
  const before = shareId;
  try {
    const paths = await getPaths();
    if (!paths.length) return;
    const added = await invoke("summarize_paths", { paths });
    // A share that arrived meanwhile is a new selection; don't mix into it.
    if (shareId === before) addItems(added);
  } catch (error) {
    $("outbox-error").textContent = `Couldn't add these files. ${error}`;
  }
}

// A share from Explorer replaces the selection: it is a new thing to send. The
// same share comes again with its folder sizes, which must not undo removals.
async function takeShare() {
  const share = await invoke("take_pending_share");
  if (!share) return;
  if (share.id === shareId) {
    const measured = new Map(share.items.map((item) => [item.path, item]));
    items = items.map((item) => measured.get(item.path) ?? item);
    showItems();
    return;
  }
  shareId = share.id;
  items = [];
  addItems(share.items);
  showPage("home");
  $("items").scrollTop = 0;
}

$("pick-files").addEventListener("click", () => addPaths(() => invoke("pick_files")));
$("pick-folder").addEventListener("click", () => addPaths(() => invoke("pick_folder")));
$("clear").addEventListener("click", () => {
  items = [];
  showItems();
  $("pick-files").focus();
});
listen("tauri://drag-enter", () => document.body.classList.add("dropping"));
listen("tauri://drag-leave", () => document.body.classList.remove("dropping"));
listen("tauri://drag-drop", (event) => {
  document.body.classList.remove("dropping");
  showPage("home");
  addPaths(async () => event.payload.paths);
});
const listeningForShares = listen("share-received", takeShare);

// Settings

function showSettings() {
  for (const [key, value] of Object.entries(settings)) {
    if (key === "airdrop_on") continue; // has its own switch
    if (key === "theme") {
      document.querySelector(`[name="theme"][value="${value}"]`).checked = true;
    } else if (typeof value === "boolean") {
      $(key).checked = value;
    } else {
      $(key).value = value;
    }
  }
  $("self-name").textContent = settings.device_name;
  applyTheme();
}

// Saves run one at a time so quick changes can't overwrite each other.
let saving = Promise.resolve();
function saveSetting(key, value) {
  saving = saving.then(async () => {
    const error = $(`${key}-error`);
    const next = { ...settings, [key]: value };
    try {
      await invoke("save_settings", { settings: next });
      settings = next;
      error.textContent = "";
      showSettings();
    } catch (reason) {
      error.textContent = String(reason);
      // Keep what was typed so it can be corrected; put switches back.
      if (key !== "device_name") showSettings();
    }
  });
}

$("settings-form").addEventListener("submit", (event) => event.preventDefault());
$("settings-form").addEventListener("change", ({ target }) => {
  saveSetting(target.name, target.type === "checkbox" ? target.checked : target.value.trim());
});
$("pick-save-dir").addEventListener("click", async () => {
  const [folder] = await invoke("pick_folder");
  if (folder) saveSetting("save_dir", folder);
});

async function start() {
  settings = await invoke("get_settings");
  showSettings();
  showItems();
  $("save_dir-error").textContent = (await invoke("check_save_dir")) ?? "";
  await refreshRadio();
  // Listen first, so a share can't arrive between the check and the listener.
  await listeningForShares;
  await takeShare();
}
start();
