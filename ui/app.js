// Mixtape UI — plain vanilla JS. No framework, no bundler.
//
// All "backend" calls go through window.__TAURI__.core.invoke(...) and
// progress is streamed via window.__TAURI__.event.listen(...). The global
// is injected because tauri.conf.json sets `app.withGlobalTauri: true`.
//
// If the globals are missing (e.g. you opened ui/index.html directly in
// a browser, or `withGlobalTauri` got toggled off), we DO NOT silently
// stub — we throw loudly at startup and render a visible banner.
// Silent stubs made the symptom indistinguishable from a backend hang.

const T = window.__TAURI__;
const TAURI_READY = !!(T?.core?.invoke && T?.event?.listen);

function showFatalBanner(message) {
  const el = document.createElement("div");
  el.id = "fatal-banner";
  el.textContent = message;
  el.style.cssText = `
    position: fixed; inset: 0 0 auto 0; z-index: 9999;
    background: #e86a6a; color: #1a0404; font-weight: 600;
    padding: 0.9rem 1.2rem; text-align: center;
    box-shadow: 0 2px 8px rgba(0,0,0,.4);
  `;
  document.body?.appendChild(el);
  console.error(message);
}

const invoke = TAURI_READY
  ? T.core.invoke
  : async (cmd) => { throw new Error(`Tauri runtime not injected — cannot call ${cmd}()`); };
const listen = TAURI_READY
  ? T.event.listen
  : async () => () => {};

if (!TAURI_READY) {
  // Defer until body exists so the banner can mount.
  document.addEventListener("DOMContentLoaded", () => {
    showFatalBanner(
      "Tauri runtime not available. If you launched Mixtape and see this, " +
      "it's a packaging bug — please report with your OS and build version."
    );
  });
}

const $ = (sel) => document.querySelector(sel);
const $$ = (sel) => document.querySelectorAll(sel);

function switchView(name) {
  $$(".tab").forEach(t => t.classList.toggle("active", t.dataset.view === name));
  $$(".view").forEach(v => v.classList.toggle("hidden", v.id !== `view-${name}`));
}

// ---------- Mixxx pill ----------

async function refreshMixxxStatus() {
  const pill = $("#mixxx-pill");
  const pathEl = $("#mixxx-path");
  try {
    const s = await invoke("mixxx_status");
    if (!s?.detected) {
      pill.className = "pill pill-warn";
      pill.textContent = "Mixxx not found";
      if (pathEl) pathEl.textContent = "not detected — pick manually";
      return;
    }
    if (s.mixxx_running) {
      pill.className = "pill pill-warn";
      pill.textContent = "Mixxx is running";
    } else {
      pill.className = "pill pill-ok";
      pill.textContent = "Mixxx ready";
    }
    if (pathEl) pathEl.textContent = s.settings_dir ?? "";
  } catch (e) {
    pill.className = "pill pill-err";
    pill.textContent = "Error checking Mixxx";
    console.error(e);
  }
}

// ---------- Vendor first-run wizard ----------

async function ensureVendorReady() {
  let status = await invoke("vendor_status");
  if (status?.ready) return true;

  openWizard();
  wizardStatus("Checking what's installed…");
  wizardLine(`vendor dir: ${status.vendor_dir}`);
  wizardLine(`yt-dlp: ${status.yt_dlp ? "yes" : "missing"}`);
  wizardLine(`ffmpeg: ${status.ffmpeg ? "yes" : "missing"}`);
  wizardLine(`deno:   ${status.deno ? "yes" : "missing (optional)"}`);

  const includeDeno = await wizardAsk("Install Deno too? Recommended — unlocks YouTube Proof-of-Origin for age-restricted / label-managed tracks (~90 MB).");
  wizardStatus("Downloading…");
  wizardLine("");

  const unlisten = await listen("vendor/progress", (ev) => {
    const p = ev.payload;
    switch (p.step) {
      case "starting":    wizardLine("→ starting"); break;
      case "downloading": wizardLine(`→ downloading ${p.tool}…`); break;
      case "installed":   wizardLine(`✓ ${p.tool} — ${p.path}`); break;
      case "done":        wizardLine("→ all tools ready"); break;
      case "failed":      wizardLine(`✗ ${p.tool}: ${p.reason}`); break;
    }
  });
  try {
    await invoke("vendor_install", { includeDeno });
  } catch (e) {
    wizardLine(`error: ${e}`);
    wizardClose(false);
    return false;
  } finally {
    unlisten();
  }
  wizardClose(true);
  return true;
}

