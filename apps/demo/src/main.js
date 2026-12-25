// The demo window. Its commands are in src-tauri/src/main.rs; session.rs and usage.rs send the events.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);

const SILENT_LEVEL = 0.00005; // without permission from macOS, the microphone only sends zeros
const HINT_DELAY_MS = 4000;
const WAKE_SHOWN_MS = 2000;
const MAX_HISTORY = 20;
const MAX_UTTERANCES = 50;

let listening = false;
let startedAt = 0;
let heardSound = false;
let wakes = 0;
let utterances = []; // newest first
let statusTimer;
let hintTimer;

function showStatus(kind, text) {
  $("status").className = kind;
  $("status").textContent = text;
}

function setListening(value) {
  listening = value;
  clearTimeout(statusTimer);
  clearTimeout(hintTimer);
  startedAt = Date.now();
  heardSound = false;
  $("hint").hidden = true;
  $("sensitivity").disabled = listening;
  $("toggle").textContent = listening ? "Stop" : "Start listening";
  if (listening) {
    hintTimer = setTimeout(() => {
      if (listening && !heardSound) $("hint").hidden = false;
    }, HINT_DELAY_MS);
  } else {
    $("level").value = 0;
  }
}

function fail(error) {
  setListening(false);
  showStatus("failed", String(error));
}

function prepend(list, text, limit) {
  const item = document.createElement("li");
  item.textContent = text;
  list.prepend(item);
  while (list.children.length > limit) list.lastElementChild.remove();
}

function toCsv(rows) {
  const two = (n) => String(n).padStart(2, "0");
  const time = (ms) => {
    const d = new Date(ms);
    const date = `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;
    return `${date} ${two(d.getHours())}:${two(d.getMinutes())}:${two(d.getSeconds())}`;
  };
  const lines = rows.map((u) => `${time(u.started_ms)},${u.detected ? "yes" : "no"},${(u.score * 100).toFixed(1)}`);
  return ["time,detected,score_percent", ...lines].join("\n") + "\n";
}

$("toggle").onclick = async () => {
  $("toggle").disabled = true;
  $("sensitivity").disabled = true;
  try {
    if (listening) await invoke("stop");
    else await invoke("start", { sensitivity: $("sensitivity").value });
    setListening(!listening);
    showStatus(listening ? "listening" : "", listening ? "Listening…" : "Microphone off");
  } catch (e) {
    fail(e);
  }
  $("toggle").disabled = false;
};

$("log-enabled").checked = false;
$("log-enabled").onchange = (e) => {
  invoke("set_log", { enabled: e.target.checked }).catch(fail);
};

$("save-log").onclick = () => {
  const show = (text) => {
    $("save-result").textContent = text;
    $("save-result").hidden = false;
  };
  invoke("save_log", { csv: toCsv(utterances) })
    .then((path) => show("Log saved: " + path))
    .catch((e) => show("Could not save: " + e));
};

listen("level", ({ payload: level }) => {
  if (!listening) return;
  $("level").value = level;
  if (level > SILENT_LEVEL) {
    heardSound = true;
    $("hint").hidden = true;
  } else if (!heardSound && Date.now() - startedAt >= HINT_DELAY_MS) {
    $("hint").hidden = false;
  }
});

listen("wake", () => {
  if (!listening) return;
  $("count").textContent = ++wakes;
  showStatus("detected", "NAIA detected");
  prepend($("history"), `${new Date().toLocaleTimeString("en-GB")} · NAIA`, MAX_HISTORY);
  clearTimeout(statusTimer);
  statusTimer = setTimeout(() => showStatus("listening", "Listening…"), WAKE_SHOWN_MS);
});

listen("utterance", ({ payload: u }) => {
  const time = new Date(u.started_ms).toLocaleTimeString("en-GB");
  const result = u.detected ? "Detected" : "Not detected";
  prepend($("utterances"), `${time} · score ${Math.round(u.score * 100)}% · ${result}`, MAX_UTTERANCES);
  utterances = [u, ...utterances].slice(0, MAX_UTTERANCES);
  $("save-log").disabled = false;
});

listen("failed", ({ payload: error }) => fail(error));

listen("usage", ({ payload: u }) => {
  const cpu = u.cpu_percent.toLocaleString("en-GB", { maximumFractionDigits: 1 });
  $("usage").textContent = `CPU ${cpu}% · RAM ${Math.round(u.ram_mb)} MB (without the window)`;
});

invoke("info").then((i) => {
  $("version").textContent = `v${i.version} · ${i.commit} · ${i.date}`;
});
