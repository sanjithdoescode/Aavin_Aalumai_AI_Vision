#!/usr/bin/env python3
"""Builds the Aavin Aalumai User Manual PDF (Aavin_Aalumai_User_Manual.pdf).

Usage:
    python3 docs/user_manual_pdf/build.py
Output:
    Aavin_Aalumai_User_Manual.pdf (written to repository root)
"""

from __future__ import annotations

import html
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
OUT_PDF = ROOT / "Aavin_Aalumai_User_Manual.pdf"
OUT_HTML = HERE / "manual.html"
LOGO = ROOT / "web_dashboard" / "frontend" / "src" / "assets" / "aavin_aalumai_logo.jpg"
IMG_DIR = ROOT / "docs" / "images" / "user_manual"
SAMPLE_CRATE = ROOT / "AAVIN_TRAINED_MODEL_CORE" / "minimal_inference_example" / "sample_crate.jpg"

CHROME_CANDIDATES = [
    Path("/home/aavin/.cache/puppeteer/chrome-headless-shell/linux-146.0.7680.31/chrome-headless-shell-linux64/chrome-headless-shell"),
    Path("/usr/bin/google-chrome"),
]

DOC_REF = "AA-USR-MAN-001"
REV = "2.1"
DATE = "29 December 2026"
TOTAL_PAGES = 10

CSS = """
@page { size: A4; margin: 0; }
* { box-sizing: border-box; }
html, body { margin: 0; padding: 0; }
body {
  font-family: "Liberation Sans", "DejaVu Sans", Arial, sans-serif;
  color: #152232; font-size: 9.2pt; line-height: 1.44;
  -webkit-print-color-adjust: exact; print-color-adjust: exact;
}
.page {
  width: 210mm; height: 297mm; padding: 13mm 15mm 14mm 15mm;
  position: relative; page-break-after: always; overflow: hidden; background: #ffffff;
}
.page:last-child { page-break-after: auto; }
.ph {
  display: flex; justify-content: space-between; align-items: baseline;
  border-bottom: 1.4px solid #165bbb; padding-bottom: 2mm; margin-bottom: 5mm;
  font-size: 7.2pt; letter-spacing: .09em; text-transform: uppercase; color: #5b6d82;
}
.pf {
  position: absolute; left: 15mm; right: 15mm; bottom: 8mm;
  border-top: 1px solid #d5e0ec; padding-top: 1.8mm;
  font-size: 7.2pt; color: #76889c; display: flex; justify-content: space-between;
}
h2 {
  font-size: 13.2pt; color: #0f3f7a; margin: 0 0 3.2mm 0;
  display: flex; align-items: center; gap: 2.8mm; line-height: 1.18;
}
h2 .num {
  font-size: 9pt; font-weight: 700; color: #ffffff; background: #165bbb;
  border-radius: 1.4mm; padding: .9mm 2.3mm; letter-spacing: .03em;
}
h3 {
  font-size: 8.6pt; text-transform: uppercase; letter-spacing: .06em;
  color: #165bbb; margin: 3.6mm 0 1.6mm 0;
}
p { margin: 0 0 2.2mm 0; }
ul, ol { margin: 0 0 2.5mm 0; padding-left: 5mm; }
li { margin-bottom: 1.1mm; }
code {
  font-family: "DejaVu Sans Mono", monospace; font-size: 7.8pt;
  background: #edf3fa; color: #0f3f7a; padding: .35mm 1.2mm; border-radius: .9mm;
}
pre {
  background: #f4f7fb; border: .8px solid #d7e3f0; border-left: 3px solid #165bbb;
  padding: 2.4mm 3.2mm; font-family: "DejaVu Sans Mono", monospace;
  font-size: 7.6pt; line-height: 1.48; margin: 0 0 2.8mm 0; border-radius: 1mm;
}
table { width: 100%; border-collapse: collapse; font-size: 8.1pt; margin-bottom: 3mm; }
th {
  background: #165bbb; color: #ffffff; text-align: left; padding: 1.8mm 2.4mm;
  font-weight: 700; font-size: 7.7pt; letter-spacing: .02em;
}
td { padding: 1.55mm 2.4mm; border-bottom: .7px solid #e1e8f0; vertical-align: top; }
tbody tr:nth-child(even) td { background: #f8fafd; }
table.grid td, table.grid th { border: .7px solid #d3dfec; }

.note {
  background: #f0f6fd; border: .7px solid #c7dcf5; border-left: 3px solid #165bbb;
  padding: 2.5mm 3.2mm; margin: 0 0 3mm 0; font-size: 8.4pt; border-radius: 1mm;
}
.tip {
  background: #eefaf3; border: .7px solid #bae5cc; border-left: 3px solid #15803d;
  padding: 2.5mm 3.2mm; margin: 0 0 3mm 0; font-size: 8.4pt; border-radius: 1mm;
}
.warn {
  background: #fef2f2; border: .7px solid #fecaca; border-left: 3px solid #b91c1c;
  padding: 2.5mm 3.2mm; margin: 0 0 3mm 0; font-size: 8.4pt; border-radius: 1mm;
}
.note b { color: #0f3f7a; }
.tip b { color: #166534; }
.warn b { color: #991b1b; }

.shot {
  border: 1px solid #cbd8e6; border-radius: 1.8mm; overflow: hidden;
  background: #f8fafc; margin: 0 0 2.8mm 0;
  box-shadow: 0 1px 3px rgba(15, 41, 66, 0.06);
}
.shot img { display: block; width: 100%; height: auto; }
.shot .cap {
  background: #f1f5f9; border-top: .7px solid #dbe4ee;
  padding: 1.5mm 2.8mm; font-size: 7.5pt; color: #475569;
}
.shot .cap b { color: #0f3f7a; }

.cols2 { display: flex; gap: 4.5mm; align-items: flex-start; }
.cols2 > div { flex: 1; min-width: 0; }
.card {
  border: .8px solid #d5e1ee; border-radius: 1.5mm; padding: 2.8mm 3.2mm;
  background: #fafcff; margin-bottom: 2.6mm;
}
.card h4 {
  margin: 0 0 1.4mm 0; font-size: 8.6pt; color: #0f3f7a;
}
.badge {
  display: inline-block; padding: .4mm 1.8mm; border-radius: 99px;
  font-size: 7.2pt; font-weight: 700; letter-spacing: .02em;
}
.b-pass { background: #dcfce7; color: #166534; border: .6px solid #86efac; }
.b-warn { background: #fef3c7; color: #92400e; border: .6px solid #fcd34d; }
.b-err  { background: #fee2e2; color: #991b1b; border: .6px solid #fca5a5; }
.b-blue { background: #dbeafe; color: #1e40af; border: .6px solid #93c5fd; }

.step-list { list-style: none; padding: 0; margin: 0 0 2.6mm 0; }
.step-list li {
  display: flex; gap: 2.4mm; align-items: flex-start; margin-bottom: 1.6mm;
}
.step-num {
  flex: 0 0 auto; width: 4.8mm; height: 4.8mm; border-radius: 50%;
  background: #165bbb; color: #fff; font-size: 7.4pt; font-weight: 700;
  display: flex; align-items: center; justify-content: center; margin-top: .2mm;
}
"""

