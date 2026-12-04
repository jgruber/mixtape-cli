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
        // If this is the first push of a freshly-downloaded set, Mixxx
        // hasn't scanned the new files yet — rescan FIRST so the push
        // can resolve library ids in one shot.
        try { await invoke("mixxx_rescan", { strategy: "midi" }); }
        catch (e) { console.warn("rescan failed; pushing anyway", e); }
        // Small delay so Mixxx has a moment to start the scan before
        // we hit the DB. Not strictly required (the push is tolerant),
        // but it makes the "missing from Mixxx library" count smaller.
        await new Promise(res => setTimeout(res, 1200));

        const res = await invoke("mixxx_push", { name: r.playlist_name, dir: r.playlist_dir });
        if (res.tracks_missing.length) {
          alert(`${res.tracks_written} written, ${res.tracks_missing.length} missing — the Mixxx scan may still be running; try pushing again in a moment.`);
        } else {
          alert(`Pushed ${res.tracks_written} tracks to Mixxx`);
        }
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

// ---------- Find a track ----------

let findSource = "spotify";
let singleUnlisten = null;
let singleDoneUnlisten = null;
const pendingSingles = new Map(); // key: "artist|title" → <div>

function setFindSource(src) {
  findSource = src;
  $$(".src-btn").forEach(b => b.classList.toggle("active", b.dataset.source === src));
}

async function runSearch(ev) {
  if (ev) ev.preventDefault();
  const query = $("#find-query").value.trim();
  const status = $("#find-status");
  const list = $("#find-results");
  list.innerHTML = "";
  if (!query) { status.textContent = ""; return; }

  // YouTube search shells out to yt-dlp (`ytsearchN:…`); Spotify search is
  // pure HTTP but the user's next click is Download, which also needs
  // yt-dlp. Prompt once up front rather than ambush them after they pick.
  if (!(await ensureVendorReady())) {
    status.textContent = "Search needs yt-dlp — install it from the prompt and try again.";
    return;
  }
  status.textContent = `Searching ${findSource}…`;

  try {
    const hits = await invoke("search_tracks", { query, source: findSource, limit: 15 });
    if (!hits.length) {
      status.textContent = "No results.";
      return;
    }
    status.textContent = `${hits.length} result${hits.length === 1 ? "" : "s"} — pick one to download`;
    for (const h of hits) list.appendChild(renderHit(h));
  } catch (e) {
    status.textContent = `Search failed: ${e}`;
  }
}

function renderHit(h) {
  const li = document.createElement("li");
  const title = h.title || "Unknown";
  const artist = h.artist || h.uploader || "Unknown";
  const dur = fmtDuration(h.duration_ms);
  const meta = [
    artist,
    h.album,
    dur,
    h.source === "youtube" ? "YouTube" : "Spotify",
  ].filter(Boolean).join(" · ");
  li.innerHTML = `
    <div>
      <div class="hit-title">${escapeHtml(title)}</div>
      <div class="hit-meta">${escapeHtml(meta)}</div>
    </div>
    <button class="hit-dl">Download</button>
  `;
  const btn = li.querySelector(".hit-dl");
  btn.addEventListener("click", () => downloadHit(h, btn));
  return li;
}

function fmtDuration(ms) {
  if (!ms) return "";
  const total = Math.round(ms / 1000);
  const m = Math.floor(total / 60);
  const s = String(total % 60).padStart(2, "0");
  return `${m}:${s}`;
}

