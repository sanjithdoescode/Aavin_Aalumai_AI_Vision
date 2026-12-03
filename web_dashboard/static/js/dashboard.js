/**
 * தமிழ்நாடு அரசு — ஆவின் ஆளுமை (Aavin Aalumaai)
 * Production Industrial Vision AI Dashboard Controller
 * Real-time polling, Web Audio alerts, KPI binding, Overlap Resolver, and Booth Dispatch.
 */

// Audio Synthesis using Web Audio API (Zero external MP3 dependencies)
class PlantSoundFX {
  constructor() {
    this.ctx = null;
    this.enabled = true;
  }

  init() {
    if (!this.ctx) {
      const AudioCtx = window.AudioContext || window.webkitAudioContext;
      if (AudioCtx) this.ctx = new AudioCtx();
    }
  }

  playPass() {
    if (!this.enabled) return;
    this.init();
    if (!this.ctx) return;
    try {
      const osc = this.ctx.createOscillator();
      const gain = this.ctx.createGain();
      osc.type = "sine";
      osc.frequency.setValueAtTime(587.33, this.ctx.currentTime); // D5
      osc.frequency.exponentialRampToValueAtTime(880.0, this.ctx.currentTime + 0.15); // A5
      gain.gain.setValueAtTime(0.15, this.ctx.currentTime);
      gain.gain.exponentialRampToValueAtTime(0.01, this.ctx.currentTime + 0.35);
      osc.connect(gain);
      gain.connect(this.ctx.destination);
      osc.start();
      osc.stop(this.ctx.currentTime + 0.35);
    } catch (e) {
      console.warn("Audio playback error:", e);
    }
  }

  playDefect() {
    if (!this.enabled) return;
    this.init();
    if (!this.ctx) return;
    try {
      const now = this.ctx.currentTime;
      [0, 0.18].forEach((delay) => {
        const osc = this.ctx.createOscillator();
        const gain = this.ctx.createGain();
        osc.type = "sawtooth";
        osc.frequency.setValueAtTime(220, now + delay);
        osc.frequency.exponentialRampToValueAtTime(160, now + delay + 0.12);
        gain.gain.setValueAtTime(0.25, now + delay);
        gain.gain.exponentialRampToValueAtTime(0.01, now + delay + 0.14);
        osc.connect(gain);
        gain.connect(this.ctx.destination);
        osc.start(now + delay);
        osc.stop(now + delay + 0.15);
      });
    } catch (e) {
      console.warn("Audio playback error:", e);
    }
  }
}

const soundFX = new PlantSoundFX();

// State Tracker to avoid duplicate sounds
let lastLoggedCrateId = "";
let lastAlertId = "";

// Variant Specs for Math Calculations
const VARIANT_SPECS = {
  red_1000: { name: "Aavin TeaMate 1000ml", vol: 1.0, price: 68.0, standard: 12 },
  red_500:  { name: "Aavin TeaMate 500ml",  vol: 0.5, price: 34.0, standard: 24 },
  gold_500: { name: "Aavin Gold 500ml", vol: 0.5, price: 28.0, standard: 24 },
  blue_500: { name: "Aavin Delite 500ml", vol: 0.5, price: 22.0, standard: 24 },
  blue_200: { name: "Aavin Delite 200ml", vol: 0.2, price: 10.0, standard: 60 },
};

// -----------------------------------------------------------------------------
// Core Polling & UI Updater
// -----------------------------------------------------------------------------
async function fetchStats() {
  try {
    const res = await fetch("/api/stats");
    if (!res.ok) return;
    const data = await res.json();
    renderStats(data);
  } catch (err) {
    console.error("Error fetching stats:", err);
  }
}

async function fetchCrates() {
  try {
    const res = await fetch("/api/crates");
    if (!res.ok) return;
    const crates = await res.json();
    renderRecentCrates(crates);
  } catch (err) {
    console.error("Error fetching crates:", err);
  }
}

async function fetchAlerts() {
  try {
    const res = await fetch("/api/alerts");
    if (!res.ok) return;
    const alerts = await res.json();
    renderAlerts(alerts);
  } catch (err) {
    console.error("Error fetching alerts:", err);
  }
}

async function fetchBooth() {
  try {
    const res = await fetch("/api/booth");
    if (!res.ok) return;
    const booth = await res.json();
    renderBooth(booth);
  } catch (err) {
    console.error("Error fetching booth:", err);
  }
}

