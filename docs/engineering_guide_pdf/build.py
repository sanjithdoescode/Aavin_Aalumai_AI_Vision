#!/usr/bin/env python3
"""Builds the Aavin Aalumai Engineering & Maintainer Handover Guide PDF.

Usage:
    python3 docs/engineering_guide_pdf/build.py
Output:
    Aavin_Aalumai_Engineering_Maintainer_Guide.pdf (written to repository root)
"""

from __future__ import annotations

import os
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
OUT_PDF = ROOT / "Aavin_Aalumai_Engineering_Maintainer_Guide.pdf"
OUT_HTML = HERE / "guide.html"
LOGO = ROOT / "web_dashboard" / "frontend" / "src" / "assets" / "aavin_aalumai_logo.jpg"

CHROME_CANDIDATES = [
    Path("/home/aavin/.cache/puppeteer/chrome-headless-shell/linux-146.0.7680.31/chrome-headless-shell-linux64/chrome-headless-shell"),
    Path("/usr/bin/google-chrome"),
]

DOC_REF = "AA-ENG-MNT-001"
REV = "2.1"
DATE = "29 December 2026"
TOTAL_PAGES = 14

CSS = """
@page { size: A4; margin: 0; }
* { box-sizing: border-box; }
html, body { margin: 0; padding: 0; }
body {
  font-family: "Liberation Sans", "DejaVu Sans", Arial, sans-serif;
  color: #152232; font-size: 8.6pt; line-height: 1.39;
  -webkit-print-color-adjust: exact; print-color-adjust: exact;
}
.page {
  width: 210mm; height: 297mm; padding: 12mm 14mm 13mm 14mm;
  position: relative; page-break-after: always; overflow: hidden; background: #ffffff;
}
.page:last-child { page-break-after: auto; }
.ph {
  display: flex; justify-content: space-between; align-items: baseline;
  border-bottom: 1.4px solid #0f2942; padding-bottom: 1.8mm; margin-bottom: 4.4mm;
  font-size: 7pt; letter-spacing: .09em; text-transform: uppercase; color: #52657a;
}
.pf {
  position: absolute; left: 14mm; right: 14mm; bottom: 7.5mm;
  border-top: 1px solid #d2dde9; padding-top: 1.6mm;
  font-size: 7pt; color: #718499; display: flex; justify-content: space-between;
}
h2 {
  font-size: 12.2pt; color: #0f2942; margin: 0 0 2.8mm 0;
  display: flex; align-items: center; gap: 2.5mm; line-height: 1.15;
}
h2 .num {
  font-size: 8.6pt; font-weight: 700; color: #ffffff; background: #0f2942;
  border-radius: 1.2mm; padding: .8mm 2.1mm; letter-spacing: .03em;
}
h3 {
  font-size: 8.1pt; text-transform: uppercase; letter-spacing: .065em;
  color: #165bbb; margin: 3.1mm 0 1.4mm 0;
}
p { margin: 0 0 1.9mm 0; }
ul, ol { margin: 0 0 2.2mm 0; padding-left: 4.8mm; }
li { margin-bottom: .9mm; }
code {
  font-family: "DejaVu Sans Mono", monospace; font-size: 7.2pt;
  background: #edf2f8; color: #0f2942; padding: .25mm 1mm; border-radius: .8mm;
}
pre {
  background: #0f172a; color: #e2e8f0; border-left: 3px solid #3b82f6;
  padding: 2.2mm 3mm; font-family: "DejaVu Sans Mono", monospace;
  font-size: 6.85pt; line-height: 1.44; margin: 0 0 2.4mm 0; border-radius: 1mm;
  white-space: pre-wrap; word-break: break-word;
}
pre.light {
  background: #f5f8fc; color: #152232; border: .7px solid #d5e1ee;
  border-left: 3px solid #165bbb;
}
table { width: 100%; border-collapse: collapse; font-size: 7.5pt; margin-bottom: 2.6mm; }
th {
  background: #0f2942; color: #ffffff; text-align: left; padding: 1.55mm 2mm;
  font-weight: 700; font-size: 7.2pt; letter-spacing: .02em;
}
td { padding: 1.25mm 2mm; border-bottom: .6px solid #e1e8f0; vertical-align: top; }
tbody tr:nth-child(even) td { background: #f8fafd; }
table.grid td, table.grid th { border: .6px solid #d1dde9; }
table.dense { font-size: 7.05pt; }
table.dense th { padding: 1.3mm 1.8mm; font-size: 6.9pt; }
table.dense td { padding: 1.05mm 1.8mm; }
td.grp {
  background: #e6eff9 !important; color: #0f2942; font-weight: 700;
  font-size: 6.9pt; text-transform: uppercase; letter-spacing: .06em;
}

.note {
  background: #f0f6fd; border: .7px solid #c7dcf5; border-left: 3px solid #165bbb;
  padding: 2.1mm 2.8mm; margin: 0 0 2.5mm 0; font-size: 7.9pt; border-radius: 1mm;
}
.warn {
  background: #fef2f2; border: .7px solid #fecaca; border-left: 3px solid #b91c1c;
  padding: 2.1mm 2.8mm; margin: 0 0 2.5mm 0; font-size: 7.9pt; border-radius: 1mm;
}
.okbox {
  background: #eefaf3; border: .7px solid #bae5cc; border-left: 3px solid #15803d;
  padding: 2.1mm 2.8mm; margin: 0 0 2.5mm 0; font-size: 7.9pt; border-radius: 1mm;
}
.note b { color: #0f3f7a; }
.warn b { color: #991b1b; }
.okbox b { color: #166534; }

.cols2 { display: flex; gap: 4mm; align-items: flex-start; }
.cols2 > div { flex: 1; min-width: 0; }
.cols3 { display: flex; gap: 3.2mm; align-items: stretch; }
.cols3 > div { flex: 1; min-width: 0; }

.card {
  border: .75px solid #d3dfec; border-radius: 1.4mm; padding: 2.4mm 2.8mm;
  background: #fafcff; margin-bottom: 2.2mm;
}
.card h4 { margin: 0 0 1.2mm 0; font-size: 8.1pt; color: #0f2942; }
.pill {
  display: inline-block; padding: .3mm 1.6mm; border-radius: 99px;
  font-size: 6.7pt; font-weight: 700; letter-spacing: .02em;
}
.p-pub  { background: #e0f2fe; color: #075985; }
.p-ksk  { background: #dcfce7; color: #166534; }
.p-opr  { background: #fef3c7; color: #92400e; }
.p-wrt  { background: #fee2e2; color: #991b1b; }
"""

COVER_CSS = """
.cover { padding: 0; background: #ffffff; }
.cover-band {
  height: 10mm;
  background: linear-gradient(90deg, #0b1e33 0%, #0f2942 55%, #165bbb 100%);
}
.cover-hero {
  background: linear-gradient(180deg, #0f2942 0%, #163b63 100%);
  color: #ffffff; padding: 14mm 18mm 12mm 18mm;
}
.brand-row { display: flex; align-items: center; gap: 4.5mm; }
.brand-row img {
  width: 20mm; height: 20mm; object-fit: contain; border-radius: 2.2mm;
  background: #ffffff; padding: 1mm;
}
.kicker {
  font-size: 8.2pt; letter-spacing: .21em; text-transform: uppercase;
  color: #93c5fd; font-weight: 700;
}
.brand-sub { font-size: 8.8pt; color: #cbd5e1; margin-top: .7mm; }
h1 {
  font-size: 25.5pt; line-height: 1.09; margin: 6.5mm 0 0 0;
  color: #ffffff; letter-spacing: -.015em;
}
.sub {
  font-size: 10.6pt; color: #dbeafe; margin-top: 3mm; line-height: 1.42; max-width: 165mm;
}
.rule { height: 2px; background: #3b82f6; width: 40mm; margin: 5.5mm 0 0 0; }
.cover-body { padding: 7.5mm 18mm 12mm 18mm; }
.tiles { display: flex; gap: 3mm; margin-bottom: 6mm; }
.tile {
  flex: 1; border: .8px solid #cddcf0; border-top: 3px solid #0f2942;
  border-radius: 1.2mm; padding: 3mm 2.8mm; background: #f8fbff;
}
.tile .n { font-size: 15pt; font-weight: 700; color: #0f2942; line-height: 1.05; }
.tile .l {
  font-size: 6.8pt; text-transform: uppercase; letter-spacing: .055em;
  color: #52657a; margin-top: 1.3mm; line-height: 1.28;
}
.meta { width: 100%; border-collapse: collapse; font-size: 8.2pt; margin-bottom: 5mm; }
.meta td { border: none; padding: 1.2mm 0; border-bottom: .7px solid #e3ebf4; }
.meta td:first-child {
  color: #5b7086; width: 42mm; text-transform: uppercase;
  font-size: 7pt; letter-spacing: .07em; font-weight: 700;
}
.meta tbody tr:nth-child(even) td { background: transparent; }
.contents { display: flex; gap: 6mm; margin-top: 3.5mm; font-size: 7.85pt; }
.contents div { flex: 1; }
.contents .ct {
  font-size: 6.9pt; letter-spacing: .08em; text-transform: uppercase; font-weight: 700;
  color: #0f2942; border-bottom: 1.2px solid #cbd8e6; padding-bottom: 1.2mm; margin-bottom: 1.8mm;
}
.contents p { margin: 0 0 1.35mm 0; color: #1e293b; display: flex; justify-content: space-between; }
.contents span.pg { color: #165bbb; font-weight: 700; }
.cover-foot {
  position: absolute; left: 18mm; right: 18mm; bottom: 8mm;
  border-top: 1px solid #d2dde9; padding-top: 1.8mm;
  display: flex; justify-content: space-between; font-size: 7.2pt; color: #64748b;
}
"""


def img_uri(path: Path) -> str:
    return Path(os.path.relpath(path.resolve(), HERE.resolve())).as_posix()


def page(body: str, n: int = 0, first: bool = False) -> str:
    if first:
        return f'<div class="page cover">{body}</div>'
    head = (
        '<div class="ph"><div>Aavin Vision AI &middot; Engineering &amp; Maintainer Handover Guide</div>'
        f'<div>{DOC_REF} &middot; Rev {REV}</div></div>'
    )
    foot = (
        f'<div class="pf"><div>{DOC_REF} &middot; Confidential Internal Engineering Handover &middot; {DATE}</div>'
        f'<div>Page {n} of {TOTAL_PAGES}</div></div>'
    )
    return f'<div class="page">{head}{body}{foot}</div>'