COVER_CSS = """
.cover { padding: 0; background: #ffffff; }
.band-top {
  height: 9mm;
  background: linear-gradient(90deg, #0f3f7a 0%, #165bbb 65%, #2b7de9 100%);
}
.cover-hero {
  background: linear-gradient(180deg, #f3f8fe 0%, #ffffff 100%);
  padding: 15mm 18mm 10mm 18mm;
  border-bottom: 1px solid #dde7f3;
}
.brand-row { display: flex; align-items: center; gap: 4.5mm; }
.brand-row img {
  width: 22mm; height: 22mm; object-fit: contain;
  border-radius: 2.5mm; border: 1px solid #d4e1f0; background: #fff; padding: 1mm;
}
.kicker {
  font-size: 8.5pt; letter-spacing: .20em; text-transform: uppercase;
  color: #165bbb; font-weight: 700;
}
.brand-sub { font-size: 9pt; color: #475569; margin-top: .8mm; }
h1 {
  font-size: 28pt; line-height: 1.08; margin: 7mm 0 0 0;
  color: #0b2545; letter-spacing: -.015em;
}
.sub {
  font-size: 11.4pt; color: #3f5368; margin-top: 3.5mm; line-height: 1.42; max-width: 162mm;
}
.rule { height: 2px; background: #165bbb; width: 38mm; margin: 6mm 0 0 0; }
.cover-body { padding: 8mm 18mm 14mm 18mm; }
.tiles { display: flex; gap: 3.2mm; margin-bottom: 7mm; }
.tile {
  flex: 1; border: .8px solid #cddcf0; border-top: 3px solid #165bbb;
  border-radius: 1.2mm; padding: 3.2mm 3mm; background: #f8fbff;
}
.tile .n { font-size: 16.5pt; font-weight: 700; color: #0f3f7a; line-height: 1.05; }
.tile .l {
  font-size: 7pt; text-transform: uppercase; letter-spacing: .06em;
  color: #54687e; margin-top: 1.5mm; line-height: 1.3;
}
.meta { width: 100%; border-collapse: collapse; font-size: 8.5pt; margin-bottom: 6mm; }
.meta td { border: none; padding: 1.4mm 0; border-bottom: .7px solid #e3ebf4; }
.meta td:first-child {
  color: #5d7288; width: 42mm; text-transform: uppercase;
  font-size: 7.3pt; letter-spacing: .07em; font-weight: 700;
}
.meta tbody tr:nth-child(even) td { background: transparent; }
.contents { display: flex; gap: 7mm; margin-top: 4mm; font-size: 8.2pt; }
.contents div { flex: 1; }
.contents .ct {
  font-size: 7.1pt; letter-spacing: .09em; text-transform: uppercase; font-weight: 700;
  color: #165bbb; border-bottom: 1.2px solid #d5e1ef; padding-bottom: 1.3mm; margin-bottom: 2mm;
}
.contents p { margin: 0 0 1.6mm 0; color: #24374b; display: flex; justify-content: space-between; }
.contents span.pg { color: #64748b; font-weight: 700; }
.cover-foot {
  position: absolute; left: 18mm; right: 18mm; bottom: 9mm;
  border-top: 1px solid #d5e0ec; padding-top: 2mm;
  display: flex; justify-content: space-between; font-size: 7.4pt; color: #64748b;
}
"""


def img_uri(path: Path) -> str:
    return "file://" + str(path.resolve())