async function fetchCameras() {
  try {
    const res = await fetch("/api/cameras");
    if (!res.ok) return;
    const cameras = await res.json();
    const select = document.getElementById("select-camera");
    if (select && cameras.length > 0) {
      const activeCam = cameras.find(c => c.active);
      select.innerHTML = cameras.map(c => `
        <option value="${c.id}" ${c.active ? "selected" : ""}>${c.name}</option>
      `).join("");
      if (activeCam) {
        select.value = activeCam.id;
      }
    }
  } catch (err) {
    console.error("Error fetching cameras:", err);
  }
}

function renderStats(data) {
  // Overall Shift KPIs
  setText("kpi-total-crates", data.total_crates.toLocaleString());
  setText("kpi-total-packets", data.total_packets.toLocaleString());
  setText("kpi-total-liters", data.total_liters.toFixed(1) + " L");
  setText("kpi-total-value", "₹" + Math.round(data.total_value_rs).toLocaleString("en-IN"));
  setText("kpi-pass-rate", data.pass_rate_pct + "%");
  const vramText = data.gpu_vram_mb ? ` (${data.gpu_vram_mb} MB VRAM)` : "";
  setText("badge-model-mode", (data.model_mode || "GPU") + vramText);

  // 5-Variant Crate Classification Scoreboard
  const cv = data.crate_variant_counts || {};
  const pv = data.variant_counts || {};

  ["red_1000", "red_500", "gold_500", "blue_500", "blue_200"].forEach((k) => {
    const crateCount = cv[k] || 0;
    const pktCount = pv[k] || 0;
    const spec = VARIANT_SPECS[k];
    const vol = pktCount * spec.vol;
    const val = pktCount * spec.price;

    setText(`crate-${k}`, crateCount.toLocaleString());
    setText(`pkts-${k}`, pktCount.toLocaleString() + " pkts");
    setText(`liters-${k}`, vol.toFixed(1) + " L");
    setText(`val-${k}`, "₹" + Math.round(val).toLocaleString("en-IN"));
  });

  // Real-Time Crate Frame Status
  const frame = data.current_frame || {};
  const verdictBox = document.getElementById("verdict-box");
  const verdictText = document.getElementById("verdict-text");
  const verdictDesc = document.getElementById("verdict-desc");

  if (verdictBox && verdictText && verdictDesc) {
    verdictBox.className = "status-verdict-box";
    if (frame.verdict_level === "pass") {
      verdictBox.classList.add("verdict-pass");
    } else if (frame.verdict_level === "defect") {
      verdictBox.classList.add("verdict-defect");
    } else if (frame.verdict_level === "warn") {
      verdictBox.classList.add("verdict-warn");
    }

    verdictText.textContent = frame.verdict || "WAITING FOR CRATE";
    
    if (frame.has_crate) {
      const compNotice = frame.is_compensated ? ` | [${frame.overlap_note}]` : "";
      verdictDesc.textContent = `Dominant SKU: ${frame.dominant_name} | Liters: ${frame.total_liters}L | Expected: ${frame.expected_packets} pkts${compNotice}`;
    } else {
      verdictDesc.textContent = "Position crate on conveyor directly under the vision camera.";
    }
  }

  // Dual-Stage Counting Accuracy & Error Regulation Engine
  setText("lbl-optical-pkts", frame.raw_optical_packets !== undefined ? frame.raw_optical_packets : (frame.total_packets || 0));
  setText("lbl-temporal-pkts", frame.temporal_smoothed_packets !== undefined ? frame.temporal_smoothed_packets : (frame.raw_optical_packets || 0));
  setText("lbl-verified-pkts", frame.verified_packets !== undefined ? frame.verified_packets : (frame.total_packets || 0));
  setText("lbl-expected-pkts", frame.expected_packets || 24);
  setText("lbl-overlap-note", frame.regulation_note || frame.overlap_note || "Normal Optical Inspection");

  const badgeOverlap = document.getElementById("badge-overlap-status");
  if (badgeOverlap) {
    const compType = frame.compensation_type || "DIRECT";
    if (compType === "DEFECT" || frame.verdict_level === "defect") {
      badgeOverlap.textContent = "DEFECT DETECTED";
      badgeOverlap.style.background = "#fef2f2";
      badgeOverlap.style.borderColor = "#fecaca";
      badgeOverlap.style.color = "#dc2626";
    } else {
      badgeOverlap.textContent = "EXACT OPTICAL MATCH";
      badgeOverlap.style.background = "#f1f5f9";
      badgeOverlap.style.borderColor = "#cbd5e1";
      badgeOverlap.style.color = "#475569";
    }
  }

  // Conveyor Motion Badge
  const convState = frame.conveyor_state || "MOVING";
  const convBadge = document.getElementById("badge-conveyor-state");
  const convText = document.getElementById("text-conveyor-state");
  const convDot = document.getElementById("dot-conveyor-state");
  if (convBadge && convText) {
    if (convState === "MOVING") {
      convBadge.style.background = "#ecfdf5";
      convBadge.style.color = "#059669";
      convBadge.style.borderColor = "#a7f3d0";
      if (convDot) convDot.style.background = "#059669";
      convText.textContent = `CONVEYOR: MOVING (${frame.conveyor_speed_px || 0} px/f)`;
    } else {
      convBadge.style.background = "#fffbeb";
      convBadge.style.color = "#d97706";
      convBadge.style.borderColor = "#fde68a";
      if (convDot) convDot.style.background = "#d97706";
      convText.textContent = "CONVEYOR: STOPPED (HOLDING)";
    }
  }

  // Live FPS & Latency
  setText("live-fps-badge", `${frame.fps || 0} FPS | ${frame.latency_ms || 0}ms`);

  // Shift Variant Distribution Progress Bars
  const total = data.total_packets || 1;
  updateVariantBar("blue_500", pv.blue_500 || 0, total);
  updateVariantBar("gold_500", pv.gold_500 || 0, total);
  updateVariantBar("blue_200", pv.blue_200 || 0, total);
  updateVariantBar("red_500", pv.red_500 || 0, total);
  updateVariantBar("red_1000", pv.red_1000 || 0, total);
}