ARCH_SVG = """
<svg viewBox="0 0 980 230" width="100%" style="display:block;margin:0 0 2.6mm 0">
  <defs>
    <marker id="arw" markerWidth="8" markerHeight="8" refX="7" refY="4" orient="auto">
      <path d="M0,0 L8,4 L0,8 z" fill="#165bbb"/>
    </marker>
    <marker id="arw-d" markerWidth="8" markerHeight="8" refX="7" refY="4" orient="auto">
      <path d="M0,0 L8,4 L0,8 z" fill="#0f2942"/>
    </marker>
  </defs>

  <rect x="4" y="14" width="174" height="196" rx="6" fill="#f3f8fe" stroke="#165bbb" stroke-width="1.6"/>
  <text x="91" y="34" text-anchor="middle" font-size="12.5" font-weight="700" fill="#0f2942">1. VIDEO INGEST</text>
  <text x="91" y="50" text-anchor="middle" font-size="10.5" fill="#165bbb">crate: aavin-video</text>
  <rect x="14" y="62" width="154" height="32" rx="4" fill="#fff" stroke="#cbd8e6"/>
  <text x="91" y="76" text-anchor="middle" font-size="10" font-weight="700" fill="#1e293b">GstRTSPReader</text>
  <text x="91" y="89" text-anchor="middle" font-size="9" fill="#475569">rtspsrc + nvh265dec (4s WD)</text>
  <rect x="14" y="101" width="154" height="30" rx="4" fill="#fff" stroke="#cbd8e6"/>
  <text x="91" y="115" text-anchor="middle" font-size="10" font-weight="700" fill="#1e293b">VideoFileReader</text>
  <text x="91" y="126" text-anchor="middle" font-size="9" fill="#475569">MP4 / MKV NVDEC / SW</text>
  <rect x="14" y="138" width="154" height="28" rx="4" fill="#fff" stroke="#cbd8e6"/>
  <text x="91" y="151" text-anchor="middle" font-size="10" font-weight="700" fill="#1e293b">Webcam / Sim</text>
  <text x="91" y="162" text-anchor="middle" font-size="9" fill="#475569">V4L2 /dev/video* or Loop</text>
  <text x="91" y="192" text-anchor="middle" font-size="9.5" font-weight="700" fill="#0f3f7a">GstCudaMemory NV12</text>

  <line x1="180" y1="112" x2="204" y2="112" stroke="#165bbb" stroke-width="2" marker-end="url(#arw)"/>

  <rect x="208" y="14" width="184" height="196" rx="6" fill="#eef6ff" stroke="#0f2942" stroke-width="1.6"/>
  <text x="300" y="34" text-anchor="middle" font-size="12.5" font-weight="700" fill="#0f2942">2. GPU INFERENCE</text>
  <text x="300" y="50" text-anchor="middle" font-size="10.5" fill="#165bbb">crate: aavin-infer</text>
  <rect x="218" y="62" width="164" height="40" rx="4" fill="#0f2942"/>
  <text x="300" y="79" text-anchor="middle" font-size="10" font-weight="700" fill="#fff">CUDA NVRTC Kernels</text>
  <text x="300" y="93" text-anchor="middle" font-size="9" fill="#bfdbfe">NV12->544x544 + 160x120 Gray</text>
  <rect x="218" y="110" width="164" height="40" rx="4" fill="#fff" stroke="#93c5fd"/>
  <text x="300" y="126" text-anchor="middle" font-size="10" font-weight="700" fill="#0f2942">Pass 1: RF-DETR Nano</text>
  <text x="300" y="140" text-anchor="middle" font-size="9" fill="#475569">TensorRT FP16 / CUDA EP</text>
  <rect x="218" y="157" width="164" height="40" rx="4" fill="#fff" stroke="#93c5fd"/>
  <text x="300" y="173" text-anchor="middle" font-size="10" font-weight="700" fill="#0f2942">Pass 2: Crop + TTA</text>
  <text x="300" y="187" text-anchor="middle" font-size="9" fill="#475569">Small-crate refine (even-frame)</text>

  <line x1="394" y1="112" x2="418" y2="112" stroke="#165bbb" stroke-width="2" marker-end="url(#arw)"/>

  <rect x="422" y="14" width="178" height="196" rx="6" fill="#f3f8fe" stroke="#165bbb" stroke-width="1.6"/>
  <text x="511" y="34" text-anchor="middle" font-size="12.5" font-weight="700" fill="#0f2942">3. TRACK &amp; RULES</text>
  <text x="511" y="50" text-anchor="middle" font-size="10.5" fill="#165bbb">crate: aavin-track</text>
  <rect x="432" y="62" width="158" height="40" rx="4" fill="#fff" stroke="#cbd8e6"/>
  <text x="511" y="78" text-anchor="middle" font-size="10" font-weight="700" fill="#1e293b">Segment + 3-Tier Split</text>
  <text x="511" y="92" text-anchor="middle" font-size="9" fill="#475569">Role NMS &amp; valley/gap split</text>
  <rect x="432" y="110" width="158" height="40" rx="4" fill="#fff" stroke="#cbd8e6"/>
  <text x="511" y="126" text-anchor="middle" font-size="10" font-weight="700" fill="#1e293b">Kalman + Hungarian</text>
  <text x="511" y="140" text-anchor="middle" font-size="9" fill="#475569">Optical flow belt state</text>
  <rect x="432" y="157" width="158" height="40" rx="4" fill="#ecfdf5" stroke="#86efac"/>
  <text x="511" y="173" text-anchor="middle" font-size="10" font-weight="700" fill="#14532d">AccuracyRegulator</text>
  <text x="511" y="187" text-anchor="middle" font-size="9" fill="#166534">4.5% ROI, Consensus, Pass Lock</text>

  <line x1="602" y1="82" x2="626" y2="82" stroke="#0f2942" stroke-width="2" marker-end="url(#arw-d)"/>
  <line x1="602" y1="158" x2="626" y2="158" stroke="#165bbb" stroke-width="2" marker-end="url(#arw)"/>

  <rect x="630" y="14" width="174" height="196" rx="6" fill="#fffbeb" stroke="#d97706" stroke-width="1.6"/>
  <text x="717" y="34" text-anchor="middle" font-size="12.5" font-weight="700" fill="#92400e">4. DURABLE STORE</text>
  <text x="717" y="50" text-anchor="middle" font-size="10.5" fill="#b45309">crate: aavin-store</text>
  <rect x="640" y="62" width="154" height="34" rx="4" fill="#fff" stroke="#fde68a"/>
  <text x="717" y="76" text-anchor="middle" font-size="10" font-weight="700" fill="#1e293b">Staging (cap 32)</text>
  <text x="717" y="89" text-anchor="middle" font-size="9" fill="#475569">-> InspectionWriter thread</text>
  <rect x="640" y="103" width="154" height="44" rx="4" fill="#fff" stroke="#fde68a"/>
  <text x="717" y="118" text-anchor="middle" font-size="10" font-weight="700" fill="#1e293b">InspectionOutbox</text>
  <text x="717" y="131" text-anchor="middle" font-size="9" fill="#475569">pending_inspections.db</text>
  <text x="717" y="142" text-anchor="middle" font-size="8.5" fill="#92400e">(cap 128, JPEG blobs)</text>
  <rect x="640" y="154" width="154" height="44" rx="4" fill="#fff" stroke="#fde68a"/>
  <text x="717" y="169" text-anchor="middle" font-size="10" font-weight="700" fill="#1e293b">ProductionDB + CSV</text>
  <text x="717" y="182" text-anchor="middle" font-size="9" fill="#475569">WAL SQLite + AsyncSnapshot</text>
  <text x="717" y="193" text-anchor="middle" font-size="8.5" fill="#475569">+ Shift CSV logs</text>

  <line x1="806" y1="112" x2="830" y2="112" stroke="#165bbb" stroke-width="2" marker-end="url(#arw)"/>

  <rect x="834" y="14" width="142" height="196" rx="6" fill="#0f2942" stroke="#0b1e33" stroke-width="1.6"/>
  <text x="905" y="34" text-anchor="middle" font-size="12.5" font-weight="700" fill="#ffffff">5. SERVING</text>
  <text x="905" y="50" text-anchor="middle" font-size="10.5" fill="#93c5fd">aavin-server</text>
  <rect x="844" y="64" width="122" height="36" rx="4" fill="#1e3a5f" stroke="#3b82f6"/>
  <text x="905" y="80" text-anchor="middle" font-size="10" font-weight="700" fill="#fff">Axum Router</text>
  <text x="905" y="93" text-anchor="middle" font-size="8.8" fill="#cbd5e1">Unix Sock / TCP</text>
  <rect x="844" y="108" width="122" height="36" rx="4" fill="#1e3a5f" stroke="#3b82f6"/>
  <text x="905" y="124" text-anchor="middle" font-size="10" font-weight="700" fill="#fff">4 Hz SSE + MJPEG</text>
  <text x="905" y="137" text-anchor="middle" font-size="8.8" fill="#cbd5e1">HudRenderer + Auth</text>
  <rect x="844" y="152" width="122" height="44" rx="4" fill="#f8fafc"/>
  <text x="905" y="170" text-anchor="middle" font-size="10" font-weight="700" fill="#0f2942">React 19 SPA</text>
  <text x="905" y="185" text-anchor="middle" font-size="9" fill="#475569">/ &amp; /monitor Kiosk</text>
</svg>
"""

TRACK_SVG = """
<svg viewBox="0 0 960 120" width="100%" style="display:block;margin:0 0 2.5mm 0">
  <defs>
    <marker id="ta" markerWidth="8" markerHeight="8" refX="7" refY="4" orient="auto">
      <path d="M0,0 L8,4 L0,8 z" fill="#0f2942"/>
    </marker>
  </defs>
  <rect x="4" y="12" width="212" height="94" rx="5" fill="#fffbeb" stroke="#d97706" stroke-width="1.5"/>
  <text x="110" y="32" text-anchor="middle" font-size="11.5" font-weight="700" fill="#92400e">1. ENTRY / SCANNING</text>
  <text x="110" y="50" text-anchor="middle" font-size="9.8" fill="#334155">Touches 4.5% outer border</text>
  <text x="110" y="65" text-anchor="middle" font-size="9.8" fill="#334155">is_edge_clipped=true, in_roi=false</text>
  <text x="110" y="82" text-anchor="middle" font-size="9.2" fill="#b45309">Flicker before center gate resets</text>
  <text x="110" y="95" text-anchor="middle" font-size="9.2" fill="#b45309">history (no false UNDERFILLED)</text>

  <line x1="220" y1="59" x2="246" y2="59" stroke="#0f2942" stroke-width="1.8" marker-end="url(#ta)"/>

  <rect x="250" y="12" width="222" height="94" rx="5" fill="#f0f6fd" stroke="#165bbb" stroke-width="1.5"/>
  <text x="361" y="32" text-anchor="middle" font-size="11.5" font-weight="700" fill="#0f3f7a">2. ROI &amp; CENTER GATE</text>
  <text x="361" y="50" text-anchor="middle" font-size="9.8" fill="#334155">consecutive_roi_frames &gt;= 6</text>
  <text x="361" y="65" text-anchor="middle" font-size="9.8" fill="#334155">Center within [0.26, 0.68] axis</text>
  <text x="361" y="82" text-anchor="middle" font-size="9.2" fill="#165bbb">RoiConsensusAccumulator</text>
  <text x="361" y="95" text-anchor="middle" font-size="9.2" fill="#165bbb">locks temporal mode &amp; SKU</text>

  <line x1="476" y1="59" x2="502" y2="59" stroke="#0f2942" stroke-width="1.8" marker-end="url(#ta)"/>

  <rect x="506" y="12" width="212" height="94" rx="5" fill="#ecfdf5" stroke="#15803d" stroke-width="1.5"/>
  <text x="612" y="32" text-anchor="middle" font-size="11.5" font-weight="700" fill="#166534">3. PASS LOCKED</text>
  <text x="612" y="50" text-anchor="middle" font-size="9.8" fill="#334155">If exact or &plusmn;1 precision passes,</text>
  <text x="612" y="65" text-anchor="middle" font-size="9.8" fill="#334155">active_is_passed_locked = true</text>
  <text x="612" y="82" text-anchor="middle" font-size="9.2" fill="#15803d">Immune to exit hand occlusion</text>
  <text x="612" y="95" text-anchor="middle" font-size="9.2" fill="#15803d">or glare on departure</text>

  <line x1="722" y1="59" x2="748" y2="59" stroke="#0f2942" stroke-width="1.8" marker-end="url(#ta)"/>

  <rect x="752" y="12" width="204" height="94" rx="5" fill="#f8fafc" stroke="#0f2942" stroke-width="1.5"/>
  <text x="854" y="32" text-anchor="middle" font-size="11.5" font-weight="700" fill="#0f2942">4. GATE EXIT LOG</text>
  <text x="854" y="50" text-anchor="middle" font-size="9.8" fill="#334155">Requires logging_eligible</text>
  <text x="854" y="65" text-anchor="middle" font-size="9.8" fill="#334155">&amp; conf &gt;= 0.70, not yet logged</text>
  <text x="854" y="82" text-anchor="middle" font-size="9.2" fill="#475569">Emits FrozenExit into</text>
  <text x="854" y="95" text-anchor="middle" font-size="9.2" fill="#475569">STAGING_CAPACITY=32 channel</text>
</svg>
"""