def shot_block(filename: str, caption_title: str, caption_desc: str, max_h_mm: float | None = None) -> str:
    style = f' style="max-height:{max_h_mm}mm;width:auto;max-width:100%;margin:0 auto;object-fit:contain"' if max_h_mm else ""
    return (
        f'<div class="shot" style="background:#f8fafc">'
        f'<img src="{img_uri(IMG_DIR / filename)}" alt="{html.escape(caption_title)}"{style}>'
        f'<div class="cap"><b>{html.escape(caption_title)}:</b> {html.escape(caption_desc)}</div>'
        f"</div>"
    )


def page(body: str, n: int = 0, first: bool = False) -> str:
    if first:
        return f'<div class="page cover">{body}</div>'
    head = (
        '<div class="ph"><div>Aavin Vision AI &middot; Operator User Manual</div>'
        f'<div>{DOC_REF} &middot; Rev {REV}</div></div>'
    )
    foot = (
        f'<div class="pf"><div>{DOC_REF} &middot; Plant-Floor User Guide &middot; {DATE}</div>'
        f'<div>Page {n} of {TOTAL_PAGES}</div></div>'
    )
    return f'<div class="page">{head}{body}{foot}</div>'


WORKFLOW_SVG = """
<svg viewBox="0 0 960 132" width="100%" style="display:block;margin:0 0 3.2mm 0">
  <defs>
    <marker id="arr" markerWidth="8" markerHeight="8" refX="7" refY="4" orient="auto">
      <path d="M0,0 L8,4 L0,8 z" fill="#165bbb"/>
    </marker>
  </defs>
  <rect x="4" y="10" width="214" height="110" rx="8" fill="#f3f8fe" stroke="#165bbb" stroke-width="1.6"/>
  <circle cx="28" cy="34" r="12" fill="#165bbb"/><text x="28" y="39" text-anchor="middle" font-size="13" font-weight="700" fill="#fff">1</text>
  <text x="48" y="39" font-size="14" font-weight="700" fill="#0f3f7a">Crate Enters View</text>
  <text x="18" y="64" font-size="11.5" fill="#334155">Overhead camera detects</text>
  <text x="18" y="81" font-size="11.5" fill="#334155">the plastic crate &amp; waits until</text>
  <text x="18" y="98" font-size="11.5" fill="#334155">it is fully inside the frame.</text>

  <line x1="222" y1="65" x2="250" y2="65" stroke="#165bbb" stroke-width="2" marker-end="url(#arr)"/>

  <rect x="254" y="10" width="214" height="110" rx="8" fill="#f3f8fe" stroke="#165bbb" stroke-width="1.6"/>
  <circle cx="278" cy="34" r="12" fill="#165bbb"/><text x="278" y="39" text-anchor="middle" font-size="13" font-weight="700" fill="#fff">2</text>
  <text x="298" y="39" font-size="14" font-weight="700" fill="#0f3f7a">AI Counts Pouches</text>
  <text x="268" y="64" font-size="11.5" fill="#334155">Identifies milk SKU color,</text>
  <text x="268" y="81" font-size="11.5" fill="#334155">counts visible pouches, and</text>
  <text x="268" y="98" font-size="11.5" fill="#334155">checks 12.0 L target rule.</text>

  <line x1="472" y1="65" x2="500" y2="65" stroke="#165bbb" stroke-width="2" marker-end="url(#arr)"/>

  <rect x="504" y="10" width="214" height="110" rx="8" fill="#ecfdf5" stroke="#15803d" stroke-width="1.6"/>
  <circle cx="528" cy="34" r="12" fill="#15803d"/><text x="528" y="39" text-anchor="middle" font-size="13" font-weight="700" fill="#fff">3</text>
  <text x="548" y="39" font-size="14" font-weight="700" fill="#14532d">Verdict Shown Live</text>
  <text x="518" y="64" font-size="11.5" fill="#334155">Green PASSED or Red</text>
  <text x="518" y="81" font-size="11.5" fill="#334155">DEFECT displays on Operator</text>
  <text x="518" y="98" font-size="11.5" fill="#334155">Console &amp; Overhead Kiosk.</text>

  <line x1="722" y1="65" x2="750" y2="65" stroke="#165bbb" stroke-width="2" marker-end="url(#arr)"/>

  <rect x="754" y="10" width="202" height="110" rx="8" fill="#f8fafc" stroke="#475569" stroke-width="1.5"/>
  <circle cx="778" cy="34" r="12" fill="#334155"/><text x="778" y="39" text-anchor="middle" font-size="13" font-weight="700" fill="#fff">4</text>
  <text x="798" y="39" font-size="14" font-weight="700" fill="#0f172a">Photo &amp; CSV Saved</text>
  <text x="768" y="64" font-size="11.5" fill="#334155">As crate exits, snapshot &amp;</text>
  <text x="768" y="81" font-size="11.5" fill="#334155">audit row are saved under</text>
  <text x="768" y="98" font-size="11.5" fill="#334155">the active Shift folder.</text>
</svg>
"""