function updateVariantBar(key, count, total) {
  const pct = Math.min(100, Math.round((count / Math.max(total, 1)) * 100));
  const fillElem = document.getElementById(`bar-${key}`);
  const valElem = document.getElementById(`val-${key}`);
  if (fillElem) fillElem.style.width = `${pct}%`;
  if (valElem) valElem.textContent = `${count} (${pct}%)`;
}

function renderRecentCrates(crates) {
  const tbody = document.getElementById("crates-tbody");
  if (!tbody) return;

  if (crates.length === 0) {
    tbody.innerHTML = `<tr><td colspan="7" style="text-align:center; color: var(--text-dim); padding: 2rem;">No crates logged in this shift yet. Position crate on conveyor to initiate inspection.</td></tr>`;
    return;
  }

  // Play audio on new logged crate
  if (crates.length > 0 && crates[0].crate_id !== lastLoggedCrateId) {
    lastLoggedCrateId = crates[0].crate_id;
    if (crates[0].verdict_level === "pass") {
      soundFX.playPass();
    } else {
      soundFX.playDefect();
    }
  }

  tbody.innerHTML = crates.map((c) => {
    let badgeStyle = "background: rgba(16, 185, 129, 0.15); color: #10b981; border: 1px solid rgba(16, 185, 129, 0.3);";
    if (c.verdict_level === "defect") {
      badgeStyle = "background: rgba(244, 63, 94, 0.15); color: #f43f5e; border: 1px solid rgba(244, 63, 94, 0.3);";
    } else if (c.verdict_level === "warn") {
      badgeStyle = "background: rgba(245, 158, 11, 0.15); color: #f59e0b; border: 1px solid rgba(245, 158, 11, 0.3);";
    }

    const opticalInfo = c.is_compensated 
      ? `<span style="color: #38bdf8; font-weight:700;">${c.verified_packets} pkts</span> <span style="font-size:0.75rem; color:var(--text-dim);">(Optical: ${c.raw_optical_packets})</span>`
      : `<span style="font-weight:700;">${c.verified_packets || c.total_packets} / ${c.expected_packets} pkts</span>`;

    return `
      <tr>
        <td style="font-family: 'JetBrains Mono', monospace; font-size: 0.8rem; color: var(--text-muted);">${c.timestamp}</td>
        <td style="font-weight: 700; font-family: 'JetBrains Mono', monospace;">${c.crate_id}</td>
        <td>
          <img src="${c.snapshot_url}" alt="${c.crate_id}" class="thumb-preview" onclick="openImageModal('${c.snapshot_url}')" />
        </td>
        <td><strong>${c.dominant_name}</strong></td>
        <td>${opticalInfo}</td>
        <td style="font-family: 'JetBrains Mono', monospace;">${c.total_liters} L</td>
        <td><span class="badge-tag" style="${badgeStyle}">${c.verdict}</span></td>
      </tr>
    `;
  }).join("");
}