DURABILITY_SVG = """
<svg viewBox="0 0 960 128" width="100%" style="display:block;margin:0 0 2.5mm 0">
  <defs>
    <marker id="da" markerWidth="8" markerHeight="8" refX="7" refY="4" orient="auto">
      <path d="M0,0 L8,4 L0,8 z" fill="#0f2942"/>
    </marker>
    <marker id="dar" markerWidth="8" markerHeight="8" refX="7" refY="4" orient="auto">
      <path d="M0,0 L8,4 L0,8 z" fill="#b91c1c"/>
    </marker>
  </defs>
  <rect x="4" y="10" width="154" height="72" rx="5" fill="#f3f8fe" stroke="#165bbb" stroke-width="1.5"/>
  <text x="81" y="30" text-anchor="middle" font-size="11" font-weight="700" fill="#0f2942">VisionPipeline</text>
  <text x="81" y="47" text-anchor="middle" font-size="9.5" fill="#334155">try_send FrozenExit</text>
  <text x="81" y="61" text-anchor="middle" font-size="9.5" fill="#334155">to Staging (cap 32)</text>

  <line x1="160" y1="46" x2="184" y2="46" stroke="#0f2942" stroke-width="1.8" marker-end="url(#da)"/>

  <rect x="188" y="10" width="186" height="72" rx="5" fill="#fffbeb" stroke="#d97706" stroke-width="1.5"/>
  <text x="281" y="30" text-anchor="middle" font-size="11" font-weight="700" fill="#92400e">InspectionWriter</text>
  <text x="281" y="47" text-anchor="middle" font-size="9.5" fill="#334155">TurboJPEG encode + insert</text>
  <text x="281" y="61" text-anchor="middle" font-size="9.5" fill="#334155">into pending_inspections.db</text>

  <line x1="376" y1="46" x2="400" y2="46" stroke="#0f2942" stroke-width="1.8" marker-end="url(#da)"/>

  <rect x="404" y="10" width="176" height="72" rx="5" fill="#fef3c7" stroke="#b45309" stroke-width="1.5"/>
  <text x="492" y="30" text-anchor="middle" font-size="11" font-weight="700" fill="#92400e">InspectionOutbox</text>
  <text x="492" y="47" text-anchor="middle" font-size="9.5" fill="#334155">Cap 128 (Warn 96)</text>
  <text x="492" y="61" text-anchor="middle" font-size="9.5" fill="#334155">Drain batch: 16 / 8 MiB</text>

  <line x1="582" y1="46" x2="606" y2="46" stroke="#0f2942" stroke-width="1.8" marker-end="url(#da)"/>

  <rect x="610" y="10" width="176" height="72" rx="5" fill="#ecfdf5" stroke="#15803d" stroke-width="1.5"/>
  <text x="698" y="30" text-anchor="middle" font-size="11" font-weight="700" fill="#166534">AsyncSnapshot + DB</text>
  <text x="698" y="47" text-anchor="middle" font-size="9.5" fill="#334155">Write JPGs, then 1 WAL tx</text>
  <text x="698" y="61" text-anchor="middle" font-size="9.5" fill="#334155">(crate + totals + alert)</text>

  <line x1="788" y1="46" x2="812" y2="46" stroke="#0f2942" stroke-width="1.8" marker-end="url(#da)"/>

  <rect x="816" y="10" width="140" height="72" rx="5" fill="#f8fafc" stroke="#0f2942" stroke-width="1.5"/>
  <text x="886" y="30" text-anchor="middle" font-size="11" font-weight="700" fill="#0f2942">Ack &amp; CSV</text>
  <text x="886" y="47" text-anchor="middle" font-size="9.5" fill="#334155">Append Shift CSV</text>
  <text x="886" y="61" text-anchor="middle" font-size="9.5" fill="#334155">Delete pending row</text>

  <line x1="492" y1="84" x2="492" y2="100" stroke="#b91c1c" stroke-width="1.4" marker-end="url(#dar)"/>
  <rect x="240" y="102" width="504" height="22" rx="4" fill="#fef2f2" stroke="#fca5a5"/>
  <text x="492" y="117" text-anchor="middle" font-size="9.2" font-weight="700" fill="#991b1b">Corrupt rows -> quarantined_pending (32/batch) | Shutdown timeout -> unresolved_exits | Full (128) -> journal_paused</text>
</svg>
"""


