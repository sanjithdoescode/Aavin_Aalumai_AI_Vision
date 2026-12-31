# Aavin Vision AI — Operator User Manual

Welcome to **Aavin Vision AI** (Aavin Aalumai), the automated milk crate and pouch inspection system for Aavin dairy conveyor lines.

This manual explains how to open the system, monitor the conveyor belt, understand inspection results, check past shift records, download CSV reports, and adjust settings.

For an offline copy, see the [operator handbook](handover/README.md). For installation and maintenance, use the [documentation index](README.md).

---

## Table of Contents

1. [What This System Does](#1-what-this-system-does)
2. [Milk Varieties & 12-Liter Crate Rules](#2-milk-varieties--12-liter-crate-rules)
3. [How to Open the Dashboard & Kiosk](#3-how-to-open-the-dashboard--kiosk)
4. [Unlocking Operator Controls (Sign-In)](#4-unlocking-operator-controls-sign-in)
5. [Navigation & Status Indicators](#5-navigation--status-indicators)
6. [Live Operations (Main Control Screen)](#6-live-operations-main-control-screen)
7. [Overhead Conveyor Kiosk (TV Display)](#7-overhead-conveyor-kiosk-tv-display)
8. [Quality & 12 L Compliance](#8-quality--12-l-compliance)
9. [Audit Log & Exporting Shift Reports](#9-audit-log--exporting-shift-reports)
10. [Shift Analytics](#10-shift-analytics)
11. [Settings & Diagnostics](#11-settings--diagnostics)
12. [Desktop Quick-Test Tool (Webcam / CCTV Window)](#12-desktop-quick-test-tool-webcam--cctv-window)
13. [Operator Action Guide (When Alerts Appear)](#13-operator-action-guide-when-alerts-appear)

---

## 1. What This System Does

An overhead camera watches the milk crates moving along the conveyor belt. As each crate passes through the inspection zone in the center of the camera view:

- The AI identifies the **milk variety** (by pouch color and size) and counts **how many pouches** are inside the crate.
- It checks whether the crate matches the **12.0-liter Aavin standard** and contains only **one milk variety** (no mixed pouches).
- Once the crate leaves the inspection zone, the system automatically saves a **photo snapshot**, the **verdict** (Passed, Underfilled, Overfilled, or Mixed), and updates the **shift totals** and **CSV report**.

---

## 2. Milk Varieties & 12-Liter Crate Rules

Every crate is checked against these official Aavin packing targets:

| Milk Variety | Pouch Volume | MRP (per pouch) | Required Pouches per 12 L Crate |
| :--- | :---: | :---: | :---: |
| **Aavin TeaMate 1000ml** (Red 1L) | 1,000 ml (1.0 L) | ₹68 | **12 pouches** |
| **Aavin TeaMate 500ml** (Red 500ml) | 500 ml (0.5 L) | ₹34 | **24 pouches** |
| **Aavin Delite 500ml** (Blue 500ml) | 500 ml (0.5 L) | ₹22 | **24 pouches** |
| **Aavin Gold 500ml** (Yellow 500ml) | 500 ml (0.5 L) | ₹28 | **24 pouches** |
| **Aavin Delite 200ml** (Blue 200ml) | 200 ml (0.2 L) | ₹10 | **60 pouches** *(multi-layer stack)* |

> **Note on 200ml Crates:** Because 200ml pouches are stacked in multiple layers inside the crate (60 pouches total), the overhead camera can only see the top layer. As soon as the system confirms 200ml pouches are inside a crate, it automatically resolves the crate as a full 60-pouch (12.0 L) crate.

---

## 3. How to Open the Dashboard & Kiosk

### Starting the System
- On the plant-floor Linux PC, double-click the **Aavin Vision AI Dashboard** icon on the desktop, **or** open a terminal in the project folder and run:
  ```bash
  ./launch_dashboard.sh
  ```
- If the system is already running in the background as a plant service, you do not need to run anything—just open your web browser.

### Web Addresses (URLs)
- **Operator Dashboard (Control Console):** Open Chrome/Firefox and go to `http://localhost:5000` (or your plant server address, such as `https://vision.aavin.local`).
- **Overhead Kiosk Display (TV Screen):** Go to `http://localhost:5000/monitor` (or click the **Overhead kiosk** button in the top-right corner of the dashboard).

---

## 4. Unlocking Operator Controls (Sign-In)

To protect plant settings, shift resets, and audit downloads from accidental or unauthorized changes, the dashboard asks you to sign in with an **Operator Token**.

![Operator Sign-In Modal](images/user_manual/01_operator_signin.png)

### How to Sign In
1. Click the **Unlock** button (in the top-right header or inside the blue notice banner).
2. In the **Operator Sign-In** popup, paste the **Operator Token** provided by your plant administrator (stored on the server in `web_dashboard/.aavin_api_token` or `AAVIN_API_TOKEN`).
3. Click **Unlock**. The top-right button will change to **Lock**, and live video, telemetry, and controls will appear immediately. Your browser stays unlocked across reloads and restarts until you click **Lock**.

### Locking When Stepping Away
- Click **Lock** in the top-right corner when you finish your shift or leave the workstation unattended.

---

## 5. Navigation & Status Indicators

On the left side of the screen is the **Operations Rail** menu with 5 sections:
1. **Live Operations** — Real-time camera feed, live crate verdict, and shift summary.
2. **Quality & 12 L Compliance** — Pass rate and crate counts broken down by each milk variety.
3. **Audit Log** — Monthly/weekly/daily/shift folders, crate photos, search, and CSV download.
4. **Shift Analytics** — Hourly throughput speed and milk variety share bars.
5. **Settings & Diagnostics** — Switch cameras, upload test videos, adjust sensitivity, and check hardware health.

In the **top-right header**:
- **Lock / Unlock:** Shows whether your operator session is signed in.
- **Live data / Connecting:** Green **Live data** means the screen is receiving real-time updates from the camera system. Amber **Connecting** or **Paused** means updates are delayed or waiting.
- **Overhead kiosk:** Opens the simplified big-screen `/monitor` view in a new browser tab.

---

## 6. Live Operations (Main Control Screen)

This is your main screen during production.

![Live Operations Dashboard](images/user_manual/02_live_operations.png)

### Left Panel: Conveyor Camera & Controls
- **Live Video Window:** Shows the overhead conveyor camera with colored boxes around detected crates and pouches.
- **Belt Status Badge (top-right of camera box):**
  - **Belt moving:** Crates are actively traveling along the conveyor.
  - **Belt stopped:** The conveyor belt is paused (anti-duplicate protection ensures stopped crates are not counted twice).
  - If testing with a recorded clip or simulation, it will show **Replay ·** or **Simulation ·** before the belt status.
- **Counting Mode Toggle (bottom-left below video):**
  - **±1 Precision (Recommended, blue button):** If a single pouch is hidden by glare or another pouch (for example, 23 seen out of 24), the system accepts ±1 pouch as a **Pass** and locks the crate as passed (`Pass Locked`) as soon as it meets target inside the gate.
  - **Pure Vision:** Counts only the exact number of pouches visibly seen by the camera with zero ±1 tolerance. *(Note: If your administrator enabled Strict Counting policy on the server, ±1 Precision is locked off.)*
- **Auto-log ON / OFF:** Shows whether crates are automatically saved to the audit log as they exit the inspection zone. *(In Simulation or Replay test mode, it displays **Read-only** so test videos never mix into real production counts.)*
- **Inspect crate (Blue button, bottom-right below video):** Lets you manually log the crate currently centered in the inspection zone. This button is enabled only when a real camera is live, a crate is ready in the zone, and that crate has not already been logged.

### Right Panel: Live Crate Inspection Card
Displays the current crate being inspected:
- **Color & Verdict:**
  - **Green (`Inspection passed`):** Crate meets the 12 L target (for example, `PASSED (12.0L / 24 Pkts)`).
  - **Green `Pass Locked` badge:** Confirms the crate already passed cleanly in the center zone and will stay passed even if a hand or glare passes over it as it exits.
  - **Amber (`Inspection warning`) / Red (`Quality defect`):** Crate is underfilled, overfilled, or contains mixed milk varieties.
  - **White (`Awaiting crate`):** Conveyor is clear and ready for the next crate.
- **Verified pouches & Crate volume:** Shows the pouch count vs. target (e.g., `24 / 24`) and liters (`12.0 L` vs. `12.0 L target`). If `±1 Precision` was used, the smaller text underneath shows the raw camera count (e.g., `Pure Vision: 23 pkts`).
- **Detected pouch breakdown:** Lists each milk variety detected inside the current crate.

### Bottom Section: Shift Summary & Reset
- **Shift summary (5 cards):** Shows **Crates inspected** (with passed vs. defects), **Pass rate (%)**, **Milk pouches**, **Milk volume (L)**, and **Shift valuation (₹)** for the active shift.
- **Reset shift counters button:** Starts a brand-new shift counter at `0`. A confirmation popup asks you to confirm before resetting. *(Tip: Export your current shift CSV from the Audit Log before resetting if you want an immediate copy.)*
- **Recent alerts widget (bottom-right corner):** Shows recent defect alerts (`UNDERFILLED`, `OVERFILLED`, etc.). Click it to expand or jump straight to the Audit Log.

---

## 7. Overhead Conveyor Kiosk (TV Display)

Open `/monitor` (or click **Overhead kiosk**) on an overhead TV or plant-floor display near the conveyor line so packing staff can see crate verdicts from a distance.

![Overhead Conveyor Kiosk](images/user_manual/09_overhead_kiosk.png)

### Key Features of the Kiosk View
- **Large Color-Coded Verdict Box:**
  - **Blue / Light Sky:** `Awaiting crate` (ready for next crate).
  - **Green:** `PASSED` (crate has full 12.0 L count).
  - **Amber:** Warning (camera paused, starting, or overfill warning).
  - **Red:** Quality defect (underfilled or mixed pouches—check crate immediately!).
- **Fullscreen Button (top-right):** Expands the kiosk to fill the entire TV monitor.
- **Bottom Status Bar:** Shows hardware decode mode (`NVDEC`), speed (`fps`), and response latency (`ms`).
- **Hands-Free Recovery:** If the server restarts after maintenance, the kiosk screen automatically reloads itself once the server comes back online.

---

## 8. Quality & 12 L Compliance

Click **Quality & 12 L Compliance** in the left sidebar to inspect how well each milk product is meeting the 12-liter standard during the current shift.

![Quality and 12L Compliance](images/user_manual/03_quality_compliance.png)

- **Shift compliance (top bar):** Overall **Pass rate (%)**, total **Passed** crates, and total **Defects**.
- **12 L crate targets by variant (5 cards):** One card per milk SKU (`Aavin TeaMate 1000ml`, `Aavin TeaMate 500ml`, `Aavin Delite 500ml`, `Aavin Delite 200ml`, `Aavin Gold 500ml`). Each card shows:
  - Its required target (`12`, `24`, or `60 pouches / 12 L`)
  - Total **Crates**, **Pouches**, and **Recent issues**
  - Recent inspection pass summary at the bottom of the card
- **Warnings and defects in recent inspections (bottom panel):** Summarizes the most frequent problems found recently (`Underfilled`, `Overfilled`, `Mixed variants`).

---

## 9. Audit Log & Exporting Shift Reports

Click **Audit Log** in the left sidebar to browse historical records, inspect crate photos, or download spreadsheet reports.

### Browsing Shift & Archive Folders

![Audit Log Folders](images/user_manual/04_audit_folders.png)

Records are automatically filed into folders by time:
**Month → Week → Day → Shift**

Daily shifts follow standard plant windows:
- **Morning Shift:** `09:00 – 14:00`
- **Evening Shift:** `14:00 – 21:00`
- **Night Shift:** `21:00 – 06:00`

**Helpful controls:**
- Click any folder to drill down, or use **Back** / the breadcrumb trail (`All Months > December 2026 > ...`) to move back up.
- Click **Current shift** to jump straight to the active shift folder.
- Click **Recent crate inspections** (the blue sliding button) to toggle the crate table open or closed.

### Searching, Filtering & Viewing Crate Photos

![Audit Log Table](images/user_manual/05_audit_table.png)

Once a shift is opened (or **Recent crate inspections** is expanded):
- **Search box:** Type a Crate ID (e.g., `CR-20261229`) or milk variety name (e.g., `TeaMate`).
- **Verdict filter:** Filter by **All**, **Passed**, **Warnings**, or **Defects**.
- **Export shift CSV (blue button):** Downloads a `.csv` file (opens directly in Microsoft Excel or LibreOffice Calc) for the selected shift (or current shift).
- **View Crate Photo:** Click any thumbnail image on the left of a row to open the full-resolution snapshot popup:

![Audit Snapshot Modal](images/user_manual/06_audit_snapshot_modal.png)

The popup shows the full annotated conveyor photograph, exact inspection timestamp, verified pouch count, crate volume, retail value, and any precision/layer notes.

---

## 10. Shift Analytics

Click **Shift Analytics** in the left sidebar to track production speed and milk product mix for the active shift.

![Shift Analytics](images/user_manual/07_shift_analytics.png)

- **Current shift summary:** Displays the shift start timestamp and the 5 shift KPI cards.
- **Average shift throughput:** Shows **Crates per hour** and **Litres per hour** calculated over elapsed shift time.
- **Pouches by milk variant:** Horizontal progress bars showing pouch totals and percentage share for each Aavin milk variety.

---

## 11. Settings & Diagnostics

Click **Settings & Diagnostics** in the left sidebar to change camera inputs, upload test clips, tune detection sensitivity, or check hardware status.

![Settings and Diagnostics](images/user_manual/08_settings_diagnostics.png)

### Camera Source (Top-Left Card)
1. Click the **Video input** dropdown to choose between:
   - **Hi-Focus CCTV Camera** (live overhead RTSP camera—the normal production source)
   - **USB / Built-in Webcams** (if plugged in)
   - **Test Simulation** or previously **Uploaded Videos**
2. Click **Apply camera source** to switch immediately. Click **Refresh sources** to re-scan plugged-in cameras.
3. **Upload a conveyor test video:** Click **Choose File** to upload an `.mp4` or `.mkv` video clip (up to 512 MB) to test inspection without affecting real production totals.

### Inspection Settings (Top-Right Card)
- **Confidence threshold slider (10% – 90%, default 40%):** Controls how strict the AI is before recognizing an object. Lowering it detects faint/partially covered pouches; raising it reduces false detections.
- **Automatically log inspected crates:** Keep checked during normal operation so crates are recorded automatically.
- **±1 Precision error correction:** Keep checked for normal ±1 pouch occlusion tolerance and early pass-locking; uncheck for strict Pure Vision counting.
- Click **Save inspection settings** after making changes.

### Pipeline Diagnostics (Bottom Card)
Shows live technical health for support staff: active camera source (with password masked as `****`), pipeline status (`LIVE`), decoder (`NVDEC`), model mode (`TensorRT FP16`), GPU name & memory, Capture/Inference/Stream FPS, frame age, inference latency, app version (`2.1.0-rs`), and expandable **GStreamer logs**.

---

## 12. Desktop Quick-Test Tool (Webcam / CCTV Window)

For quick camera alignment or testing outside the web browser, run `./scripts/launch_webcam_test.sh` on a Linux desktop.

**Keyboard Controls inside the Camera Window:**

| Key | Action |
| :---: | :--- |
| **`q`** or **`ESC`** | Close the inspection window |
| **`s`** | Save a full-resolution snapshot to `inspection_results/` and log to CSV |
| **`c`** | Switch between available cameras |
| **`+`** / **`-`** | Raise or lower AI confidence threshold live |

---

## 13. Operator Action Guide (When Alerts Appear)

| What You See on Screen | What It Means | What You Should Do |
| :--- | :--- | :--- |
| **Green `PASSED`** | Crate has exact 12.0 L count and single milk variety. | Let crate proceed to dispatch normally. |
| **Red `UNDERFILLED` (e.g., `21 / 24`)** | Crate is missing pouches. | Pull crate aside or add the missing pouches before dispatch. |
| **Amber/Red `OVERFILLED` (e.g., `25 / 24`)** | Extra pouch(es) detected in crate. | Remove extra pouch(es) to prevent pouch puncture during stacking. |
| **Red `MIXED` / `MISMATCH`** | Two different milk varieties are inside the same crate. | Separate the mixed pouches into their proper crates. |
| **`Camera feed paused` / `Camera standby`** | Camera connection dropped or CCTV camera is powered off/unplugged. | Check CCTV power and network cable; wait a few seconds for auto-reconnect, or check **Settings & Diagnostics**. |
| **Red banner: `Persistence degraded: automated crate logging is paused`** | Storage disk is full or the database needs technical attention. | **Stop the conveyor belt** so crates are not missed, and contact the engineering/maintenance team immediately. |
| **`Vision pipeline error`** | GPU or AI engine encountered an error and is recovering. | Wait 10–15 seconds for automatic recovery. If it stays red, contact engineering support. |