function renderAlerts(alerts) {
  const container = document.getElementById("alert-feed");
  if (!container) return;

  if (alerts.length === 0) {
    container.innerHTML = `<div style="text-align: center; color: var(--text-dim); padding: 1.5rem;">No active defect alerts. System normal.</div>`;
    return;
  }

  // Play buzzer on new defect alert
  if (alerts.length > 0 && alerts[0].id !== lastAlertId) {
    lastAlertId = alerts[0].id;
    if (alerts[0].level === "defect") {
      soundFX.playDefect();
    }
  }

  container.innerHTML = alerts.map((a) => {
    let alertClass = "alert-item";
    if (a.level === "defect") alertClass += " alert-defect";
    else if (a.level === "pass") alertClass += " alert-pass";

    return `
      <div class="${alertClass}">
        <span class="alert-time">${a.timestamp}</span>
        <div style="flex: 1;">
          <div style="font-weight: 600;">${a.message}</div>
          ${a.crate_id !== "N/A" ? `<div style="font-size: 0.75rem; color: var(--text-dim);">Reference: ${a.crate_id}</div>` : ""}
        </div>
      </div>
    `;
  }).join("");
}

function renderBooth(booth) {
  setText("booth-name", `${booth.name} (${booth.booth_id})`);
  setText("booth-vehicle", booth.vehicle_no);

  const req = booth.requirements || {};
  const loaded = booth.loaded || {};

  const totalReq = Object.values(req).reduce((a, b) => a + b, 0);
  const totalLoaded = Object.values(loaded).reduce((a, b) => a + b, 0);
  const overallPct = totalReq > 0 ? Math.min(100, Math.round((totalLoaded / totalReq) * 100)) : 0;

  setText("booth-progress-text", `${totalLoaded} / ${totalReq} Packets Loaded (${overallPct}%)`);
  const bar = document.getElementById("booth-progress-fill");
  if (bar) bar.style.width = `${overallPct}%`;

  const tbody = document.getElementById("booth-skus-tbody");
  if (!tbody) return;

  const skuKeys = ["blue_500", "blue_200", "gold_500", "red_1000", "red_500"];
  const names = {
    blue_500: "Aavin Delite 500ml",
    blue_200: "Aavin Delite 200ml",
    gold_500: "Aavin Gold 500ml",
    red_1000: "Aavin TeaMate 1000ml",
    red_500: "Aavin TeaMate 500ml",
  };

  tbody.innerHTML = skuKeys.map((k) => {
    const r = req[k] || 0;
    const l = loaded[k] || 0;
    const pct = r > 0 ? Math.min(100, Math.round((l / r) * 100)) : (l > 0 ? 100 : 0);
    const statusBadge = l >= r && r > 0 
      ? `<span class="badge-tag" style="background: rgba(16, 185, 129, 0.2); color: #10b981;">COMPLETE</span>`
      : `<span class="badge-tag" style="background: rgba(245, 158, 11, 0.2); color: #f59e0b;">PENDING</span>`;

    return `
      <tr>
        <td style="font-weight: 600;">${names[k] || k}</td>
        <td style="font-family: 'JetBrains Mono', monospace;">${r}</td>
        <td style="font-family: 'JetBrains Mono', monospace; font-weight: 700;">${l}</td>
        <td>${pct}%</td>
        <td>${statusBadge}</td>
      </tr>
    `;
  }).join("");
}

function setText(id, text) {
  const el = document.getElementById(id);
  if (el) el.textContent = text;
}

// -----------------------------------------------------------------------------
// Interactive Action Handlers
// -----------------------------------------------------------------------------
async function triggerCrateLog() {
  soundFX.init();
  try {
    const res = await fetch("/api/trigger_crate", { method: "POST" });
    const data = await res.json();
    if (data.success) {
      fetchStats();
      fetchCrates();
      fetchAlerts();
    } else {
      alert("Trigger: " + data.message);
    }
  } catch (err) {
    alert("Trigger error: " + err);
  }
}