async function ensureSingleListeners() {
  if (singleUnlisten && singleDoneUnlisten) return;
  singleUnlisten = await listen("single/progress", (ev) => {
    const p = ev.payload;
    const key = `${p.artist || ""}|${p.title || ""}`;
    let card = pendingSingles.get(key);
    if (!card) {
      card = makeSingleCard(p.title, p.artist);
      pendingSingles.set(key, card);
      $("#find-downloads").prepend(card);
    }
    const state = card.querySelector(".sp-state");
    if (p.kind === "starting") {
      state.textContent = "Starting…";
      state.className = "sp-state";
    } else if (p.kind === "downloading") {
      state.textContent = p.pct > 0 ? `${p.pct.toFixed(1)}%` : "Downloading…";
      state.className = "sp-state";
    } else if (p.kind === "failed") {
      state.textContent = `✗ ${p.reason || "failed"}`;
      state.className = "sp-state fail";
      card.classList.add("fail");
    }
  });
  singleDoneUnlisten = await listen("single/done", (ev) => {
    const d = ev.payload;
    const key = `${d.artist || ""}|${d.title || ""}`;
    let card = pendingSingles.get(key) || makeSingleCard(d.title, d.artist);
    if (!card.isConnected) $("#find-downloads").prepend(card);
    pendingSingles.set(key, card);
    card.classList.add("ok");
    const state = card.querySelector(".sp-state");
    state.textContent = "✓ Done";
    state.className = "sp-state ok";
    const meta = card.querySelector(".sp-meta");
    meta.textContent = d.path;
    // Also flip the matching row's button back to ready.
    $$(".find-results .hit-dl").forEach(btn => {
      if (btn.dataset.key === key) {
        btn.classList.remove("pending");
        btn.classList.add("ok");
        btn.textContent = "Downloaded";
      }
    });
  });
}

function makeSingleCard(title, artist) {
  const card = document.createElement("div");
  card.className = "single-progress";
  card.innerHTML = `
    <div>
      <div class="sp-label">${escapeHtml(title || "")}</div>
      <div class="sp-meta">${escapeHtml(artist || "")}</div>
    </div>
    <div class="sp-state">Queued…</div>
  `;
  return card;
}

async function downloadHit(h, btn) {
  if (!(await ensureVendorReady())) return;
  await ensureSingleListeners();
  const key = `${h.artist || ""}|${h.title || ""}`;
  btn.classList.add("pending");
  btn.dataset.key = key;
  btn.disabled = true;
  btn.textContent = "Downloading…";
  try {
    await invoke("download_single", { hit: h });
  } catch (e) {
    btn.classList.remove("pending");
    btn.classList.add("fail");
    btn.disabled = false;
    btn.textContent = "Retry";
    const card = makeSingleCard(h.title, h.artist);
    card.classList.add("fail");
    card.querySelector(".sp-state").textContent = `✗ ${e}`;
    card.querySelector(".sp-state").className = "sp-state fail";
    $("#find-downloads").prepend(card);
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
      host.appendChild(renderFinding(f));
    }
    const note = document.createElement("p");
    note.className = "lede";
    note.textContent =
      "Each fix takes a mixxxdb.sqlite backup before touching your DB. " +
      "If a fix goes wrong, replace the live file with that backup.";
    host.appendChild(note);
  } catch (e) {
    host.textContent = `Scan failed: ${e}`;
  }
}

function renderFinding(f) {
  const card = document.createElement("div");
  card.className = `finding finding-${f.severity}`;
  const fixButtons = (f.fixes || [])
    .map((fx, i) => `
      <button data-fix="${escapeHtml(fx.id)}"
              data-fix-label="${escapeHtml(fx.label)}"
              class="fix-btn">${escapeHtml(fx.label)}</button>
    `)
    .join("");
  card.innerHTML = `
    <div class="finding-row">
      <span class="sev sev-${f.severity}">${f.severity}</span>
      <strong>${escapeHtml(f.summary)}</strong>
    </div>
    <div class="finding-detail">${escapeHtml(f.detail)}</div>
    <div class="fix-actions">${fixButtons}</div>
    <div class="fix-result"></div>
  `;
  card.querySelectorAll(".fix-btn").forEach(btn => {
    btn.addEventListener("click", async () => applyFix(f, btn, card));
  });
  return card;
}