def build() -> None:
    pages: list[str] = []

    # ---------------- Page 1: Cover ----------------
    p1 = (
        '<div class="cover-band"></div>'
        '<div class="cover-hero">'
        f'<div class="brand-row"><img src="{img_uri(LOGO)}" alt="Aavin Logo">'
        '<div><div class="kicker">Aavin Aalumai &middot; Internal Engineering Handover</div>'
        '<div class="brand-sub">Tamil Nadu Co-operative Milk Producers\' Federation Ltd. (AAVIN)</div></div></div>'
        '<h1>Aavin Vision AI<br>Engineering &amp; Maintainer Guide</h1>'
        '<div class="sub">Complete architectural reference, module topology, invariants, security model, '
        'CI/CD &amp; hardware release gates, ML retraining workflow, and production runbooks for sustaining engineers.</div>'
        '<div class="rule"></div>'
        '</div>'
        '<div class="cover-body">'
        '<div class="tiles">'
        '<div class="tile"><div class="n">8 Crates</div><div class="l">Rust 2024 Workspace<br>(aavin-server + libs)</div></div>'
        '<div class="tile"><div class="n">2-Pass</div><div class="l">TensorRT FP16 + CUDA<br>NV12 Zero-Copy</div></div>'
        '<div class="tile"><div class="n">Dual DB</div><div class="l">SQLite WAL + Outbox<br>Journal (Cap 128)</div></div>'
        '<div class="tile"><div class="n">4 Gates</div><div class="l">CI, Security, CodeQL<br>&amp; Self-Hosted GPU</div></div>'
        '</div>'
        '<table class="meta">'
        f'<tr><td>Document ID</td><td>{DOC_REF} &mdash; Engineering &amp; Maintainer Handover Guide</td></tr>'
        '<tr><td>Repository</td><td><code>sanjithdoescode/Aavin_Aalumai_AI_Vision</code> (branch: <code>main</code>)</td></tr>'
        f'<tr><td>Release Baseline</td><td><code>2.1.0-rs</code> (Rust production backend + React 19 / Vite 8 SPA)</td></tr>'
        f'<tr><td>Handover Date</td><td>{DATE} (Revision {REV}; Oct 2026 &ndash; Jan 2027 Internship Handover)</td></tr>'
        '<tr><td>Companion Docs</td><td><code>docs/USER_MANUAL.md</code>, <code>RELEASE.md</code>, <code>SECURITY.md</code>, <code>CONTRIBUTING.md</code></td></tr>'
        '</table>'
        '<div class="warn"><b>Critical Legacy Retirement Note:</b> The legacy Python/Flask/Gunicorn web server '
        '(<code>web_dashboard/app.py</code>, <code>gunicorn.conf.py</code>, portable bundles) was <b>retired and deleted</b> '
        'in commit <code>82c4182</code>. Rust <code>aavin-server</code> is the sole supported serving stack. '
        'Ignore outdated references to <code>web_dashboard/app.py</code> in <code>SYSTEM_MITIGATIONS.md</code>.</div>'
        '<div class="contents">'
        '<div><div class="ct">Architecture &amp; Domain</div>'
        '<p><span>1. System Architecture &amp; Crates</span><span class="pg">p. 2</span></p>'
        '<p><span>2. Repository Layout &amp; Files</span><span class="pg">p. 3</span></p>'
        '<p><span>3. SKUs, Rules &amp; Invariants</span><span class="pg">p. 4</span></p>'
        '<p><span>4. Video &amp; GPU Inference</span><span class="pg">p. 5</span></p></div>'
        '<div><div class="ct">Core Subsystems</div>'
        '<p><span>5. Tracking &amp; Stabilization</span><span class="pg">p. 6</span></p>'
        '<p><span>6. Dual-SQLite Durability &amp; CSV</span><span class="pg">p. 7</span></p>'
        '<p><span>7. HTTP API, Auth &amp; Security</span><span class="pg">p. 8</span></p>'
        '<p><span>8. Frontend SPA Architecture</span><span class="pg">p. 9</span></p></div>'
        '<div><div class="ct">Operations &amp; Handover</div>'
        '<p><span>9. Env Vars &amp; CLI Flags</span><span class="pg">p. 10</span></p>'
        '<p><span>10. Build, CI &amp; Release Gates</span><span class="pg">p. 11</span></p>'
        '<p><span>11. ML Training &amp; ONNX Export</span><span class="pg">p. 12</span></p>'
        '<p><span>12&ndash;13. Runbooks &amp; Triage</span><span class="pg">p. 13&ndash;14</span></p></div>'
        '</div>'
        '</div>'
        f'<div class="cover-foot"><div>Aavin Aalumai AI Vision &middot; Engineering Handover</div>'
        f'<div>{DOC_REF} &middot; Rev {REV} &middot; Page 1 of {TOTAL_PAGES}</div></div>'
    )
    pages.append(page(p1, n=1, first=True))

    # ---------------- Page 2: System Architecture & Crates ----------------
    p2 = (
        '<h2><span class="num">1</span>System Architecture &amp; Rust Workspace Topology</h2>'
        '<p>Aavin Vision AI is a single-camera 5MP real-time edge inspection server built on Ubuntu Linux with NVIDIA CUDA/NVDEC '
        'acceleration (primary target: GeForce RTX 3050 8 GB / RTX 5060 Ti 16 GB). All hot-path video decode, CUDA preprocessing, '
        'TensorRT inference, Kalman/Hungarian tracking, and SQLite persistence run natively inside one Rust binary (<code>aavin-server</code>).</p>'
        + ARCH_SVG +
        '<h3>1.1&nbsp; Rust Workspace Crates (<code>rust_backend/Cargo.toml</code>, Edition 2024)</h3>'
        '<table class="grid dense">'
        '<thead><tr><th style="width:26mm">Crate</th><th style="width:40mm">Key Modules</th><th>Core Responsibilities</th></tr></thead>'
        '<tbody>'
        '<tr><td><b>aavin-core</b></td><td><code>lib.rs</code>, <code>dto.rs</code></td>'
        '<td>Canonical 7-class <code>VARIANTS</code> table, 12L capacity rules (<code>resolve_crate_capacity</code>), <code>py_round</code>, '
        '<code>BgrImage</code>, and wire DTOs (<code>FrameStatus</code>, <code>ProductionStats</code>, <code>CrateRecord</code>, <code>LogsHierarchy</code>).</td></tr>'
        '<tr><td><b>aavin-video</b></td><td><code>rtsp.rs</code>, <code>file.rs</code>, <code>webcam.rs</code>, <code>jpeg.rs</code>, <code>overlay.rs</code>, <code>diagnostics.rs</code></td>'
        '<td>GStreamer <code>rtspsrc</code> + <code>nvh265dec</code>/<code>nvh264dec</code> zero-copy <code>GstCudaMemory</code> capture, 4s watchdog, '
        'file/V4L2/sim readers, TurboJPEG <code>MjpegEncoder</code> &amp; <code>JpegStreamHub</code>, <code>HudRenderer</code>, RTSP URL masking.</td></tr>'
        '<tr><td><b>aavin-infer</b></td><td><code>engine.rs</code>, <code>kernels.rs</code>, <code>refine.rs</code></td>'
        '<td>Dynamic-loaded <code>ort</code> (TensorRT FP16 + CUDA EP), NVRTC CUDA kernels (NV12 &rarr; 544&times;544 NCHW + 160&times;120 gray) '
        'with atomic PTX cache recovery, Pass-2 small-crate crop refinement &amp; batched flip TTA.</td></tr>'
        '<tr><td><b>aavin-track</b></td><td><code>segment.rs</code>, <code>regulator.rs</code>, <code>kalman.rs</code>, <code>hungarian.rs</code>, <code>cv.rs</code></td>'
        '<td>Role-separated NMS, 2% packet-to-crate assignment, 3-tier merged-crate splitter, Kalman + Hungarian tracking, '
        'optical flow belt motion, <code>CrateAccuracyRegulator</code> (4.5% ROI margin, center gate, <code>RoiObservationRing</code>, Pass Lock).</td></tr>'
        '<tr><td><b>aavin-store</b></td><td><code>db.rs</code>, <code>outbox.rs</code>, <code>shift_logs.rs</code>, <code>snapshots.rs</code>, <code>data_lock.rs</code></td>'
        '<td><code>ProductionDB</code> (SQLite WAL + 4-reader pool), <code>InspectionOutbox</code> (<code>pending_inspections.db</code> FIFO + quarantine '
        '+ unresolved exits), <code>AsyncSnapshotWriter</code>, hierarchical shift CSVs + summary cache, <code>DataDirLock</code> flock, <code>ShutdownControl</code>.</td></tr>'
        '<tr><td><b>aavin-server</b></td><td><code>main.rs</code>, <code>config.rs</code>, <code>routes.rs</code>, <code>state.rs</code>, <code>pipeline.rs</code>, <code>auth.rs</code>, <code>telemetry.rs</code>, <code>shutdown.rs</code></td>'
        '<td>Axum HTTP/Unix-socket server, <code>OperatorAuth</code> (token/cookie/CSRF/rate-limit), <code>VisionPipeline</code> &amp; '
        '<code>InspectionWriter</code> threads, 4 Hz SSE publisher, NVML GPU poller, <code>HdrHistogram</code> stage timings &amp; Prometheus <code>/metrics</code>.</td></tr>'
        '<tr><td><b>aavin-bench</b></td><td><code>main.rs</code></td>'
        '<td>Offline replay &amp; strict GPU/NVDEC parity harness (<code>replay</code>, <code>all --strict</code>) validating against <code>rust_backend/fixtures/</code>.</td></tr>'
        '<tr><td><b>phase0-spikes</b></td><td><code>main.rs</code></td>'
        '<td>Historical Phase-0 GStreamer/ORT/CUDA bring-up prototype binary (retained in workspace; non-production).</td></tr>'
        '</tbody></table>'
    )
    pages.append(page(p2, n=2))

    # ---------------- Page 3: Repository Map ----------------
    p3 = (
        '<h2><span class="num">2</span>Repository Map &amp; File Inventory</h2>'
        '<p>The repository combines the production Rust backend, React/TypeScript SPA, Python ML/ops/storage utilities, '
        'reverse-proxy configs, CI/security workflows, and promotional/spec assets.</p>'
        '<div class="cols2">'
        '<div>'
        '<pre class="light" style="font-size:6.8pt;line-height:1.42">'
        'Aavin-RFDETR/\n'
        '├── rust_backend/\n'
        '│   ├── Cargo.toml &amp; Cargo.lock\n'
        '│   ├── .cargo/config.toml    # target-cpu=native!\n'
        '│   ├── fixtures/             # Golden parity JSONs\n'
        '│   └── crates/               # 8 workspace crates\n'
        '├── web_dashboard/\n'
        '│   ├── db.py                 # Python DB/outbox utils\n'
        '│   ├── shift_logs.py         # CSV hierarchy &amp; repair\n'
        '│   ├── frontend/\n'
        '│   │   ├── index.html        # Operator console (/)\n'
        '│   │   ├── monitor.html      # Kiosk view (/monitor)\n'
        '│   │   ├── src/              # React 19 + TS 7\n'
        '│   │   └── dist/             # Gitignored build out\n'
        '│   ├── aavin_production.db   # Live SQLite WAL\n'
        '│   ├── pending_inspections.db# Outbox journal\n'
        '│   ├── .aavin_api_token      # 0600 operator token\n'
        '│   ├── .aavin_data_dir.lock  # Advisory flock\n'
        '│   ├── snapshots/            # crate_*.jpg / thumb_*\n'
        '│   ├── uploads/              # Uploaded test clips\n'
        '│   └── logs/                 # Shift CSV folders\n'
        '├── model/                    # ONNX + trt_cache/\n'
        '├── AAVIN_TRAINED_MODEL_CORE/\n'
        '│   ├── model/                # HF weights (ignored)\n'
        '│   ├── metadata/             # YAML/JSON model spec\n'
        '│   └── minimal_inference_example/\n'
        '└── deploy/                   # nginx &amp; Caddy TLS'
        '</pre>'
        '</div>'
        '<div>'
        '<pre class="light" style="font-size:6.8pt;line-height:1.42">'
        '├── scripts/\n'
        '│   ├── backup_and_cutover.sh # Safe backup/systemd\n'
        '│   ├── db_backup_tool.py     # Online backup/restore\n'
        '│   ├── verify_release_readiness.sh # Gate runner\n'
        '│   ├── shadow_run_rust.sh    # Isolated soak (:5001)\n'
        '│   ├── record_cctv.sh / recorder.py # H.265 MKV\n'
        '│   ├── aavin_inspector.py    # Standalone OpenCV CLI\n'
        '│   ├── conveyor_crate_tracker.py\n'
        '│   ├── cctv_stream.py / gst_worker.py\n'
        '│   ├── train_rfdetr_nano[_v2].py\n'
        '│   ├── evaluate_rfdetr.py / export_rfdetr.py\n'
        '│   └── deploy_aavin_inspector.py\n'
        '├── tests/                    # Python pytest suite\n'
        '├── docs/\n'
        '│   ├── USER_MANUAL.md &amp; images/\n'
        '│   ├── ENGINEERING_MAINTAINER_GUIDE.md\n'
        '│   ├── PRODUCTION_READINESS_AUDIT.md\n'
        '│   ├── PRODUCTION_REMEDIATION_REPORT.md\n'
        '│   ├── REPO_HYGIENE_AND_LEGACY_RETIREMENT.md\n'
        '│   └── cctv_network_spec/    # Spec PDF builder\n'
        '├── aavin_launch_video/       # Remotion launch video\n'
        '├── .github/workflows/        # ci/security/codeql/gpu\n'
        '├── launch_dashboard.sh       # Prod entry script\n'
        '├── install_dependencies.sh   # uv Python 3.11 setup\n'
        '├── system_doctor.sh          # Pre-flight auto-fix\n'
        '└── aavin-vision.service      # Systemd unit'
        '</pre>'
        '</div>'
        '</div>'
        '<h3>2.1&nbsp; Active vs. Retired Components (Avoiding Common Confusion)</h3>'
        '<table class="grid">'
        '<thead><tr><th style="width:45mm">Component</th><th style="width:24mm">Status</th><th>Details</th></tr></thead>'
        '<tbody>'
        '<tr><td><code>rust_backend/</code> + <code>web_dashboard/frontend/</code></td><td><b>Active Production</b></td>'
        '<td>Sole supported web dashboard, inference server, and API runtime (<code>launch_dashboard.sh</code> rejects <code>--python</code> / <code>--dev</code>).</td></tr>'
        '<tr><td><code>web_dashboard/db.py</code> &amp; <code>shift_logs.py</code></td><td><b>Active Utilities</b></td>'
        '<td>Maintained for Python regression tests, parity checks, and offline log/backup tooling.</td></tr>'
        '<tr><td><code>scripts/aavin_inspector.py</code></td><td><b>Active Standalone</b></td>'
        '<td>Used by <code>launch_webcam_test.{sh,bat,ps1}</code> for desktop OpenCV/ONNX/PyTorch checks.</td></tr>'
        '<tr><td><code>web_dashboard/app.py</code>, <code>Aavin_Vision_Portable/</code></td><td><b>Retired / Removed</b></td>'
        '<td>Deleted in commit <code>82c4182</code>. Only historical docs like <code>SYSTEM_MITIGATIONS.md</code> still mention <code>app.py</code>.</td></tr>'
        '</tbody></table>'
    )
    pages.append(page(p3, n=3))

    # ---------------- Page 4: Domain Model & Invariants ----------------
    p4 = (
        '<h2><span class="num">3</span>Domain Model, SKU Rules &amp; Operational Invariants</h2>'
        '<h3>3.1&nbsp; 7-Class Model Mapping (<code>aavin-core/src/lib.rs</code> &amp; <code>class_labels.yaml</code>)</h3>'
        '<table class="grid dense">'
        '<thead><tr><th style="width:12mm">ID</th><th>Model Label</th><th>Canonical ID</th><th>Commercial Name</th>'
        '<th style="width:16mm">Vol (L)</th><th style="width:16mm">MRP</th><th style="width:22mm">12 L Target</th></tr></thead>'
        '<tbody>'
        '<tr><td><code>0</code></td><td><code>Blue_Crater</code></td><td><code>blue_crater</code></td><td>Blue Crate (Outer)</td><td>&mdash;</td><td>&mdash;</td><td>Container</td></tr>'
        '<tr><td><code>1</code></td><td><code>Orange_Crater</code></td><td><code>orange_crater</code></td><td>Orange Crate (Outer)</td><td>&mdash;</td><td>&mdash;</td><td>Container</td></tr>'
        '<tr><td><code>2</code></td><td><code>Purple_Packet</code></td><td><code>blue_500</code></td><td>Aavin Delite 500ml</td><td>0.5</td><td>&#8377;22</td><td><b>24</b> pkts</td></tr>'
        '<tr><td><code>3</code></td><td><code>Purple_Packet_200</code></td><td><code>blue_200</code></td><td>Aavin Delite 200ml</td><td>0.2</td><td>&#8377;10</td><td><b>60</b> pkts</td></tr>'
        '<tr><td><code>4</code></td><td><code>Red_Packet</code></td><td><code>red_1000</code></td><td>Aavin TeaMate 1000ml</td><td>1.0</td><td>&#8377;68</td><td><b>12</b> pkts</td></tr>'
        '<tr><td><code>5</code></td><td><code>Red_Packet_500</code></td><td><code>red_500</code></td><td>Aavin TeaMate 500ml</td><td>0.5</td><td>&#8377;34</td><td><b>24</b> pkts</td></tr>'
        '<tr><td><code>6</code></td><td><code>Yellow_Packet</code></td><td><code>gold_500</code></td><td>Aavin Gold 500ml</td><td>0.5</td><td>&#8377;28</td><td><b>24</b> pkts</td></tr>'
        '</tbody></table>'
        '<h3>3.2&nbsp; Capacity Resolution Matrix (<code>resolve_crate_capacity</code>)</h3>'
        '<p>Implemented identically in <code>aavin-core/src/lib.rs</code> and <code>scripts/aavin_inspector.py</code> '
        '(verified by <code>golden_capacity</code> and <code>tests/test_c01_c02_capacity_parity.py</code>):</p>'
        '<table class="grid dense">'
        '<thead><tr><th style="width:42mm">Condition</th><th style="width:26mm">Resolved Count</th><th style="width:22mm">Compensated</th><th>Verdict &amp; Note</th></tr></thead>'
        '<tbody>'
        '<tr><td><code>canon == "blue_200"</code> &amp; <code>raw &gt; 0</code></td><td><code>60</code></td><td><code>raw != 60</code></td>'
        '<td>Layer-stack auto-resolution: <i>"Layer Stack: &lt;raw&gt; visible -&gt; 60 Packets (Full Crate)"</i></td></tr>'
        '<tr><td><code>raw_count == expected</code></td><td><code>raw_count</code></td><td><code>false</code></td>'
        '<td><i>"Exact &lt;expected&gt; Packets (Direct Optical)"</i> &rarr; <code>PASSED</code></td></tr>'
        '<tr><td><code>error_correction &amp;&amp; !strict_mode</code> &amp; <code>|raw - expected| == 1</code></td><td><code>expected</code></td><td><code>true</code></td>'
        '<td><i>"&plusmn;1 Precision Pass: &lt;raw&gt; optical -&gt; &lt;expected&gt; Packets"</i> (locked off if <code>AAVIN_STRICT_COUNTING=1</code>)</td></tr>'
        '<tr><td><code>raw_count &gt; expected</code></td><td><code>raw_count</code></td><td><code>false</code></td>'
        '<td><i>"Overfilled (+N extra pkts)"</i></td></tr>'
        '<tr><td><code>raw_count &lt; expected</code> (or mixed SKU)</td><td><code>raw_count</code></td><td><code>false</code></td>'
        '<td><i>"Underfilled (-N missing pkts)"</i> or <code>MIXED</code> mismatch</td></tr>'
        '</tbody></table>'
        '<h3>3.3&nbsp; Four Non-Negotiable Operational Invariants</h3>'
        '<div class="cols2">'
        '<div>'
        '<div class="warn"><b>1. Deterministic Crate Capacities:</b> Never modify <code>200ml&rarr;60</code>, <code>500ml&rarr;24</code>, '
        'or <code>1000ml&rarr;12</code> without updating <code>aavin-core</code>, <code>aavin_inspector.py</code>, '
        '<code>class_labels.yaml</code>, frontend <code>variants.ts</code>, and golden fixtures together.</div>'
        '<div class="warn" style="margin-bottom:0"><b>2. Production Replay Isolation:</b> File replays (<code>file:...</code>) '
        'and simulation (<code>-1</code>/<code>sim</code>) set <code>logging_eligible=false</code> and must never alter production totals. '
        '<code>ServerConfig</code> ignores <code>AAVIN_ALLOW_REPLAY_PERSISTENCE=1</code> unless <code>is_isolated_data_dir()</code> is true.</div>'
        '</div>'
        '<div>'
        '<div class="note"><b>3. Single-Owner Data Lock (<code>DataDirLock</code>):</b> Both Rust (<code>aavin-store/src/data_lock.rs</code>) '
        'and Python (<code>db_backup_tool.py</code>) take an exclusive non-blocking <code>flock</code> on <code>&lt;data_dir&gt;/.aavin_data_dir.lock</code>. '
        'Never run two backends or offline DB tools concurrently on <code>web_dashboard/</code>.</div>'
        '<div class="note" style="margin-bottom:0"><b>4. RTSP Credential Safety:</b> Never expose raw RTSP URLs/passwords in logs, '
        '<code>/healthz</code>, <code>/api/v1/diagnostics</code>, <code>/api/cameras</code>, or metrics. Always sanitize with <code>aavin_video::mask_rtsp_url()</code>.</div>'
        '</div>'
        '</div>'
    )
    pages.append(page(p4, n=4))

    # ---------------- Page 5: Video Ingest & GPU Inference ----------------
    p5 = (
        '<h2><span class="num">4</span>Video Ingest &amp; Zero-Copy GPU Inference (<code>aavin-video</code>, <code>aavin-infer</code>)</h2>'
        '<h3>4.1&nbsp; GStreamer Capture &amp; Hardware Decode (<code>aavin-video</code>)</h3>'
        '<ul>'
        '<li><b><code>GstRTSPReader</code> (<code>rtsp.rs</code>):</b> Connects via <code>rtspsrc</code> (TCP + SHA-256 Digest auth) &rarr; '
        '<code>rtph265depay</code>/<code>rtph264depay</code> &rarr; <code>h265parse</code>/<code>h264parse</code> &rarr; '
        '<code>nvh265dec</code>/<code>nvh264dec</code> yielding <code>memory:GstCudaMemory</code> (NV12) directly in GPU VRAM. '
        'Includes a <b>4s frame-age watchdog</b>, <b>1.5s reconnect</b>, 100-line diagnostic ring buffer, and automatic H.265/H.264 fallback (<code>select_rtsp_decoder</code>).</li>'
        '<li><b><code>VideoFileReader</code> (<code>file.rs</code>):</b> Decodes uploaded/test MP4/MKV clips via NVDEC or software decode; scales frames above '
        '<code>MAX_WORK_WIDTH &times; MAX_WORK_HEIGHT</code> via <code>compute_work_dimensions()</code>.</li>'
        '<li><b><code>MjpegEncoder</code> &amp; <code>HudRenderer</code> (<code>jpeg.rs</code>, <code>overlay.rs</code>):</b> Encodes annotated frames via TurboJPEG '
        '(default quality <code>82</code>) and renders the HUD banner using cached <code>ab_glyph</code> DejaVu Sans glyphs (<code>MAX_GLYPH_CACHE_ENTRIES=2048</code>).</li>'
        '</ul>'
        '<h3>4.2&nbsp; CUDA NVRTC Preprocessing Kernels (<code>aavin-infer/src/kernels.rs</code>)</h3>'
        '<div class="cols2">'
        '<div class="card"><h4>Zero-Copy Single-Stream Execution</h4>'
        '<p style="margin-bottom:0">On a single CUDA stream, <code>predict_nv12_device()</code> converts GPU NV12 (studio-range BT.601 matching OpenCV, '
        'or <code>full_range</code>/<code>bt709</code>) directly into ImageNet-normalized <code>[1, 3, 544, 544]</code> FP32 NCHW tensors while optionally '
        'piggybacking DtoH readback of <code>160&times;120</code> motion gray (<code>host_gray_160</code>) and working-res BGR (<code>host_bgr_out</code>) onto Pass-1 sync.</p></div>'
        '<div class="card"><h4>PTX Cache Self-Healing</h4>'
        '<p style="margin-bottom:0">Kernels are compiled via NVRTC and cached as PTX on disk. If a cached PTX file is truncated or invalid for the active GPU, '
        '<code>aavin-infer</code> atomically recompiles and replaces the cache without crashing startup (verified by hardware test <code>m5_invalid_cached_ptx_recovers...</code>).</p></div>'
        '</div>'
        '<h3>4.3&nbsp; Two-Pass RF-DETR Engine, TTA &amp; Recovery (<code>engine.rs</code>, <code>refine.rs</code>)</h3>'
        '<table class="grid">'
        '<thead><tr><th style="width:36mm">Stage</th><th>Mechanism &amp; Behavior</th></tr></thead>'
        '<tbody>'
        '<tr><td><b>Pass 1 (Full Frame)</b></td><td>ORT session (<code>TensorRtFp16</code> with engine cache in <code>model/trt_cache/</code>, or <code>Cuda</code> EP fallback). '
        'Consumes <code>input.1 [1,3,544,544]</code>; emits <code>dets [1,300,4]</code> and <code>labels [1,300,8]</code>.</td></tr>'
        '<tr><td><b>Pass 2 (Crop Refine)</b></td><td><code>refine_small_crates_*</code> selects non-locked crates in ROI (<code>max_crops=1</code>) and runs zoomed 544&times;544 inference '
        'with optional even-frame horizontal-flip TTA (<code>should_allow_tta</code>).</td></tr>'
        '<tr><td><b>Batched Dynamic TTA</b></td><td>When <code>model/dyn_test/rfdetr-nano-544-dyn.onnx</code> exists and <code>AAVIN_BATCHED_TTA</code> is active, '
        'Pass-2 normal + flipped crops execute in one <code>batch=2</code> inference call.</td></tr>'
        '<tr><td><b>Failure Recovery</b></td><td><code>InferenceRecoveryTracker</code> counts consecutive inference failures, attempts bounded session re-init, '
        'and sets <code>fatal_inference_exit</code> + triggers graceful shutdown if exhausted so <code>systemd</code> restarts clean.</td></tr>'
        '</tbody></table>'
    )
    pages.append(page(p5, n=5))

    # ---------------- Page 6: Tracking, Segmentation & Regulator ----------------
    p6 = (
        '<h2><span class="num">5</span>Segmentation, Tracking &amp; Accuracy Regulation (<code>aavin-track</code>)</h2>'
        '<p>Raw object detections from RF-DETR are converted into stable, duplicate-free crate events by a four-stage tracking and validation pipeline.</p>'
        + TRACK_SVG +
        '<h3>5.1&nbsp; Adjacent Crate Separation &amp; Packet Assignment (<code>segment.rs</code>)</h3>'
        '<ul>'
        '<li><b>Role-Separated NMS:</b> Outer crate boxes (<code>iou_thr = 0.55</code>) and inner packet boxes (<code>iou_thr = 0.45</code>) are suppressed independently so containers never suppress packets. Oversized packet boxes (<code>is_crate_sized_packet_box</code>: &gt;32% crate area or &gt;62%w &amp;&amp; &gt;50%h) are filtered out.</li>'
        '<li><b>Exclusive Assignment:</b> Each packet center is assigned strictly to the closest enclosing crate within a tightened <b>2% outward margin</b>. Unassigned packets (&ge; 3) cluster via <code>cluster_packets()</code>.</li>'
        '<li><b>3-Tier Oversized / Merged Crate Splitter:</b> Triggered when a crate exceeds <code>1.42&times;</code> learned median reference span (over 30 clean samples, &ge; 8 packets) or aspect/packet thresholds. Splits recursively (up to depth 2) along the travel axis using: '
        '<b>(1)</b> Kalman predicted centers, <b>(2)</b> 1D grayscale valley + perpendicular edge gradient profile, or <b>(3)</b> largest packet-center gap.</li>'
        '</ul>'
        '<h3>5.2&nbsp; Kalman, Hungarian &amp; <code>CrateAccuracyRegulator</code> (<code>kalman.rs</code>, <code>hungarian.rs</code>, <code>regulator.rs</code>)</h3>'
        '<div class="cols2">'
        '<div class="card"><h4>Anti-Premature Entry &amp; Flicker Gates</h4>'
        '<ul style="margin-bottom:0">'
        '<li><b>4.5% Border Clearance:</b> Crates touching the outer 4.5% border are marked <code>is_edge_clipped=true</code>, held in <code>SCANNING</code>, and never evaluated for underfill.</li>'
        '<li><b>Entry-Edge Flicker Reset:</b> If <code>in_roi</code> drops before <code>entered_center_gate</code> becomes true, <code>frames_in_roi</code> and <code>roi_history</code> reset cleanly.</li>'
        '<li><b>Stabilization Thresholds:</b> Requires <code>consecutive_roi_frames &ge; 6</code> and center within <code>[0.26, 0.68]</code> along travel axis; auto-log checks <code>regulation_confidence &ge; 0.70</code>.</li>'
        '</ul></div>'
        '<div class="card"><h4>Consensus Ring &amp; Pass Lock</h4>'
        '<ul style="margin-bottom:0">'
        '<li><b><code>RoiObservationRing</code>:</b> Tracks every mutation via monotonic <code>(buffer_id, edit_gen)</code> so <code>RoiConsensusAccumulator</code> never serves stale cached modes after same-length in-place edits.</li>'
        '<li><b><code>Pass Locked</code> Latch:</b> Once a crate meets target inside the gate (with <code>&plusmn;1</code> enabled), <code>is_passed_locked=true</code> protects it against transient exit occlusion.</li>'
        '<li><b>Motion Detection (<code>cv.rs</code>):</b> 160&times;120 optical flow detects belt stoppage (<code>MOVING</code> vs <code>STOPPED</code>) to prevent duplicate counts on halt.</li>'
        '</ul></div>'
        '</div>'
    )
    pages.append(page(p6, n=6))

    # ---------------- Page 7: Storage & Durability ----------------
    p7 = (
        '<h2><span class="num">6</span>Dual-SQLite Durability, Outbox Journal &amp; Shift CSVs (<code>aavin-store</code>)</h2>'
        '<p>Vision threads never block on SQLite disk syncs. Crate exits flow through a bounded staging channel into an independent outbox journal before transactional commit to the production database and shift CSV hierarchy.</p>'
        + DURABILITY_SVG +
        '<h3>6.1&nbsp; SQLite Database Schemas (<code>db.rs</code> &amp; <code>outbox.rs</code>)</h3>'
        '<table class="grid dense">'
        '<thead><tr><th style="width:36mm">Database / Table</th><th>Schema Columns &amp; Constraints</th></tr></thead>'
        '<tbody>'
        '<tr><td class="grp" colspan="2">aavin_production.db (ProductionDB &mdash; PRAGMA journal_mode=WAL; synchronous=FULL; 4-Reader Pool)</td></tr>'
        '<tr><td><code>shifts</code></td><td><code>id</code> (PK), <code>started_at</code>, <code>is_active</code>, <code>total_crates</code>, <code>passed_crates</code>, <code>defect_crates</code>, <code>total_packets</code>, <code>total_liters</code>, <code>total_value_rs</code>, <code>crate_variant_counts</code> (JSON), <code>variant_counts</code> (JSON)</td></tr>'
        '<tr><td><code>crates</code></td><td><code>id</code> (PK), <code>shift_id</code>, <code>crate_id</code> (unique via trigger <code>trg_crates_unique_new_id</code>), <code>created_at</code>, <code>timestamp_str</code>, <code>dominant_id</code>, <code>dominant_name</code>, <code>raw_optical_packets</code>, <code>verified_packets</code>, <code>expected_packets</code>, <code>total_liters</code>, <code>total_value_rs</code>, <code>is_compensated</code>, <code>overlap_note</code>, <code>verdict</code>, <code>verdict_level</code>, <code>breakdown_json</code>, <code>snapshot_url</code>, <code>thumbnail_url</code></td></tr>'
        '<tr><td><code>alerts</code></td><td><code>id</code> (PK), <code>shift_id</code>, <code>created_at</code>, <code>timestamp_str</code>, <code>message</code>, <code>level</code>, <code>crate_id</code></td></tr>'
        '<tr><td><code>booth_state</code> &amp; <code>app_settings</code></td><td>Singleton booth metadata (<code>id=1</code>) and persisted settings (<code>confidence_threshold</code>, <code>auto_log_enabled</code>, <code>error_correction_enabled</code>, <code>strict_counting</code>)</td></tr>'
        '<tr><td class="grp" colspan="2">pending_inspections.db (InspectionOutbox &mdash; Separate Writer Lock, Coupled Pair with ProductionDB)</td></tr>'
        '<tr><td><code>pending</code></td><td><code>id</code> (PK), <code>crate_id</code> (UNIQUE), <code>shift_id</code>, <code>observed</code>, <code>record</code> (JSON), <code>width</code>, <code>height</code>, <code>bgr</code>, <code>snap_jpeg</code>, <code>thumb_jpeg</code></td></tr>'
        '<tr><td><code>quarantined_pending</code></td><td>Same columns + <code>reason</code>, <code>quarantined_at</code>, <code>resolved_at</code>, <code>resolution</code> (protects outbox against corrupt JSON/JPEG head-of-line blocking)</td></tr>'
        '<tr><td><code>unresolved_exits</code></td><td><code>id</code>, <code>crate_id</code>, <code>shift_id</code>, <code>observed</code>, <code>reason</code>, <code>created_at</code>, <code>resolved_at</code> (written if shutdown stop budget runs out before admission)</td></tr>'
        '</tbody></table>'
        '<div class="cols2">'
        '<div class="card"><h4>Shift Classification (<code>shift_logs.rs</code>)</h4>'
        '<p style="margin-bottom:1mm">CSV path: <code>logs/YYYY-MM/Week-WW/YYYY-MM-DD/&lt;Shift&gt;/</code></p>'
        '<ul style="margin-bottom:0">'
        '<li><code>Morning_Shift</code> (09:00&ndash;14:00) &amp; <code>Evening_Shift</code> (14:00&ndash;21:00)</li>'
        '<li><code>Night_Shift</code> (21:00&ndash;06:00; 00:00&ndash;05:59 attributes to previous day)</li>'
        '<li><code>Off_Shift</code> (06:00&ndash;09:00). Cached by <code>(path, mtime, size)</code> in <code>CSV_SUMMARY_CACHE</code>.</li>'
        '</ul></div>'
        '<div class="card"><h4>Graceful Shutdown (<code>shutdown.rs</code>)</h4>'
        '<p style="margin-bottom:0">Uses a single monotonic <code>DEFAULT_STOP_BUDGET = 8s</code> (leaving &ge;2s before systemd\'s 10s SIGKILL): '
        'drains HTTP (max 2s) &rarr; stops GPU poller &rarr; joins <code>VisionPipeline</code> &rarr; flushes 32-slot staging channel &rarr; '
        'joins <code>AsyncSnapshotWriter</code> &amp; <code>AlertWriter</code> &rarr; unlinks Unix socket. <code>ShutdownControl</code> caps SQLite busy waits near deadline.</p></div>'
        '</div>'
    )
    pages.append(page(p7, n=7))

    # ---------------- Page 8: HTTP API & Security ----------------
    p8 = (
        '<h2><span class="num">7</span>HTTP API Surface, Streaming &amp; Security Model (<code>aavin-server</code>)</h2>'
        '<table class="grid dense">'
        '<thead><tr><th style="width:48mm">Endpoint</th><th style="width:14mm">Method</th><th style="width:28mm">Auth Tier</th><th>Behavior &amp; Notes</th></tr></thead>'
        '<tbody>'
        '<tr><td><code>/</code>, <code>/monitor</code>, <code>/assets/{*path}</code></td><td>GET</td><td><span class="pill p-pub">Public</span></td><td>Serves Vite SPA entry HTML and static assets with security headers &amp; CSP.</td></tr>'
        '<tr><td><code>/livez</code>, <code>/readyz</code>, <code>/healthz</code></td><td>GET</td><td><span class="pill p-pub">Public</span></td><td><code>/livez</code> exposes <code>boot_id</code>; <code>/healthz</code> exposes FPS, <code>pending_inspections</code>, <code>persistence_ok</code>, <code>stage_timings_ms</code> (redacts raw quarantine details).</td></tr>'
        '<tr><td><code>/api/auth/status</code>, <code>login</code>, <code>logout</code></td><td>GET/POST</td><td><span class="pill p-pub">CSRF+RL</span></td><td>Constant-time token verify &rarr; HMAC-SHA256 <code>aavin_session</code> cookie (10-year TTL); 10 failures/60s rate limit per <code>LoginPeer</code>.</td></tr>'
        '<tr><td><code>/api/stats</code>, <code>/api/crates</code>, <code>/api/alerts</code></td><td>GET</td><td><span class="pill p-ksk">Kiosk Read</span></td><td>Shift totals, recent 50 crates, recent 40 alerts. Controlled by <code>AAVIN_KIOSK_PUBLIC_READS</code>.</td></tr>'
        '<tr><td><code>/api/v1/stream</code>, <code>/video_feed</code>, <code>/snapshots/*</code></td><td>GET</td><td><span class="pill p-ksk">Kiosk Read</span></td><td>4 Hz SSE (<code>tick</code>, <code>crate</code>, <code>alert</code>, <code>reset</code>), MJPEG stream (15s idle timeout), and JPEG snapshots.</td></tr>'
        '<tr><td><code>/api/cameras</code>, <code>/api/v1/diagnostics</code></td><td>GET</td><td><span class="pill p-opr">Operator</span></td><td>Enumerates V4L2/CCTV/uploads; returns GStreamer caps, 100-line log ring, VRAM, stage timings.</td></tr>'
        '<tr><td><code>/api/logs/{hierarchy,records,export}</code>, <code>/api/export_csv</code></td><td>GET</td><td><span class="pill p-opr">Operator</span></td><td>Shift folder tree, up to 500 records/folder, and streaming CSV exports (max 4 concurrent).</td></tr>'
        '<tr><td><code>/api/outbox/quarantine</code>, <code>/metrics</code></td><td>GET</td><td><span class="pill p-opr">Operator</span></td><td>Lists quarantined outbox items; exports Prometheus metrics (<code>HdrHistogram</code> inference latency buckets).</td></tr>'
        '<tr><td><code>/api/settings</code>, <code>/api/trigger_crate</code>, <code>/api/reset_shift</code></td><td>POST</td><td><span class="pill p-wrt">Write+CSRF</span></td><td>Updates settings/source, manually inspects gated crate, or resets shift (blocked if <code>pending_inspections &gt; 0</code>).</td></tr>'
        '<tr><td><code>/api/upload_video</code>, <code>.../quarantine/{id}/resolve</code>, <code>.../unresolved/{id}/resolve</code></td><td>POST</td><td><span class="pill p-wrt">Write+CSRF</span></td><td>Uploads clip (&le; 512 MiB, disk-guarded) and activates; resolves quarantined or shutdown-unresolved crate rows.</td></tr>'
        '</tbody></table>'
        '<h3>7.1&nbsp; Authentication, Kiosk Policy &amp; CSRF Enforcement (<code>auth.rs</code>, <code>routes.rs</code>)</h3>'
        '<div class="cols2">'
        '<div class="card"><h4>Token &amp; Cookie Transport</h4>'
        '<ul style="margin-bottom:0">'
        '<li><b>Token Source:</b> <code>AAVIN_API_TOKEN</code> env var, or auto-generated 64-hex secret in <code>&lt;data_dir&gt;/.aavin_api_token</code> (mode <code>0600</code>, symlink rejected).</li>'
        '<li><b>Accepted Credentials:</b> <code>Authorization: Bearer &lt;tok&gt;</code>, <code>X-Aavin-Token: &lt;tok&gt;</code>, or signed <code>aavin_session</code> cookie (10-year TTL, <code>HttpOnly; SameSite=Strict</code>; add <code>Secure</code> via <code>AAVIN_COOKIE_SECURE=1</code>). Frontend persists <code>aavin_operator_token</code> in <code>localStorage</code> for reload auto-login until explicit Lock or 401.</li>'
        '</ul></div>'
        '<div class="card"><h4>Kiosk Defaults &amp; CSRF</h4>'
        '<ul style="margin-bottom:0">'
        '<li><b><code>AAVIN_KIOSK_PUBLIC_READS</code>:</b> Defaults to <code>0</code> (auth required) on Unix sockets &amp; non-loopback binds; defaults to <code>1</code> only on loopback TCP (<code>127.0.0.1</code>/<code>::1</code>/<code>localhost</code>).</li>'
        '<li><b>CSRF:</b> Cookie writes verify <code>Sec-Fetch-Site</code> and <code>Origin</code>/<code>Referer</code> against <code>Host</code> and <code>AAVIN_CORS_ORIGINS</code>. Reverse proxies <b>must</b> preserve <code>Host</code>.</li>'
        '</ul></div>'
        '</div>'
        '<div class="note"><b>HTTP Security Headers (<code>security_headers_middleware</code>):</b> Emits <code>X-Content-Type-Options: nosniff</code>, '
        '<code>X-Frame-Options: SAMEORIGIN</code>, <code>Referrer-Policy: strict-origin-when-cross-origin</code>, '
        '<code>Permissions-Policy: camera=(), microphone=(), geolocation=()</code>, and strict <code>Content-Security-Policy</code> on every response.</div>'
    )
    pages.append(page(p8, n=8))

    # ---------------- Page 9: Frontend Architecture ----------------
    p9 = (
        '<h2><span class="num">8</span>Frontend SPA Architecture (<code>web_dashboard/frontend/</code>)</h2>'
        '<p>Built with <b>React 19</b>, <b>TypeScript 7</b>, <b>Vite 8</b>, and <b>Tailwind CSS v4</b>. Vite outputs a dual-entry production bundle '
        'to <code>web_dashboard/frontend/dist/</code> (auto-rebuilt by <code>launch_dashboard.sh</code> whenever source inputs are newer than HTML entries).</p>'
        '<div class="cols2">'
        '<div class="card"><h4>Entry Points &amp; Views</h4>'
        '<ul style="margin-bottom:0">'
        '<li><b><code>index.html</code> &rarr; <code>src/main.tsx</code> &rarr; <code>App.tsx</code>:</b> Operator Console with 5 routes: '
        '<code>/</code> (<code>LiveOperations</code>), <code>/quality</code> (<code>QualityControl</code>), <code>/audit</code> (<code>AuditLog</code>), '
        '<code>/analytics</code> (<code>AnalyticsView</code>), <code>/settings</code> (<code>SettingsView</code>).</li>'
        '<li><b><code>monitor.html</code> &rarr; <code>src/monitor.tsx</code> &rarr; <code>kiosk/KioskApp.tsx</code>:</b> High-contrast Overhead Kiosk display with fullscreen toggle.</li>'
        '<li><b>Code Splitting:</b> Secondary views and <code>NotificationStack</code> / <code>DashboardConfirmDialog</code> load via <code>React.lazy</code> to keep initial JS fast.</li>'
        '</ul></div>'
        '<div class="card"><h4>Telemetry, Video &amp; Auto-Reload Hooks</h4>'
        '<ul style="margin-bottom:0">'
        '<li><b><code>useSSE.ts</code> (<code>createStatsStore</code>):</b> External store powered by <code>useSyncExternalStore</code> + <code>shallowEqual</code> stabilization so 4 Hz SSE ticks only re-render components whose selected slice changed.</li>'
        '<li><b><code>useCameraFeed.ts</code>:</b> Guards MJPEG <code>&lt;img&gt;</code> streams against initial hangs (5s deadline), network drops, telemetry stalls, and tab visibility changes.</li>'
        '<li><b><code>useKioskAutoReload.ts</code>:</b> Polls <code>/livez</code>; detects <code>boot_id</code> / build-ID changes and safely reloads <code>/monitor</code> only once assets pass MIME &amp; HTTP checks.</li>'
        '</ul></div>'
        '</div>'
        '<h3>8.1&nbsp; Frontend Test Suite (<code>web_dashboard/frontend/src/__tests__/</code> &mdash; Vitest)</h3>'
        '<table class="grid">'
        '<thead><tr><th style="width:52mm">Test File</th><th>What It Verifies</th></tr></thead>'
        '<tbody>'
        '<tr><td><code>statsStore.memoization.test.tsx</code> &amp; <code>profiler.bench.test.tsx</code></td><td>Zero wasted re-renders on unchanged 4 Hz SSE ticks and render budget under load.</td></tr>'
        '<tr><td><code>authSessionSafety.test.tsx</code></td><td>Session generation checks, <code>localStorage</code> auto-reauth, 401 token clear, logout handling.</td></tr>'
        '<tr><td><code>streamRecovery.test.tsx</code> &amp; <code>kioskAutoReload.test.tsx</code></td><td>SSE/MJPEG stall recovery and <code>/livez</code> <code>boot_id</code> reload gating.</td></tr>'
        '<tr><td><code>auditLog.test.tsx</code>, <code>deferredOverlays.test.tsx</code>, <code>animatedCounter.test.tsx</code></td><td>Folder navigation, truncated-shift warning, Indian grouping formatter, lazy modals.</td></tr>'
        '<tr><td><code>bundle.test.mjs</code></td><td>Verifies built <code>dist/</code> bundle structure, asset integrity, and deterministic Vite build ID.</td></tr>'
        '</tbody></table>'
        '<div class="note"><b>Frontend-Backend Contract Sync:</b> Always rebuild <code>web_dashboard/frontend/dist/</code> and <code>aavin-server</code> together. '
        'For example, the manual <i>Inspect crate</i> button depends on <code>FrameStatus.inspection_ready</code> emitted by <code>aavin-server</code>.</div>'
    )
    pages.append(page(p9, n=9))

    # ---------------- Page 10: Configuration Reference ----------------
    p10 = (
        '<h2><span class="num">9</span>Configuration Reference (Environment Variables &amp; CLI)</h2>'
        '<p><code>launch_dashboard.sh</code> sources <code>/etc/aavin-vision/aavin-vision.env</code> (or <code>$AAVIN_ENV_FILE</code>, falling back to <code>.env</code>) '
        'before exporting library paths and executing <code>aavin-server</code>. See <code>.env.example</code> for a production template.</p>'
        '<table class="grid dense">'
        '<thead><tr><th style="width:52mm">Environment Variable</th><th style="width:36mm">Default</th><th>Purpose / Constraints</th></tr></thead>'
        '<tbody>'
        '<tr><td class="grp" colspan="3">Paths, Models &amp; Hardware</td></tr>'
        '<tr><td><code>AAVIN_PROJECT_ROOT</code></td><td>Auto-detected</td><td>Repository root path.</td></tr>'
        '<tr><td><code>AAVIN_DATA_DIR</code></td><td><code>&lt;root&gt;/web_dashboard</code></td><td>Directory holding DBs, snapshots, uploads, logs, <code>.aavin_api_token</code>, lockfile.</td></tr>'
        '<tr><td><code>AAVIN_FRONTEND_DIST</code></td><td><code>web_dashboard/frontend/dist</code></td><td>Built Vite frontend directory served by Axum.</td></tr>'
        '<tr><td><code>AAVIN_MODEL_PATH</code> / <code>AAVIN_TRT_CACHE</code></td><td><code>model/rfdetr-nano-544.onnx</code> / <code>model/trt_cache</code></td><td>Primary ONNX weights path and TensorRT engine cache directory.</td></tr>'
        '<tr><td><code>AAVIN_ORT_LIB</code></td><td><code>.venv_linux/.../libonnxruntime.so.1.31.0</code></td><td>Dynamic-loaded ONNX Runtime shared library.</td></tr>'
        '<tr><td><code>AAVIN_BATCHED_TTA</code></td><td>Auto (<code>1</code> if dyn ONNX exists)</td><td>Set <code>0</code> / <code>--no-batched-tta</code> to force sequential <code>batch=1</code> Pass-2 TTA.</td></tr>'
        '<tr><td class="grp" colspan="3">Networking, Camera &amp; Auth</td></tr>'
        '<tr><td><code>AAVIN_HOST</code> / <code>AAVIN_PORT</code></td><td><code>127.0.0.1</code> / <code>5000</code></td><td>TCP bind host/port when <code>AAVIN_USE_SOCKET=0</code> (CLI: <code>--host</code>, <code>--port</code>).</td></tr>'
        '<tr><td><code>AAVIN_USE_SOCKET</code> / <code>AAVIN_SOCKET_PATH</code></td><td><code>0</code> / <code>/run/aavin-vision/gunicorn.sock</code></td><td>Unix socket mode (<code>0660</code>) used with systemd + Nginx/Caddy (CLI: <code>--socket [path]</code>).</td></tr>'
        '<tr><td><code>AAVIN_CAMERA_SOURCE</code></td><td><code>cctv</code> (launcher) / <code>-1</code> (bin)</td><td><code>cctv</code>, V4L2 index (<code>0</code>, <code>1</code>), <code>sim</code>, or <code>file:&lt;name&gt;</code> (CLI: <code>--source</code>).</td></tr>'
        '<tr><td><code>AAVIN_CCTV_RTSP</code> or <code>USER/PASS/HOST/PORT/PATH</code></td><td><code>admin@192.168.1.2:554/live/ch0</code></td><td>Hi-Focus RTSP credentials (keep in <code>0600</code> env file; never commit).</td></tr>'
        '<tr><td><code>AAVIN_API_TOKEN</code> / <code>AAVIN_COOKIE_SECURE</code></td><td><code>.aavin_api_token</code> / <code>0</code></td><td>Operator token; set <code>AAVIN_COOKIE_SECURE=1</code> behind HTTPS TLS reverse proxy.</td></tr>'
        '<tr><td><code>AAVIN_KIOSK_PUBLIC_READS</code> / <code>AAVIN_CORS_ORIGINS</code></td><td>Auto / Empty (same-origin)</td><td>Kiosk unauthenticated reads; explicit comma-separated CORS origins (<code>*</code> ignored).</td></tr>'
        '<tr><td class="grp" colspan="3">Tracking, Guardrails &amp; Tuning</td></tr>'
        '<tr><td><code>AAVIN_STRICT_COUNTING</code> / <code>AAVIN_ERROR_CORRECTION</code></td><td><code>0</code> / <code>1</code></td><td><code>AAVIN_STRICT_COUNTING=1</code> forces pure optical counting and locks UI toggle off.</td></tr>'
        '<tr><td><code>AAVIN_ROI_MARGIN</code> / <code>AAVIN_CONVEYOR_AXIS</code> / <code>BELT_DIRECTION</code></td><td><code>0.20</code> / <code>auto</code> / <code>auto</code></td><td>ROI margin clamped <code>[0.08, 0.35]</code>; axis <code>auto|horizontal|vertical</code>; dir <code>auto|ltr|rtl|ttb|btt</code>.</td></tr>'
        '<tr><td><code>AAVIN_MAX_FPS</code> / <code>AAVIN_JPEG_QUALITY</code></td><td>Unset / <code>82</code></td><td>Optional FPS cap (CLI: <code>--max-fps</code>) and MJPEG quality.</td></tr>'
        '<tr><td><code>AAVIN_MIN_FREE_DISK_BYTES</code> / <code>MAX_UPLOAD_DIR_BYTES</code></td><td><code>2 GiB</code> / <code>4 GiB</code></td><td>Rejects uploads/recordings if free disk &lt; 2 GiB or uploads &gt; 4 GiB.</td></tr>'
        '<tr><td><code>AAVIN_ALLOW_REPLAY_PERSISTENCE</code> / <code>AAVIN_NO_INFER</code></td><td><code>0</code> / <code>0</code></td><td>Replay DB writes allowed only on isolated <code>AAVIN_DATA_DIR</code>; <code>--no-infer</code> disables AI for API tests.</td></tr>'
        '</tbody></table>'
    )
    pages.append(page(p10, n=10))

    # ---------------- Page 11: Build, CI & Release Gates ----------------
    p11 = (
        '<h2><span class="num">10</span>Build, Testing, CI/CD &amp; Release Gates</h2>'
        '<h3>10.1&nbsp; Host Build Prerequisites &amp; Build Commands</h3>'
        '<ul>'
        '<li><b>System Packages:</b> Rust stable (<code>clippy</code>), Node 22 + <code>npm</code>, <code>uv</code> Python 3.11 (<code>./install_dependencies.sh --auto</code>), system <code>python3-gi</code> + <code>gir1.2-gstreamer-1.0</code> (for <code>recorder.py</code>), <code>pkg-config</code>, GStreamer 1.0 dev/plugins (<code>base</code>, <code>good</code>, <code>bad</code>, <code>libav</code>), <code>fonts-dejavu-core</code>, <code>ffmpeg</code>, and <b><code>libturbojpeg0-dev &ge; 3.0</code></b> (CI installs official <code>3.1.3</code> deb if distro is &lt; 3.0).</li>'
        '<li><b>Native CPU Warning:</b> <code>rust_backend/.cargo/config.toml</code> sets <code>target-cpu=native</code>. Always compile <code>aavin-server</code> on the target deployment CPU (or override <code>RUSTFLAGS</code>).</li>'
        '</ul>'
        '<pre>'
        '# Build frontend &amp; Rust release binary\n'
        'cd web_dashboard/frontend &amp;&amp; npm ci &amp;&amp; npm run build &amp;&amp; cd ../..\n'
        'cargo build --manifest-path rust_backend/Cargo.toml --release --bin aavin-server --locked</pre>'
        '<h3>10.2&nbsp; Four Mandatory Release Gates (<code>RELEASE.md</code> &amp; <code>.github/workflows/</code>)</h3>'
        '<table class="grid dense">'
        '<thead><tr><th style="width:40mm">Workflow / Script</th><th style="width:30mm">Trigger</th><th>Checks Executed</th></tr></thead>'
        '<tbody>'
        '<tr><td><b><code>ci.yml</code> (<code>CI Required Gate</code>)</b></td><td>PR / Push <code>main</code></td>'
        '<td><b>Python:</b> <code>ruff</code> (E9,F63,F7,F82,B023), <code>compileall</code>, <code>pytest tests/</code>.<br>'
        '<b>Rust:</b> <code>clippy -D warnings</code>, workspace CPU tests (<code>core</code>, <code>track</code>, <code>store</code>, <code>server</code>, <code>bench</code>, <code>infer --lib/audit</code>, <code>video</code> skipping 3 HW tests).<br>'
        '<b>Frontend:</b> <code>npm run build</code> &amp; <code>npm test</code> (Vitest). <b>Ops:</b> <code>bash -n</code>, <code>shellcheck -S error</code>, <code>systemd-analyze verify</code>, JSON/YAML parse.</td></tr>'
        '<tr><td><b><code>security.yml</code> &amp; <code>codeql.yml</code></b></td><td>PR / Push / Weekly</td>'
        '<td><code>cargo audit</code>, <code>pip-audit</code> (waiving unused <code>CVE-2026-137940</code>), <code>npm audit --audit-level=high</code>, '
        '<code>bandit -lll</code>, <code>gitleaks</code> secret scan, GitHub CodeQL (Python + JS/TS).</td></tr>'
        '<tr><td><b><code>gpu-hardware-tests.yml</code></b></td><td>Tag <code>v*</code> / Manual</td>'
        '<td>Runs on <code>[self-hosted, linux, gpu]</code>: <code>aavin-infer</code> (<code>kernel_parity</code>, <code>gpu_hardware_tests</code>), '
        '<code>aavin-video</code> (RTSP reconnect + 5MP NVDEC soak under <b>warm &amp; cold</b> <code>GST_REGISTRY_1_0</code>), '
        '<code>aavin-bench all --strict</code> (both <code>--no-batched-tta</code> &amp; <code>--batched-tta</code>) &rarr; uploads <code>hardware-validation-report.json</code>.</td></tr>'
        '<tr><td><b><code>scripts/verify_release_readiness.sh</code></b></td><td>Local pre-cutover</td>'
        '<td>Unified runner supporting <code>--with-gpu</code> and <code>--strict-git</code>; stages frontend builds safely without overwriting live <code>dist/</code>; outputs <code>/tmp/aavin-release-evidence-&lt;sha&gt;.json</code>.</td></tr>'
        '</tbody></table>'
    )
    pages.append(page(p11, n=11))

    # ---------------- Page 12: ML Training, Evaluation & Export ----------------
    p12 = (
        '<h2><span class="num">11</span>ML Model Training, Evaluation &amp; ONNX Export</h2>'
        '<div class="cols2">'
        '<div class="card"><h4>Hosted Artifacts (Hugging Face)</h4>'
        '<ul style="margin-bottom:0">'
        '<li><b>Weights Repo:</b> <code>sanjithkarthik/aavin-detr-nano-544</code><br>'
        '<code>rfdetr-nano-544.onnx</code> (~109 MB, Opset 17), <code>checkpoint_best_total.pth</code> (~117 MB), <code>checkpoint_best_ema.pth</code>.</li>'
        '<li><b>Dataset Repo:</b> <code>sanjithkarthik/aavin-detr-nano-544-dataset</code> (YOLO format, 7 classes; local splits: train=1,371, valid=103, test=53; CC BY 4.0).</li>'
        '</ul></div>'
        '<div class="card"><h4>V3 Benchmarks (158-Image Test Split)</h4>'
        '<ul style="margin-bottom:0">'
        '<li><b>mAP@50:</b> <code>89.26%</code> &nbsp;|&nbsp; <b>mAP@50:95:</b> <code>65.34%</code> &nbsp;|&nbsp; <b>mAP@75:</b> <code>69.37%</code></li>'
        '<li><b>Precision / Recall / F1:</b> <code>86.37%</code> / <code>86.62%</code> / <code>86.31%</code></li>'
        '<li><b>Crate Exact Frame Rate:</b> <code>97.32%</code> (0 empty false positives)</li>'
        '</ul></div>'
        '</div>'
        '<h3>11.1&nbsp; Model Tensor Contract (<code>AAVIN_TRAINED_MODEL_CORE/metadata/model_metadata.json</code>)</h3>'
        '<table class="grid">'
        '<thead><tr><th style="width:32mm">Tensor</th><th style="width:28mm">Shape / Type</th><th>Preprocessing &amp; Format Specification</th></tr></thead>'
        '<tbody>'
        '<tr><td>Input: <code>input.1</code></td><td><code>[1, 3, 544, 544]</code> <code>float32</code></td><td>NCHW RGB scaled <code>[0.0, 1.0]</code>, bilinear half-pixel resize (no AA), normalized with ImageNet mean <code>[0.485, 0.456, 0.406]</code> and std <code>[0.229, 0.224, 0.225]</code>.</td></tr>'
        '<tr><td>Output: <code>dets</code></td><td><code>[1, 300, 4]</code> <code>float32</code></td><td>Normalized bounding boxes <code>[cx, cy, w, h]</code> in range <code>[0.0, 1.0]</code>.</td></tr>'
        '<tr><td>Output: <code>labels</code></td><td><code>[1, 300, 8]</code> <code>float32</code></td><td>Raw logits for 7 foreground classes (0&ndash;6) plus 1 background class at index <code>7</code>.</td></tr>'
        '</tbody></table>'
        '<h3>11.2&nbsp; Retraining, Evaluation &amp; Deployment Commands</h3>'
        '<pre>'
        '# 1. Download dataset (if not present in dataset/)\n'
        'hf download sanjithkarthik/aavin-detr-nano-544-dataset --repo-type dataset --local-dir ./dataset\n\n'
        '# 2. Fine-tune RF-DETR Nano (requires CUDA GPU; batch-size 8 tuned for 8GB VRAM RTX 3050)\n'
        './.venv_linux/bin/python scripts/train_rfdetr_nano_v2.py --epochs 30 --batch-size 8\n\n'
        '# 3. Evaluate on val &amp; test splits\n'
        './.venv_linux/bin/python scripts/evaluate_rfdetr.py --checkpoint runs/rfdetr_nano_v2/checkpoint_best_total.pth --split all\n\n'
        '# 4. Export to ONNX (Opset 17, 544x544) &amp; clear TensorRT cache before restarting server\n'
        './.venv_linux/bin/python scripts/export_rfdetr.py --checkpoint runs/rfdetr_nano_v2/checkpoint_best_total.pth \\\n'
        '  --output-dir runs/rfdetr_nano_v2/exported_onnx --opset 17 --size 544\n'
        'rm -rf model/trt_cache/*  # Forces TensorRT FP16 engine rebuild on next startup</pre>'
    )
    pages.append(page(p12, n=12))

    # ---------------- Page 13: Operational Runbooks ----------------
    p13 = (
        '<h2><span class="num">12</span>Operational Runbooks (Systemd, Backup/Restore, Soak &amp; Recording)</h2>'
        '<h3>12.1&nbsp; Systemd Service &amp; Reverse Proxy (<code>aavin-vision.service</code>, <code>deploy/</code>)</h3>'
        '<p>Production hosts run <code>launch_dashboard.sh</code> under systemd in Unix socket mode (<code>/run/aavin-vision/gunicorn.sock</code>, <code>0660</code>) behind Nginx or Caddy TLS termination. '
        'Add <code>www-data</code> (or <code>caddy</code>) to the <code>aavin</code> group, disable proxy buffering on <code>/api/v1/stream</code> and <code>/video_feed</code>, set <code>client_max_body_size 520M</code> on <code>/api/upload_video</code>, preserve <code>Host $http_host</code>, and set <code>AAVIN_COOKIE_SECURE=1</code> in <code>/etc/aavin-vision/aavin-vision.env</code>.</p>'
        '<h3>12.2&nbsp; Crash-Safe SQLite Backup, Cutover &amp; Restore (<code>scripts/backup_and_cutover.sh</code>)</h3>'
        '<pre>'
        '# Preflight plan (dry-run, makes zero edits)\n'
        './scripts/backup_and_cutover.sh --dry-run\n\n'
        '# Stop service cleanly first when backing up live web_dashboard/, then run verified online backup pair\n'
        'sudo systemctl stop aavin-vision.service\n'
        './scripts/backup_and_cutover.sh --backup   # Writes aavin_production.db + pending_inspections.db + backup_manifest.json\n\n'
        '# Full cutover (validates dist/, backups DB pair, installs systemd unit, restarts, checks /healthz frame progress)\n'
        './scripts/backup_and_cutover.sh --apply\n\n'
        '# Restore from verified backup (or recover interrupted restore swap if .restore_swap_plan.json blocks launch)\n'
        './scripts/backup_and_cutover.sh --restore-backup backups/&lt;dir&gt; --confirm-restore --target-backend rust\n'
        './scripts/backup_and_cutover.sh --recover-swap</pre>'
        '<div class="cols2">'
        '<div>'
        '<h3>12.3&nbsp; Resolving Quarantine / Unresolved Exits</h3>'
        '<pre>'
        'TOK=$(cat web_dashboard/.aavin_api_token)\n'
        'curl -s -H "X-Aavin-Token: $TOK" \\\n'
        '  --unix-socket /run/aavin-vision/gunicorn.sock \\\n'
        '  http://localhost/api/outbox/quarantine\n'
        'curl -s -X POST -H "X-Aavin-Token: $TOK" \\\n'
        '  -H "Content-Type: application/json" \\\n'
        '  -d \'{"resolution":"manually_verified"}\' \\\n'
        '  --unix-socket /run/aavin-vision/gunicorn.sock \\\n'
        '  "http://localhost/api/outbox/quarantine/&lt;ID&gt;/resolve"</pre>'
        '</div>'
        '<div>'
        '<h3>12.4&nbsp; Shadow Soak &amp; Raw CCTV Recording</h3>'
        '<pre>'
        '# Isolated overnight soak on port 5001 (refuses prod web_dashboard/)\n'
        './scripts/shadow_run_rust.sh --hours 8 --source file:part001_170914_00000.mkv\n\n'
        '# Raw H.265 MKV CCTV recording (300s segments, 50GiB cap, 5GiB free reserve)\n'
        './scripts/record_cctv.sh 300\n\n'
        '# Pre-flight hardware &amp; environment auto-healer\n'
        './system_doctor.sh</pre>'
        '</div>'
        '</div>'
    )
    pages.append(page(p13, n=13))

    # ---------------- Page 14: Troubleshooting & Handover Checklist ----------------
    p14 = (
        '<h2><span class="num">13</span>Troubleshooting Matrix &amp; Maintainer Handover Notes</h2>'
        '<h3>13.1&nbsp; Incident Triage Matrix</h3>'
        '<table class="grid dense">'
        '<thead><tr><th style="width:48mm">Symptom / Failure</th><th style="width:44mm">Likely Root Cause</th><th>Remediation</th></tr></thead>'
        '<tbody>'
        '<tr><td><code>launch_dashboard.sh</code> exits citing <code>.restore_swap_plan.json</code></td><td>Interrupted DB restore swap</td><td>Run <code>./scripts/backup_and_cutover.sh --recover-swap</code> before starting backend.</td></tr>'
        '<tr><td><code>/healthz</code> reports <code>journal_blocked: true</code> or <code>pending_inspections &ge; 128</code></td><td>Disk full, permission mismatch, or DB contention</td><td>Stop conveyor! Check <code>df -h</code>, ownership on <code>web_dashboard/</code>, and <code>journalctl -u aavin-vision.service</code>.</td></tr>'
        '<tr><td><code>reset_shift</code> returns busy / 409</td><td>Pending items still draining</td><td>Wait until <code>pending_inspections == 0</code> on <code>/healthz</code>, then retry shift reset.</td></tr>'
        '<tr><td><code>Camera standby</code> / RTSP reconnect loop</td><td>Camera unreachable (<code>192.168.1.2:554</code>) or bad credentials</td><td>Check PoE switch/cable &amp; <code>.env</code> creds; run <code>./system_doctor.sh</code>; inspect GStreamer logs in Settings.</td></tr>'
        '<tr><td>Server fails on startup in ORT / TensorRT</td><td>Stale <code>model/trt_cache/</code> or wrong <code>AAVIN_ORT_LIB</code></td><td>Clear <code>model/trt_cache/*</code>, verify <code>.venv_linux</code> CUDA/TensorRT libs and <code>LD_LIBRARY_PATH</code>.</td></tr>'
        '<tr><td>Nginx returns 502 / Permission Denied on Unix socket</td><td><code>www-data</code> lacks group access to <code>gunicorn.sock</code></td><td>Ensure <code>www-data</code> is in <code>aavin</code> group and <code>UMask=0007</code> is active in systemd unit.</td></tr>'
        '</tbody></table>'
        '<h3>13.2&nbsp; Remaining Audit Context &amp; Technical Debt</h3>'
        '<ul>'
        '<li><b>Audit Trail Docs:</b> <code>docs/PRODUCTION_READINESS_AUDIT.md</code> and <code>docs/PRODUCTION_REMEDIATION_REPORT.md</code> record all 30 resolved readiness findings (<code>C1&ndash;C5</code>, <code>H1&ndash;H11</code>, <code>M1&ndash;M15</code>, <code>L1&ndash;L3</code>). <code>docs/DEEP_AUDIT_AND_IMPROVEMENT_HANDOFF.md</code> tracks deeper reliability/perf items (verify against recent commits <code>1c805be..3eb9dca</code> before starting new work).</li>'
        '<li><b>Security Waiver:</b> <code>.github/workflows/security.yml</code> ignores <code>CVE-2026-137940</code> (Pillow <code>ImageMath</code>, unused). Periodically re-check <code>pip-audit</code> and remove the waiver once patched upstream.</li>'
        '<li><b>Media / Git LFS:</b> <code>aavin_launch_video/</code> and <code>Aavin_Aalumai_CCTV_Network_Spec.pdf</code> remain in regular Git (<code>git-lfs</code> was not installed). See <code>docs/REPO_HYGIENE_AND_LEGACY_RETIREMENT.md</code> &sect;4 if migrating media to LFS later.</li>'
        '</ul>'
        '<div class="okbox"><b>Incoming Maintainer First-Day Checklist:</b> '
        '(1) Verify <code>git status</code> and run <code>./scripts/verify_release_readiness.sh</code>. '
        '(2) Confirm <code>sudo systemctl status aavin-vision.service</code> &amp; <code>/healthz</code> show <code>TensorRtFp16</code> + <code>NVDEC</code> + <code>persistence_ok: true</code>. '
        '(3) Verify backup script dry-run (<code>./scripts/backup_and_cutover.sh --dry-run</code>). '
        '(4) Rotate <code>AAVIN_API_TOKEN</code> and CCTV credentials per plant security policy and confirm <code>/etc/aavin-vision/aavin-vision.env</code> permissions (<code>0600</code>).</div>'
    )
    pages.append(page(p14, n=14))

    doc = (
        "<!doctype html><html><head><meta charset='utf-8'>"
        "<title>Aavin Vision AI - Engineering &amp; Maintainer Guide</title>"
        f"<style>{CSS}{COVER_CSS}</style></head><body>{''.join(pages)}</body></html>"
    )
    OUT_HTML.write_text(doc, encoding="utf-8")

    chrome = next((c for c in CHROME_CANDIDATES if c.exists()), None)
    if chrome is None:
        sys.exit("No headless Chrome binary found.")

    cmd = [
        str(chrome),
        "--headless",
        "--disable-gpu",
        "--no-sandbox",
        "--disable-dev-shm-usage",
        "--no-pdf-header-footer",
        "--print-to-pdf-no-header",
        f"--print-to-pdf={OUT_PDF}",
        f"file://{OUT_HTML}",
    ]
    subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    size_kb = OUT_PDF.stat().st_size // 1024
    print(f"Wrote {OUT_PDF} ({size_kb} KB, {TOTAL_PAGES} pages)")


if __name__ == "__main__":
    build()