function openWizard() {
  $("#wizard").classList.remove("hidden");
  $("#wizard-log").innerHTML = "";
  $("#wizard-prompt").classList.add("hidden");
}
function wizardStatus(s) { $("#wizard-title").textContent = s; }
function wizardLine(s)   {
  const line = document.createElement("div");
  line.textContent = s;
  $("#wizard-log").appendChild(line);
  $("#wizard-log").scrollTop = $("#wizard-log").scrollHeight;
}
function wizardAsk(prompt) {
  return new Promise(resolve => {
    $("#wizard-prompt-text").textContent = prompt;
    $("#wizard-prompt").classList.remove("hidden");
    const yes = $("#wizard-yes");
    const no  = $("#wizard-no");
    const done = v => () => {
      $("#wizard-prompt").classList.add("hidden");
      yes.removeEventListener("click", yesHandler);
      no.removeEventListener("click", noHandler);
      resolve(v);
    };
    const yesHandler = done(true);
    const noHandler  = done(false);
    yes.addEventListener("click", yesHandler);
    no.addEventListener("click", noHandler);
  });
}
function wizardClose(ok) {
  if (ok) {
    setTimeout(() => $("#wizard").classList.add("hidden"), 600);
  } else {
    // Leave open so the user can read the error; add a close button on demand.
    wizardLine("");
    wizardLine("You can close this window and try again from Settings.");
  }
}

// ---------- Pipeline ----------

const PROGRESS_LABELS = {
  accepted:            (p) => `✓ Backend received request: ${p.message}`,
  resolving_playlist:  (p) => "Reading the Spotify playlist…",
  playlist_resolved:   (p) => `Found ${p.track_count} tracks — queuing downloads`,
  downloading_track:   (p) => `${pad2(p.position)}. ${p.title}${p.pct ? ` — ${p.pct.toFixed(1)}%` : ""}`,
  track_done:          (p) => `${pad2(p.position)}. ${p.title} ✓`,
  track_failed:        (p) => `${pad2(p.position)}. ${p.title} ✗ (${p.reason})`,
  writing_playlist:    (p) => `Writing m3u8 → ${p.path}`,
  all_done:            (p) => `Done — ${p.downloaded} downloaded, ${p.failed} failed`,
  pipeline_failed:     (p) => `Failed: ${p.reason}`,
};
function pad2(n) { return String(n).padStart(2, " "); }

// Keep #progress-list pinned to its bottom when the user hasn't scrolled
// up to read an older entry. Call AFTER mutating the list.
function autoscrollProgress() {
  const el = $("#progress-list");
  if (!el) return;
  // "At bottom" with a small slack so natural rounding doesn't un-pin.
  const atBottom = el.scrollHeight - el.clientHeight - el.scrollTop < 40;
  if (atBottom) el.scrollTop = el.scrollHeight;
}

let pipelineUnlisten = null;
let pipelineDoneUnlisten = null;

async function startMixtape(ev) {
  ev.preventDefault();
  const url = $("#spotify-url").value.trim();
  const name = $("#playlist-name").value.trim();
  if (!url) return;

  if (!(await ensureVendorReady())) return;

  const btn = ev.target.querySelector("button[type=submit]");
  btn.disabled = true;
  $("#progress").classList.remove("hidden");
  $("#progress-title").textContent = "Starting…";
  $("#progress-title").classList.remove("fail");
  $("#progress-list").innerHTML = "";
  $("#result-card").classList.add("hidden");

  // Install listeners BEFORE invoking, so we don't miss events.
  if (pipelineUnlisten)     { pipelineUnlisten();     pipelineUnlisten = null; }
  if (pipelineDoneUnlisten) { pipelineDoneUnlisten(); pipelineDoneUnlisten = null; }

  const perTrack = new Map(); // position → <li>

  try {
    pipelineUnlisten = await listen("pipeline/progress", (ev) => {
    const p = ev.payload;
    console.log("[pipeline/progress]", p);
    const label = (PROGRESS_LABELS[p.kind] ?? ((p) => JSON.stringify(p)))(p);
    if (p.kind === "accepted") {
      // Append as a dim list line so the user can SEE events arrived
      // even before the pipeline itself kicks off.
      const li = document.createElement("li");
      li.textContent = label;
      li.className = "ok";
      $("#progress-list").appendChild(li);
      autoscrollProgress();
      return;
    }
    if (p.kind === "resolving_playlist" || p.kind === "playlist_resolved") {
      $("#progress-title").textContent = label;
      return;
    }
    if (p.kind === "downloading_track" || p.kind === "track_done" || p.kind === "track_failed") {
      let li = perTrack.get(p.position);
      const newRow = !li;
      if (!li) {
        li = document.createElement("li");
        perTrack.set(p.position, li);
        $("#progress-list").appendChild(li);
      }
      li.textContent = label;
      li.className = p.kind === "track_failed" ? "fail" :
                     p.kind === "track_done"   ? "ok"   : "";
      if (newRow) autoscrollProgress();
      return;
    }
    if (p.kind === "pipeline_failed") {
      // Make failures unmissable: title goes red and spells out the cause,
      // plus a list row for the detail.
      $("#progress-title").textContent = label;
      $("#progress-title").classList.add("fail");
      const li = document.createElement("li");
      li.textContent = p.reason || "(no reason given)";
      li.className = "fail";
      $("#progress-list").appendChild(li);
      autoscrollProgress();
      btn.disabled = false;
      return;
    }
    if (p.kind === "writing_playlist" || p.kind === "all_done") {
      const li = document.createElement("li");
      li.textContent = label;
      li.className = "ok";
      $("#progress-list").appendChild(li);
      autoscrollProgress();
    }
  });
    pipelineDoneUnlisten = await listen("pipeline/done", (ev) => {
    const r = ev.payload;
    $("#progress-title").textContent = "Done";
    const card = $("#result-card");
    card.classList.remove("hidden");
    card.innerHTML = `
      <strong>${escapeHtml(r.playlist_name)}</strong>
      <div class="path mono">${escapeHtml(r.playlist_dir)}</div>
      <div class="path">m3u8: ${escapeHtml(r.m3u_path)}</div>
      <div><button id="push-mixxx-now">Push to Mixxx</button></div>
    `;
    $("#push-mixxx-now").addEventListener("click", async () => {
      try {
        const res = await invoke("mixxx_push", { name: r.playlist_name, dir: r.playlist_dir });
        alert(res.tracks_missing.length
          ? `${res.tracks_written} written, ${res.tracks_missing.length} missing — rescan Mixxx and retry`
          : `Pushed ${res.tracks_written} tracks to Mixxx`);
      } catch (e) {
        alert(String(e));
      }
    });
    btn.disabled = false;
    });
  } catch (e) {
    $("#progress-title").textContent = `Event listener failed: ${e}`;
    $("#progress-title").classList.add("fail");
    btn.disabled = false;
    return;
  }

  try {
    await invoke("start_mixtape", { url, name: name || null });
  } catch (e) {
    $("#progress-title").textContent = `Failed to start: ${e}`;
    $("#progress-title").classList.add("fail");
    btn.disabled = false;
  }
}

