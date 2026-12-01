// Mixtape UI — plain vanilla JS. No framework, no bundler.
//
// All "backend" calls go through window.__TAURI__.core.invoke(name, args).
// When the Tauri runtime isn't present (opening ui/index.html in a browser
// for quick layout work), we fall back to tiny stubs so the UI still loads.

const invoke = window.__TAURI__?.core?.invoke ?? (async (cmd) => {
  console.warn("tauri not available, stub call:", cmd);
  if (cmd === "mixxx_status") return { detected: false };
  return null;
});

const $ = (sel) => document.querySelector(sel);
const $$ = (sel) => document.querySelectorAll(sel);

function switchView(name) {
  $$(".tab").forEach(t => t.classList.toggle("active", t.dataset.view === name));
  $$(".view").forEach(v => v.classList.toggle("hidden", v.id !== `view-${name}`));
}

async function refreshMixxxStatus() {
  const pill = $("#mixxx-pill");
  const pathEl = $("#mixxx-path");
  try {
    const s = await invoke("mixxx_status");
    if (s?.detected) {
      pill.className = "pill pill-ok";
      pill.textContent = "Mixxx detected";
      if (pathEl) pathEl.textContent = s.settings_dir ?? "";
    } else {
      pill.className = "pill pill-warn";
      pill.textContent = "Mixxx not found";
      if (pathEl) pathEl.textContent = "not detected — pick manually";
    }
  } catch (e) {
    pill.className = "pill pill-err";
    pill.textContent = "Error checking Mixxx";
    console.error(e);
  }
}

function logProgress(line) {
  const list = $("#progress-list");
  const li = document.createElement("li");
  li.innerHTML = `<span>${line.title}</span><span>${line.status}</span>`;
  list.appendChild(li);
}

async function startMixtape(ev) {
  ev.preventDefault();
  const url = $("#spotify-url").value.trim();
  const name = $("#playlist-name").value.trim() || null;
  if (!url) return;

  const btn = ev.target.querySelector("button[type=submit]");
  btn.disabled = true;
  $("#progress").classList.remove("hidden");
  $("#progress-title").textContent = "Reading your Spotify playlist…";
  $("#progress-list").innerHTML = "";

  try {
    const runId = await invoke("start_mixtape", { url, name });
    logProgress({ title: "Started", status: runId });
    // TODO: subscribe to progress events via window.__TAURI__.event.listen.
  } catch (e) {
    logProgress({ title: "Failed to start", status: String(e) });
  } finally {
    btn.disabled = false;
  }
}

async function scanDoctor() {
  const host = $("#findings");
  host.textContent = "Scanning…";
  try {
    const findings = await invoke("doctor_scan");
    if (!findings?.length) {
      host.textContent = "Library looks clean. Nice.";
      return;
    }
    host.innerHTML = "";
    for (const f of findings) {
      const card = document.createElement("div");
      card.className = "setting";
      card.innerHTML = `<strong>${f.summary ?? "(no summary)"}</strong>
        <div class="path">${f.detail ?? ""}</div>`;
      host.appendChild(card);
    }
  } catch (e) {
    host.textContent = `Scan failed: ${e}`;
  }
}

$$(".tab").forEach(t => t.addEventListener("click", () => switchView(t.dataset.view)));
$("#make-form").addEventListener("submit", startMixtape);
$("#doctor-scan").addEventListener("click", scanDoctor);

refreshMixxxStatus();