async function applyFix(finding, btn, card) {
  const fixId = btn.dataset.fix;
  const label = btn.dataset.fixLabel;
  if (!confirm(`Apply "${label}" to this finding?\n\nMixtape will take a mixxxdb.sqlite backup first.`)) return;
  card.querySelectorAll(".fix-btn").forEach(b => b.disabled = true);
  const resultEl = card.querySelector(".fix-result");
  resultEl.textContent = "Applying…";
  resultEl.className = "fix-result";
  try {
    const r = await invoke("doctor_apply", {
      findingId: finding.id,
      fixId,
    });
    const notes = (r.notes || []).map(n => `• ${n}`).join("\n");
    resultEl.innerHTML = `
      <strong>✓ ${r.rows_affected} row(s) changed</strong>
      ${notes ? `<pre class="fix-notes">${escapeHtml(notes)}</pre>` : ""}
      <div class="path">backup: ${escapeHtml(r.backup_path)}</div>
    `;
    resultEl.classList.add("ok");
    // Collapse the finding-detail — the issue's gone, user doesn't
    // need the original pitch anymore.
    card.classList.add("finding-done");
  } catch (e) {
    resultEl.textContent = `✗ ${e}`;
    resultEl.classList.add("fail");
    card.querySelectorAll(".fix-btn").forEach(b => b.disabled = false);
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

async function installMixxxController() {
  const btn = $("#install-controller");
  const out = $("#install-controller-result");
  btn.disabled = true;
  out.textContent = "Installing…";
  out.className = "install-report";
  try {
    const r = await invoke("mixxx_install_controller");
    console.log("controller install report:", r);
    const fileRows = r.files.map(f => `
      <li class="mono">
        ${f.overwrote_existing ? "↻" : "+"}
        ${escapeHtml(f.path)}
        <span class="fg-dim">(${f.bytes.toLocaleString()} bytes)</span>
      </li>
    `).join("");
    const isWindows = r.platform === "windows";
    const nextSteps = isWindows ? `
      <ol class="next-steps">
        <li><strong>Install loopMIDI</strong> (free MIDI loopback driver).<br>
            <code>https://www.tobias-erichsen.de/software/loopmidi.html</code>
        </li>
        <li>Open <strong>loopMIDI</strong> and add a port named exactly
            <code>Mixtape</code> (click the <code>+</code> button).</li>
        <li><strong>Restart Mixxx</strong> if it was open — Mixxx only scans
            the controllers folder at startup.</li>
        <li>Mixxx → <strong>Preferences → Controllers → Mixtape</strong>
            → Enable → <em>Load Preset: Mixtape</em> → Apply.</li>
      </ol>
      <p class="path">
        If "Mixtape" still isn't listed in Mixxx's Controllers sidebar, that
        sidebar shows <em>MIDI devices</em>, not preset files — without a
        virtual MIDI port named "Mixtape" nothing will appear even though
        the preset is installed.
      </p>
    ` : `
      <ol class="next-steps">
        <li><strong>Restart Mixxx</strong> if it was open — Mixxx only scans
            the controllers folder at startup.</li>
        <li>Mixxx → <strong>Preferences → Controllers → Mixtape</strong>
            → Enable → <em>Load Preset: Mixtape</em> → Apply.</li>
      </ol>
      <p class="path">
        If "Mixtape" isn't listed, check the paths above — a mismatched
        settings dir (e.g. Mixxx installed from the Microsoft Store or a
        portable build) is the usual cause.
      </p>
    `;
    const runningWarning = r.mixxx_was_running
      ? `<p class="warn-line">⚠ Mixxx looks like it's running — please restart it before looking for the preset.</p>`
      : "";
    out.innerHTML = `
      <div class="ok">✓ Wrote ${r.files.length} file(s) to:</div>
      <div class="path mono">${escapeHtml(r.controllers_dir)}</div>
      <ul class="install-files">${fileRows}</ul>
      ${runningWarning}
      <strong>Next steps${isWindows ? " on Windows" : ""}:</strong>
      ${nextSteps}
    `;
  } catch (e) {
    out.innerHTML = `<span class="fail">✗ ${escapeHtml(String(e))}</span>`;
  } finally {
    btn.disabled = false;
  }
}

async function diagnoseMixxxController() {
  const btn = $("#diagnose-controller");
  const out = $("#diagnose-controller-result");
  btn.disabled = true;
  out.textContent = "Checking…";
  out.className = "install-report";
  try {
    const d = await invoke("mixxx_diagnose_controller");
    console.log("controller diagnosis:", d);
    const isWindows = /\\/.test(d.settings_dir); // rough but reliable
    const presetOk = d.preset_files.every(f => f.present && f.bytes > 0);
    const portOk = d.mixtape_midi_port_found;

    const presetRows = d.preset_files.map(f => `
      <li class="mono">
        ${f.present ? "✓" : "✗"}
        ${escapeHtml(f.path)}
        ${f.present ? `<span class="fg-dim">(${f.bytes.toLocaleString()} bytes)</span>` : `<span class="fail">missing</span>`}
      </li>
    `).join("");

    const altLocations = d.candidate_dirs
      .filter(c => c.path !== d.settings_dir && c.has_db)
      .map(c => `<li class="mono">⚠ ${escapeHtml(c.path)} <span class="fg-dim">(also has mixxxdb.sqlite)</span></li>`)
      .join("");

    const midiList = d.midi_ports.length === 0
      ? `<li class="fg-dim">(no MIDI output ports visible to the OS)</li>`
      : d.midi_ports.map(p => `
          <li class="mono">${portMatches(p) ? "✓" : "·"} ${escapeHtml(p)}</li>
        `).join("");

    // The diagnosis is only as good as its verdict line. Put the single
    // most-likely cause right at the top so the user doesn't have to
    // interpret the checklist.
    let verdict;
    if (!presetOk) {
      verdict = `<p class="fail"><strong>Verdict:</strong> the preset files aren't where Mixxx looks for them. See the paths below.</p>`;
    } else if (isWindows && !portOk) {
      verdict = `<p class="warn-line"><strong>This is why Mixtape isn't showing up:</strong> Mixxx's Controllers sidebar lists MIDI <em>devices</em>, not preset files. No MIDI port named "Mixtape" is currently visible to Windows, so there's nothing for the preset to attach to. Install <strong>loopMIDI</strong> and create a port named exactly <code>Mixtape</code> — then restart Mixxx.</p>`;
    } else if (d.mixxx_running) {
      verdict = `<p class="warn-line"><strong>Mixxx is currently running.</strong> It scans the controllers folder only at startup — close and reopen Mixxx, then check Preferences → Controllers again.</p>`;
    } else {
      verdict = `<p class="ok"><strong>Verdict:</strong> everything looks right on the Mixtape side. Open Mixxx → Preferences → Controllers → Mixtape (or your loopMIDI "Mixtape" port) → Enable → Load Preset: Mixtape → Apply.</p>`;
    }

    out.innerHTML = `
      ${verdict}
      <div><strong>Mixxx settings dir:</strong></div>
      <div class="path mono">${escapeHtml(d.settings_dir)}</div>
      ${altLocations ? `<div style="margin-top:0.4rem"><strong>Other Mixxx dirs with a DB (possibly the one Mixxx is actually using):</strong><ul class="install-files">${altLocations}</ul></div>` : ""}
      <div style="margin-top:0.4rem"><strong>Preset files in that folder:</strong></div>
      <ul class="install-files">${presetRows}</ul>
      <div style="margin-top:0.4rem"><strong>MIDI output ports the OS currently exposes:</strong></div>
      <ul class="install-files">${midiList}</ul>
    `;
  } catch (e) {
    out.innerHTML = `<span class="fail">✗ ${escapeHtml(String(e))}</span>`;
  } finally {
    btn.disabled = false;
  }
}

function portMatches(name) {
  return name.toLowerCase().includes("mixtape");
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
$("#find-form")?.addEventListener("submit", runSearch);
$$(".src-btn").forEach(b => b.addEventListener("click", () => setFindSource(b.dataset.source)));
$("#doctor-scan").addEventListener("click", scanDoctor);
$("#pick-dest")?.addEventListener("click", pickDestDir);
$("#settings-save")?.addEventListener("click", saveSettings);
$("#install-controller")?.addEventListener("click", installMixxxController);
$("#diagnose-controller")?.addEventListener("click", diagnoseMixxxController);

refreshMixxxStatus();
loadSettings();
// Refresh Mixxx pill every 10s so "running / ready" toggles live.
setInterval(refreshMixxxStatus, 10000);