// ---------- Doctor ----------

async function scanDoctor() {
  const host = $("#findings");
  host.textContent = "Scanning…";
  try {
    const findings = await invoke("doctor_scan");
    if (!findings?.length) {
      host.innerHTML = "<p class=\"lede\">Your library looks tidy. Nice.</p>";
      return;
    }
    host.innerHTML = "";
    for (const f of findings) {
      const card = document.createElement("div");
      card.className = `finding finding-${f.severity}`;
      card.innerHTML = `
        <div class="finding-row">
          <span class="sev sev-${f.severity}">${f.severity}</span>
          <strong>${escapeHtml(f.summary)}</strong>
        </div>
        <div class="finding-detail">${escapeHtml(f.detail)}</div>
      `;
      host.appendChild(card);
    }
    const note = document.createElement("p");
    note.className = "lede";
    note.textContent = "Applying fixes lands in v0.2. For now, scan is read-only — your DB is untouched.";
    host.appendChild(note);
  } catch (e) {
    host.textContent = `Scan failed: ${e}`;
  }
}

// ---------- Settings ----------

async function loadSettings() {
  try {
    const s = await invoke("settings_get");
    $("#spotify-client-id").value     = s.spotify_client_id ?? "";
    $("#spotify-client-secret").value = s.spotify_client_secret ?? "";
    $("#dest-path").textContent       = s.dest_dir || "(default)";
  } catch (e) { console.error(e); }
}

async function saveSettings() {
  const payload = {
    spotifyClientId:     $("#spotify-client-id").value.trim() || null,
    spotifyClientSecret: $("#spotify-client-secret").value.trim() || null,
    destDir:             $("#dest-path").dataset.path || null,
  };
  try {
    await invoke("settings_set", { s: {
      spotify_client_id:     payload.spotifyClientId,
      spotify_client_secret: payload.spotifyClientSecret,
      dest_dir:              payload.destDir,
    }});
    $("#settings-saved").textContent = "Saved";
    setTimeout(() => $("#settings-saved").textContent = "", 2000);
  } catch (e) {
    $("#settings-saved").textContent = `Failed: ${e}`;
  }
}

async function pickDestDir() {
  if (!T?.dialog) return alert("Not available in browser preview");
  const dir = await T.dialog.open({ directory: true, multiple: false });
  if (!dir) return;
  $("#dest-path").textContent = dir;
  $("#dest-path").dataset.path = dir;
}

// ---------- Util ----------

function escapeHtml(s) {
  return String(s ?? "").replace(/[&<>"']/g,
    c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", "\"": "&quot;", "'": "&#39;" }[c]));
}

// ---------- Wire-up ----------

$$(".tab").forEach(t => t.addEventListener("click", () => switchView(t.dataset.view)));
$("#make-form").addEventListener("submit", startMixtape);
$("#doctor-scan").addEventListener("click", scanDoctor);
$("#pick-dest")?.addEventListener("click", pickDestDir);
$("#settings-save")?.addEventListener("click", saveSettings);

refreshMixxxStatus();
loadSettings();
// Refresh Mixxx pill every 10s so "running / ready" toggles live.
setInterval(refreshMixxxStatus, 10000);