async function resetShiftConfirm() {
  if (confirm("Are you sure you want to RESET all production & crate counts for this shift?")) {
    try {
      const res = await fetch("/api/reset_shift", { method: "POST" });
      const data = await res.json();
      if (data.success) {
        fetchStats();
        fetchCrates();
        fetchAlerts();
      }
    } catch (err) {
      alert("Reset error: " + err);
    }
  }
}

async function updateConfidence(val) {
  document.getElementById("conf-display").textContent = parseFloat(val).toFixed(2);
  try {
    await fetch("/api/settings", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ confidence_threshold: parseFloat(val) }),
    });
  } catch (err) {
    console.error("Settings error:", err);
  }
}

function setConfPreset(val) {
  const slider = document.getElementById("slider-conf");
  if (slider) {
    slider.value = val;
  }
  updateConfidence(val);
}

async function updateCameraIndex(idx) {
  const select = document.getElementById("select-camera");
  const streamImg = document.getElementById("live-stream") || document.getElementById("main-stream-img");
  const badge = document.getElementById("live-fps-badge");
  
  if (badge) badge.textContent = "Switching feed...";
  
  try {
    const res = await fetch("/api/settings", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ camera_index: idx }),
    });
    const data = await res.json();
    if (!data.success) {
      console.warn("Camera Notice:", data.message);
    }
  } catch (err) {
    console.error("Camera switch error:", err);
  } finally {
    // Smooth, instant stream reload with cache-busting timestamp
    if (streamImg) {
      streamImg.src = "/video_feed?t=" + Date.now();
    }
    await fetchCameras();
    fetchAlerts();
  }
}

async function uploadConveyorVideo(input) {
  if (!input.files || input.files.length === 0) return;
  const file = input.files[0];
  const formData = new FormData();
  formData.append("video", file);

  const btn = document.getElementById("btn-upload-video");
  const origText = btn ? btn.textContent : "Upload Video";
  if (btn) {
    btn.textContent = "Uploading...";
    btn.disabled = true;
  }

  try {
    const res = await fetch("/api/upload_video", {
      method: "POST",
      body: formData,
    });
    const data = await res.json();
    if (data.success) {
      const streamImg = document.getElementById("live-stream") || document.getElementById("main-stream-img");
      if (streamImg) {
        streamImg.src = "/video_feed?t=" + Date.now();
      }
      await fetchCameras();
      const select = document.getElementById("select-camera");
      if (select && data.id) {
        select.value = data.id;
      }
      fetchAlerts();
    } else {
      alert("Upload failed: " + data.message);
    }
  } catch (err) {
    alert("Error uploading video: " + err);
  } finally {
    if (btn) {
      btn.textContent = origText;
      btn.disabled = false;
    }
    input.value = "";
  }
}

function openImageModal(src) {
  const modal = document.getElementById("image-modal");
  const modalImg = document.getElementById("modal-img");
  if (modal && modalImg) {
    modalImg.src = src;
    modal.style.display = "flex";
  }
}

function closeImageModal() {
  const modal = document.getElementById("image-modal");
  if (modal) modal.style.display = "none";
}

// Sound toggle
function toggleAudio() {
  soundFX.init();
  soundFX.enabled = !soundFX.enabled;
  const lbl = document.getElementById("lbl-audio-text");
  const btn = document.getElementById("btn-toggle-audio");
  if (lbl) {
    lbl.textContent = soundFX.enabled ? "Audio: ON" : "Audio: MUTED";
  }
  if (btn) {
    btn.style.opacity = soundFX.enabled ? "1.0" : "0.55";
  }
}

// -----------------------------------------------------------------------------
// Initialization & Polling Interval
// -----------------------------------------------------------------------------
document.addEventListener("DOMContentLoaded", () => {
  // Initial Fetches
  fetchCameras();
  fetchStats();
  fetchCrates();
  fetchAlerts();
  fetchBooth();

  // Periodic polling
  setInterval(fetchStats, 600);
  setInterval(fetchCrates, 1500);
  setInterval(fetchAlerts, 2000);
  setInterval(fetchBooth, 3000);

  // Initialize audio on first user click
  document.body.addEventListener("click", () => soundFX.init(), { once: true });

  // Stream auto-reconnect recovery handler (guarantees feed never freezes permanently)
  const streamImg = document.getElementById("live-stream") || document.getElementById("main-stream-img");
  if (streamImg) {
    streamImg.onerror = () => {
      setTimeout(() => {
        streamImg.src = "/video_feed?t=" + Date.now();
      }, 1200);
    };
  }
});