def build() -> None:
    pages: list[str] = []

    # ---------------- Page 1: Cover ----------------
    p1 = (
        '<div class="band-top"></div>'
        '<div class="cover-hero">'
        f'<div class="brand-row"><img src="{img_uri(LOGO)}" alt="Aavin Logo">'
        '<div><div class="kicker">Tamil Nadu Co-operative Milk Producers\' Federation Ltd.</div>'
        '<div class="brand-sub">Aavin Aalumai &middot; Automated Dairy Conveyor Quality Control</div></div></div>'
        '<h1>Aavin Vision AI<br>Operator User Manual</h1>'
        '<div class="sub">A plain-language, picture-by-picture guide for dairy operators and supervisors '
        'using the live conveyor inspection dashboard, overhead kiosk display, shift audit logs, and CSV reports.</div>'
        '<div class="rule"></div>'
        '</div>'
        '<div class="cover-body">'
        '<div class="tiles">'
        '<div class="tile"><div class="n">5 SKUs</div><div class="l">Milk Varieties<br>Auto-Identified</div></div>'
        '<div class="tile"><div class="n">12.0 L</div><div class="l">Standard Crate<br>Compliance Rule</div></div>'
        '<div class="tile"><div class="n">3 Shifts</div><div class="l">Morning, Evening<br>&amp; Night Folders</div></div>'
        '<div class="tile"><div class="n">2 Views</div><div class="l">Operator Console<br>&amp; Overhead Kiosk</div></div>'
        '</div>'
        '<table class="meta">'
        f'<tr><td>Document ID</td><td>{DOC_REF} &mdash; Operator &amp; Supervisor User Manual</td></tr>'
        f'<tr><td>Software Version</td><td>Aavin Vision AI v2.1.0-rs (Aavin Madurai)</td></tr>'
        f'<tr><td>Issue Date</td><td>{DATE} (Revision {REV})</td></tr>'
        '<tr><td>Intended Users</td><td>Conveyor line operators, quality supervisors, dispatch &amp; plant staff</td></tr>'
        '<tr><td>Engineering Docs</td><td>See companion <i>Aavin_Aalumai_Engineering_Maintainer_Guide.pdf</i> for code &amp; maintenance</td></tr>'
        '</table>'
        '<div class="note"><b>Who should read this manual?</b> Anyone operating the conveyor screen, '
        'watching the overhead plant TV, checking 12-liter pass rates, or downloading daily shift Excel (CSV) reports. '
        'No programming or technical background is needed.</div>'
        '<div class="contents">'
        '<div><div class="ct">Getting Started</div>'
        '<p><span>1. System &amp; 12 L Rules</span><span class="pg">p. 2</span></p>'
        '<p><span>2. Opening &amp; Signing In</span><span class="pg">p. 3</span></p>'
        '<p><span>3. Live Operations Console</span><span class="pg">p. 4</span></p></div>'
        '<div><div class="ct">Monitoring &amp; Reports</div>'
        '<p><span>4. Overhead Conveyor Kiosk</span><span class="pg">p. 5</span></p>'
        '<p><span>5. Quality &amp; Shift Analytics</span><span class="pg">p. 6</span></p>'
        '<p><span>6. Audit Log Folders</span><span class="pg">p. 7</span></p></div>'
        '<div><div class="ct">Controls &amp; Help</div>'
        '<p><span>7. Search, Photos &amp; CSV</span><span class="pg">p. 8</span></p>'
        '<p><span>8. Settings &amp; Diagnostics</span><span class="pg">p. 9</span></p>'
        '<p><span>9. Webcam Tester &amp; Alerts</span><span class="pg">p. 10</span></p></div>'
        '</div>'
        '</div>'
        f'<div class="cover-foot"><div>Aavin Aalumai AI Vision &middot; Department of Dairy Development</div>'
        f'<div>{DOC_REF} &middot; Rev {REV} &middot; Page 1 of {TOTAL_PAGES}</div></div>'
    )
    pages.append(page(p1, n=1, first=True))

    # ---------------- Page 2: How It Works + Milk SKUs ----------------
    p2 = (
        '<h2><span class="num">1</span>How the System Works &amp; 12-Liter Milk Crate Rules</h2>'
        '<p>An overhead camera continuously watches milk crates moving along the conveyor belt. Every crate is checked '
        'automatically for <b>correct pouch count</b>, <b>12.0-liter volume</b>, and <b>milk variety purity</b> before dispatch.</p>'
        + WORKFLOW_SVG +
        '<h3>1.1&nbsp; Official Aavin Milk Varieties &amp; Crate Targets</h3>'
        '<table class="grid">'
        '<thead><tr><th>Milk Variety</th><th style="width:24mm">Pouch Size</th><th style="width:20mm">MRP</th>'
        '<th style="width:30mm">12 L Target</th><th>How the AI Counts It</th></tr></thead>'
        '<tbody>'
        '<tr><td><b>Aavin TeaMate 1000ml</b> (Red 1L)</td><td>1,000 ml (1.0 L)</td><td>&#8377;68</td><td><b>12 pouches</b></td><td>Direct optical count (12 &times; 1.0 L = 12 L)</td></tr>'
        '<tr><td><b>Aavin TeaMate 500ml</b> (Red 500ml)</td><td>500 ml (0.5 L)</td><td>&#8377;34</td><td><b>24 pouches</b></td><td>Direct optical count (24 &times; 0.5 L = 12 L)</td></tr>'
        '<tr><td><b>Aavin Delite 500ml</b> (Blue 500ml)</td><td>500 ml (0.5 L)</td><td>&#8377;22</td><td><b>24 pouches</b></td><td>Direct optical count (24 &times; 0.5 L = 12 L)</td></tr>'
        '<tr><td><b>Aavin Gold 500ml</b> (Yellow 500ml)</td><td>500 ml (0.5 L)</td><td>&#8377;28</td><td><b>24 pouches</b></td><td>Direct optical count (24 &times; 0.5 L = 12 L)</td></tr>'
        '<tr><td><b>Aavin Delite 200ml</b> (Blue 200ml)</td><td>200 ml (0.2 L)</td><td>&#8377;10</td><td><b>60 pouches</b></td><td>Multi-layer stack: resolves to 60 once detected</td></tr>'
        '</tbody></table>'
        '<div class="cols2">'
        '<div>'
        '<div class="note"><b>Why are 200ml crates handled specially?</b><br>'
        'A 12 L crate of 200ml pouches holds 60 pouches stacked in multiple layers. Because an overhead camera can only see '
        'the top layer, as soon as the system confirms 200ml pouches inside a crate, it automatically resolves the crate as a '
        'full <b>60-pouch (12.0 L)</b> crate and notes how many top-layer pouches were visible.</div>'
        '<div class="tip"><b>What happens when the belt stops?</b><br>'
        'If the conveyor belt pauses while a crate is in view, the badge switches to <b>Belt stopped</b>. The system remembers '
        'that crate and will <b>not</b> count or log the same crate twice.</div>'
        '</div>'
        '<div>'
        '<div class="shot">'
        f'<img src="{img_uri(SAMPLE_CRATE)}" alt="Sample Milk Crate" style="max-height:54mm;object-fit:cover">'
        '<div class="cap"><b>Sample Crate View:</b> Standard plastic milk crate holding tightly packed pouches under overhead lighting.</div>'
        '</div>'
        '</div>'
        '</div>'
    )
    pages.append(page(p2, n=2))

    # ---------------- Page 3: Launching & Signing In ----------------
    p3 = (
        '<h2><span class="num">2</span>Opening the System &amp; Unlocking Operator Controls</h2>'
        '<div class="cols2">'
        '<div class="card"><h4>Starting the Server (If Not Already Running)</h4>'
        '<p>On the plant-floor Linux computer, double-click the <b>Aavin Vision AI Dashboard</b> desktop icon, or open a terminal and run:</p>'
        '<pre>./launch_dashboard.sh</pre>'
        '<p style="margin-bottom:0">If the system runs automatically in the background at boot, simply open your web browser.</p></div>'
        '<div class="card"><h4>Browser Addresses (URLs)</h4>'
        '<p><b>Operator Dashboard:</b><br><code>http://localhost:5000</code> (or <code>https://vision.aavin.local</code>)</p>'
        '<p style="margin-bottom:0"><b>Overhead Kiosk Display (Plant TV):</b><br><code>http://localhost:5000/monitor</code></p></div>'
        '</div>'
        + shot_block(
            "01_operator_signin.png",
            "Operator Sign-In Screen",
            "Shown before unlocking controls. Enter the Operator Token to view live feeds and change settings.",
            max_h_mm=106,
        ) +
        '<div class="cols2">'
        '<div>'
        '<h3>2.1&nbsp; How to Sign In (Unlock Controls)</h3>'
        '<ol class="step-list">'
        '<li><span class="step-num">1</span><span>Click <b>Unlock</b> in the top-right header or inside the blue notice banner.</span></li>'
        '<li><span class="step-num">2</span><span>Paste your <b>Operator Token</b> (provided by your supervisor/admin from <code>.aavin_api_token</code>) into the password field.</span></li>'
        '<li><span class="step-num">3</span><span>Click <b>Unlock</b>. The live camera, telemetry numbers, and buttons activate right away.</span></li>'
        '<li><span class="step-num">4</span><span>Click <b>Lock</b> in the top-right corner before stepping away from the terminal.</span></li>'
        '</ol>'
        '</div>'
        '<div>'
        '<h3>2.2&nbsp; Top Header &amp; Left Menu (Operations Rail)</h3>'
        '<ul>'
        '<li><b>Left Navigation Rail:</b> Switch between <i>Live Operations</i>, <i>Quality &amp; 12 L Compliance</i>, <i>Audit Log</i>, <i>Shift Analytics</i>, and <i>Settings &amp; Diagnostics</i>.</li>'
        '<li><b>Connection Badge:</b> Green <b>Live data</b> means real-time updates are streaming; Amber <b>Connecting</b> means reconnecting.</li>'
        '<li><b>Overhead kiosk button:</b> Opens the simplified big-screen <code>/monitor</code> view in a new tab.</li>'
        '</ul>'
        '</div>'
        '</div>'
    )
    pages.append(page(p3, n=3))

    # ---------------- Page 4: Live Operations ----------------
    p4 = (
        '<h2><span class="num">3</span>Live Operations (Main Operator Console)</h2>'
        '<p>This is the primary control screen during daily production. It combines the live camera view, instant crate verdict, '
        'counting controls, and shift totals in one place.</p>'
        + shot_block(
            "02_live_operations.png",
            "Live Operations Console",
            "Active yellow crate passing inspection with Pass Locked enabled, ±1 Precision mode, and Shift Summary cards below.",
            max_h_mm=118,
        ) +
        '<div class="cols2">'
        '<div>'
        '<h3>Left Side: Camera &amp; Counting Controls</h3>'
        '<ul>'
        '<li><b>Belt Badge (top-right of video):</b> Shows <b>Belt moving</b> or <b>Belt stopped</b>. Test modes show <i>Replay</i> or <i>Simulation</i>.</li>'
        '<li><b>Pure Vision vs. &plusmn;1 Precision:</b>'
        '<br>&bull; <b>&plusmn;1 Precision</b> (recommended): Accepts crates within &plusmn;1 pouch (e.g., 23 seen out of 24 due to glare) and locks them as passed early.'
        '<br>&bull; <b>Pure Vision</b>: Requires an exact optical pouch count with zero tolerance.</li>'
        '<li><b>Auto-log ON / OFF:</b> Indicates whether exiting crates are saved automatically to the database and CSV.</li>'
        '<li><b>Inspect crate button:</b> Manually logs the crate currently inside the center zone (disabled if already logged or in test mode).</li>'
        '</ul>'
        '</div>'
        '<div>'
        '<h3>Right Side &amp; Bottom: Verdict &amp; Shift Totals</h3>'
        '<ul>'
        '<li><b>Inspection Card Colors:</b> <span class="badge b-pass">Green = Passed</span> <span class="badge b-warn">Amber = Warning</span> <span class="badge b-err">Red = Defect</span>.</li>'
        '<li><b>Pass Locked Badge:</b> Appears once a crate passes cleanly in the center zone, preventing hand shadows at exit from causing false defects.</li>'
        '<li><b>Shift Summary (5 Cards):</b> Total crates (passed/defects), Pass rate %, Milk pouches, Volume (L), and Retail valuation (&#8377;).</li>'
        '<li><b>Reset shift counters:</b> Starts a fresh shift at zero after a confirmation dialog. Export your shift CSV first if needed.</li>'
        '<li><b>Recent alerts (bottom-right):</b> Floating list of recent defects; click to jump to the Audit Log.</li>'
        '</ul>'
        '</div>'
        '</div>'
    )
    pages.append(page(p4, n=4))

    # ---------------- Page 5: Overhead Conveyor Kiosk ----------------
    p5 = (
        '<h2><span class="num">4</span>Overhead Conveyor Kiosk Display (<code>/monitor</code>)</h2>'
        '<p>Open <b>Overhead kiosk</b> (<code>http://localhost:5000/monitor</code>) on a large wall-mounted TV or monitor beside '
        'the conveyor line so packing staff can see crate pass/fail status from several meters away.</p>'
        + shot_block(
            "09_overhead_kiosk.png",
            "Overhead Conveyor Kiosk",
            "High-contrast plant-floor TV view showing live video, oversized verdict banner, pouch/volume counters, and shift totals.",
            max_h_mm=132,
        ) +
        '<div class="cols2">'
        '<div class="card"><h4>Color-Coded Verdict Guide</h4>'
        '<ul style="margin-bottom:0">'
        '<li><span class="badge b-blue">Sky Blue</span> <b>Awaiting crate</b> &mdash; Belt is clear and ready.</li>'
        '<li><span class="badge b-pass">Green</span> <b>PASSED</b> &mdash; Exact 12.0 L count confirmed.</li>'
        '<li><span class="badge b-warn">Amber</span> <b>Warning</b> &mdash; Camera paused, starting, or overfilled.</li>'
        '<li><span class="badge b-err">Red</span> <b>Quality defect</b> &mdash; Underfilled or mixed varieties. Pull crate off the line.</li>'
        '</ul></div>'
        '<div class="card"><h4>Hands-Free Floor Features</h4>'
        '<ul style="margin-bottom:0">'
        '<li><b>Fullscreen button (top-right):</b> Expands the kiosk to fill the entire TV screen cleanly.</li>'
        '<li><b>Bottom Status Strip:</b> Shows hardware decoder (<code>NVDEC</code>), AI speed (<code>fps</code>), and latency (<code>ms</code>).</li>'
        '<li><b>Auto-Reload on Updates:</b> If engineers restart or update the server, the kiosk automatically refreshes itself once back online.</li>'
        '</ul></div>'
        '</div>'
    )
    pages.append(page(p5, n=5))

    # ---------------- Page 6: Quality & Analytics ----------------
    p6 = (
        '<h2><span class="num">5</span>Quality &amp; 12 L Compliance &nbsp;&amp;&nbsp; Shift Analytics</h2>'
        '<p>Use <b>Quality &amp; 12 L Compliance</b> to verify packing accuracy per milk product, and <b>Shift Analytics</b> '
        'to track conveyor throughput speed and product mix.</p>'
        + shot_block(
            "03_quality_compliance.png",
            "Quality & 12 L Compliance View",
            "Overall pass rate, 5 individual milk SKU cards (crates, pouches, recent issues), and recent defect reasons at the bottom.",
            max_h_mm=96,
        ) +
        shot_block(
            "07_shift_analytics.png",
            "Shift Analytics View",
            "Shift start timestamp, hourly throughput speed (Crates per hour & Litres per hour), and percentage share bars per milk variant.",
            max_h_mm=94,
        ) +
        '<div class="tip"><b>Supervisor Tip:</b> If one milk variant card shows sudden spikes in <i>Recent issues</i>, '
        'check that specific packing station or lighting above that lane before the defect count grows.</div>'
    )
    pages.append(page(p6, n=6))

    # ---------------- Page 7: Audit Log Folders ----------------
    p7 = (
        '<h2><span class="num">6</span>Audit Log &mdash; Browsing Shift &amp; Archive Folders</h2>'
        '<p>Click <b>Audit Log</b> in the left rail to review past inspections. Every logged crate is automatically filed into a '
        '4-level folder hierarchy: <b>Month &rarr; Week &rarr; Day &rarr; Shift</b>.</p>'
        + shot_block(
            "04_audit_folders.png",
            "Shift & Archive Folders",
            "Each folder card shows total crates, total liters, passed count, and issue count. Active shift is highlighted in blue.",
            max_h_mm=118,
        ) +
        '<div class="cols2">'
        '<div>'
        '<h3>Daily Plant Shift Windows</h3>'
        '<table class="grid">'
        '<thead><tr><th>Shift Name</th><th>Time Window</th><th>Notes</th></tr></thead>'
        '<tbody>'
        '<tr><td><b>Morning Shift</b></td><td>09:00 &ndash; 14:00</td><td>Filed under current date</td></tr>'
        '<tr><td><b>Evening Shift</b></td><td>14:00 &ndash; 21:00</td><td>Filed under current date</td></tr>'
        '<tr><td><b>Night Shift</b></td><td>21:00 &ndash; 06:00</td><td>00:00&ndash;05:59 stays in previous shift date</td></tr>'
        '<tr><td><b>Off-Shift</b></td><td>06:00 &ndash; 09:00</td><td>Maintenance / early run window</td></tr>'
        '</tbody></table>'
        '</div>'
        '<div>'
        '<h3>Folder Navigation Controls</h3>'
        '<ul>'
        '<li><b>Drill Down:</b> Click any Month, Week, Day, or Shift folder icon to open it.</li>'
        '<li><b>Breadcrumb Bar &amp; Back:</b> Click <b>Back</b> or any level in <i>All Months &gt; December 2026 &gt; ...</i> to jump back up.</li>'
        '<li><b>Current shift button:</b> Jumps straight to the currently active shift folder.</li>'
        '<li><b>Recent crate inspections button:</b> Slides open or closes the inspection record table below the folders.</li>'
        '</ul>'
        '</div>'
        '</div>'
    )
    pages.append(page(p7, n=7))

    # ---------------- Page 8: Audit Log Table, Snapshots & CSV ----------------
    p8 = (
        '<h2><span class="num">7</span>Audit Log &mdash; Searching, Photos &amp; CSV Export</h2>'
        '<p>When you select a shift folder (or toggle <b>Recent crate inspections</b>), the inspection table lists every crate '
        'with its thumbnail, Crate ID, timestamp, milk variant, pouch count, volume, retail value, and verdict.</p>'
        + shot_block(
            "05_audit_table.png",
            "Inspection Records Table",
            "Search by Crate ID or milk variety, filter by Passed/Warnings/Defects, or click Export shift CSV for Excel.",
            max_h_mm=92,
        ) +
        '<div class="cols2">'
        '<div style="flex:1.15">'
        + shot_block(
            "06_audit_snapshot_modal.png",
            "Full-Resolution Snapshot Popup",
            "Click any row thumbnail to inspect the saved photograph and exact optical/precision notes.",
            max_h_mm=94,
        ) +
        '</div>'
        '<div style="flex:0.85">'
        '<h3>How to Export &amp; Verify Records</h3>'
        '<ol class="step-list">'
        '<li><span class="step-num">1</span><span><b>Search &amp; Filter:</b> Type a partial Crate ID (e.g. <code>T871</code>) or milk name, or pick <i>Defects</i> from the Verdict dropdown.</span></li>'
        '<li><span class="step-num">2</span><span><b>Inspect Photo:</b> Click the small photo thumbnail on any row to verify the actual pouches inside that crate.</span></li>'
        '<li><span class="step-num">3</span><span><b>Download Report:</b> Click the blue <b>Export shift CSV</b> button to download a spreadsheet file for Microsoft Excel or LibreOffice Calc.</span></li>'
        '</ol>'
        '<div class="note" style="margin-bottom:0"><b>Large Shifts (&gt; 500 Crates):</b> The on-screen table shows the latest 500 records for fast browsing. Always use <b>Export shift CSV</b> when you need the complete shift history.</div>'
        '</div>'
        '</div>'
    )
    pages.append(page(p8, n=8))

    # ---------------- Page 9: Settings & Diagnostics ----------------
    p9 = (
        '<h2><span class="num">8</span>Settings &amp; Pipeline Diagnostics</h2>'
        '<p>Use <b>Settings &amp; Diagnostics</b> to switch cameras, test recorded conveyor videos, tune AI detection '
        'sensitivity, or read live hardware health metrics.</p>'
        + shot_block(
            "08_settings_diagnostics.png",
            "Settings & Diagnostics Screen",
            "Top-left: Camera source & video upload. Top-right: Sensitivity & logging checkboxes. Bottom: Live GPU, FPS, and GStreamer logs.",
            max_h_mm=124,
        ) +
        '<div class="cols2">'
        '<div class="card"><h4>Camera Source &amp; Test Videos</h4>'
        '<ul style="margin-bottom:0">'
        '<li><b>Video input dropdown:</b> Switch between <i>Hi-Focus CCTV Camera</i> (production), USB webcams, simulation, or uploaded clips, then click <b>Apply camera source</b>.</li>'
        '<li><b>Upload a conveyor test video:</b> Upload an <code>.mp4</code> or <code>.mkv</code> clip (up to 512 MB) to test safely. Replay clips never add to real shift totals.</li>'
        '</ul></div>'
        '<div class="card"><h4>Inspection Settings &amp; Diagnostics</h4>'
        '<ul style="margin-bottom:0">'
        '<li><b>Confidence threshold (10%&ndash;90%, default 40%):</b> Lower detects faint pouches; higher reduces false positives. Click <b>Save inspection settings</b> after changes.</li>'
        '<li><b>Pipeline diagnostics:</b> Shows masked camera URL, <code>LIVE</code> status, <code>NVDEC</code>, GPU VRAM, FPS, latency, and expandable <b>GStreamer logs</b>.</li>'
        '</ul></div>'
        '</div>'
    )
    pages.append(page(p9, n=9))

    # ---------------- Page 10: Desktop Tester + Action Guide ----------------
    p10 = (
        '<h2><span class="num">9</span>Desktop Quick-Test Tool &amp; Operator Action Guide</h2>'
        '<h3>9.1&nbsp; Standalone Desktop Camera Tester (Outside Browser)</h3>'
        '<p>For quick camera aiming or offline checks without starting the web dashboard, run <code>./launch_webcam_test.sh</code> '
        '(Linux) or <code>launch_webcam_test.bat</code> (Windows) and use these keyboard shortcuts inside the video window:</p>'
        '<table class="grid">'
        '<thead><tr><th style="width:28mm">Key</th><th>Action</th><th style="width:28mm">Key</th><th>Action</th></tr></thead>'
        '<tbody>'
        '<tr><td><code>q</code> or <code>ESC</code></td><td>Quit the inspection window</td><td><code>c</code></td><td>Switch between available camera sources</td></tr>'
        '<tr><td><code>s</code></td><td>Save snapshot to <code>inspection_results/</code> &amp; log CSV</td><td><code>+</code> / <code>-</code></td><td>Adjust confidence threshold live (0.10 to 0.90)</td></tr>'
        '</tbody></table>'
        '<h3>9.2&nbsp; Operator Action Guide (What To Do When Alerts Appear)</h3>'
        '<table class="grid">'
        '<thead><tr><th style="width:46mm">What You See on Screen</th><th style="width:52mm">What It Means</th><th>What You Should Do</th></tr></thead>'
        '<tbody>'
        '<tr><td><span class="badge b-pass">PASSED (12.0L)</span></td>'
        '<td>Crate has the exact 12.0 L pouch count and single milk variety.</td>'
        '<td>Let the crate continue to dispatch normally.</td></tr>'
        '<tr><td><span class="badge b-err">UNDERFILLED</span><br><span style="font-size:7.3pt;color:#64748b">e.g., 21 / 24 pouches</span></td>'
        '<td>Crate is missing one or more pouches.</td>'
        '<td>Pull the crate aside or top up the missing pouches before dispatch.</td></tr>'
        '<tr><td><span class="badge b-warn">OVERFILLED</span><br><span style="font-size:7.3pt;color:#64748b">e.g., 25 / 24 pouches</span></td>'
        '<td>Extra pouch(es) detected inside the crate.</td>'
        '<td>Remove the extra pouch(es) to prevent pouch puncture when crates are stacked.</td></tr>'
        '<tr><td><span class="badge b-err">MIXED / MISMATCH</span></td>'
        '<td>Two different milk varieties are mixed in the same crate.</td>'
        '<td>Remove the mismatched pouch(es) and place them in the matching crate.</td></tr>'
        '<tr><td><span class="badge b-warn">Camera feed paused / standby</span></td>'
        '<td>Network connection to the overhead CCTV camera dropped or camera is off.</td>'
        '<td>Check CCTV power and Ethernet cable. Wait a few seconds for auto-reconnect, or check <i>Settings &amp; Diagnostics</i>.</td></tr>'
        '<tr><td><span class="badge b-err">Persistence degraded</span><br><span style="font-size:7.3pt;color:#991b1b">Red top banner</span></td>'
        '<td>Storage disk is full or the audit database needs urgent maintenance.</td>'
        '<td><b>Stop the conveyor belt immediately</b> so crates are not missed, and call technical support.</td></tr>'
        '<tr><td><span class="badge b-err">Vision pipeline error</span></td>'
        '<td>GPU or AI inference engine hit an error and is attempting recovery.</td>'
        '<td>Wait 10&ndash;15 seconds for self-recovery. If the red banner remains, notify engineering support.</td></tr>'
        '</tbody></table>'
        '<div class="tip"><b>End-of-Shift Checklist:</b> (1) Check <i>Audit Log</i> and click <b>Export shift CSV</b> for your records. '
        '(2) If starting a new counting shift manually, click <b>Reset shift counters</b> on <i>Live Operations</i>. '
        '(3) Click <b>Lock</b> in the top-right corner before leaving the console.</div>'
    )
    pages.append(page(p10, n=10))

    doc = (
        "<!doctype html><html><head><meta charset='utf-8'>"
        "<title>Aavin Vision AI - Operator User Manual</title>"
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
