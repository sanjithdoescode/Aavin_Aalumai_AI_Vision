#!/usr/bin/env python3
"""Builds the Aavin Aalumai CCTV & Network Deployment Specification PDF.

Usage:  python3 build.py
Output: Aavin_Aalumai_CCTV_Network_Spec.pdf (written beside this script)
"""

import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
OUT_PDF = os.path.join(HERE, "Aavin_Aalumai_CCTV_Network_Spec.pdf")
OUT_HTML = os.path.join(HERE, "spec.html")
LOGO = os.path.join(ROOT, "web_dashboard", "frontend", "src", "assets", "aavin_aalumai_logo.jpg")

DOC_REF = "AA-CCTV-NET-001"
REV = "1.0"
DATE = "18 November 2026"
TOTAL_PAGES = 11

CSS = """
@page { size: A4; margin: 0; }
* { box-sizing: border-box; }
html, body { margin: 0; padding: 0; }
body {
  font-family: "Liberation Sans", "DejaVu Sans", Arial, sans-serif;
  color: #1a2027; font-size: 9.3pt; line-height: 1.42;
  -webkit-print-color-adjust: exact; print-color-adjust: exact;
}
.page {
  width: 210mm; height: 297mm; padding: 13mm 15mm 15mm 15mm;
  position: relative; page-break-after: always; overflow: hidden; background: #fff;
}
.page:last-child { page-break-after: auto; }
.ph {
  display: flex; justify-content: space-between; align-items: baseline;
  border-bottom: 1.2px solid #0b5a7a; padding-bottom: 2.1mm; margin-bottom: 5.5mm;
  font-size: 7.2pt; letter-spacing: .09em; text-transform: uppercase; color: #5c6e7b;
}
.pf {
  position: absolute; left: 15mm; right: 15mm; bottom: 8mm;
  border-top: 1px solid #d5dee5; padding-top: 1.8mm;
  font-size: 7.1pt; color: #8194a1; display: flex; justify-content: space-between;
}
h2 {
  font-size: 12.6pt; color: #0b5a7a; margin: 0 0 3.2mm 0;
  display: flex; align-items: baseline; gap: 2.6mm; line-height: 1.15;
}
h2 .num {
  font-size: 9pt; font-weight: 700; color: #fff; background: #0b5a7a;
  border-radius: 1.2mm; padding: .7mm 2mm; letter-spacing: .03em;
}
h3 {
  font-size: 8.4pt; text-transform: uppercase; letter-spacing: .07em;
  color: #0b5a7a; margin: 3.7mm 0 1.6mm 0;
}
p { margin: 0 0 2.1mm 0; }
ul, ol { margin: 0 0 2.6mm 0; padding-left: 5mm; }
li { margin-bottom: 1.05mm; }
table { width: 100%; border-collapse: collapse; font-size: 7.9pt; margin-bottom: 3.2mm; }
th {
  background: #0b5a7a; color: #fff; text-align: left; padding: 1.7mm 2mm;
  font-weight: 600; font-size: 7.5pt; letter-spacing: .02em;
}
td { padding: 1.35mm 2mm; border-bottom: .6px solid #e3eaef; vertical-align: top; }
tbody tr:nth-child(even) td { background: #f6f9fb; }
td.grp {
  background: #e8f1f6 !important; color: #0b5a7a; font-weight: 700;
  font-size: 7.3pt; text-transform: uppercase; letter-spacing: .06em;
}
table.grid td, table.grid th { border: .6px solid #d5dee5; }
table.grid tbody tr:nth-child(even) td { background: #f6f9fb; }
.note {
  background: #f1f7fa; border-left: 2.6px solid #0b5a7a;
  padding: 2.4mm 3mm; margin: 0 0 3mm 0; font-size: 8.4pt;
}
.warn {
  background: #fdf1f0; border-left: 2.6px solid #b3261e;
  padding: 2.4mm 3mm; margin: 0 0 3mm 0; font-size: 8.4pt;
}
.note b, .warn b { color: #0b5a7a; }
.warn b { color: #b3261e; }
pre {
  background: #f5f7f9; border: .6px solid #dde5ea; border-left: 2.6px solid #0b5a7a;
  padding: 2.3mm 3mm; font-family: "DejaVu Sans Mono", monospace;
  font-size: 7.1pt; line-height: 1.52; margin: 0 0 3mm 0; white-space: pre-wrap;
}
code {
  font-family: "DejaVu Sans Mono", monospace; font-size: 7.6pt;
  background: #eef3f6; padding: .3mm 1mm; border-radius: .8mm;
}
.small { font-size: 8.2pt; color: #4a5c69; }
.muted { color: #7a8b98; }
.tick { text-align: center; width: 12mm; }
.ok { color: #1e6b3a; font-weight: 700; }
.bad { color: #b3261e; }
table.dense { font-size: 7.5pt; }
table.dense th { padding: 1.4mm 2mm; font-size: 7.3pt; }
table.dense td { padding: .92mm 2mm; }
table.dense td.grp { padding: .95mm 2mm; font-size: 7.1pt; }
table.dense tbody tr:nth-child(even) td { background: #f6f9fb; }
.contents { display: flex; gap: 9mm; margin-top: 6mm; font-size: 8.2pt; }
.contents div { flex: 1; }
.contents .ct {
  font-size: 6.9pt; letter-spacing: .09em; text-transform: uppercase;
  color: #8194a1; border-bottom: .8px solid #d5dee5; padding-bottom: 1.2mm;
  margin-bottom: 1.8mm;
}
.contents p { margin: 0 0 1.5mm 0; color: #344854; }
.contents span { color: #0b5a7a; font-weight: 700; display: inline-block; width: 6mm; }
"""

COVER_CSS = """
.cover { padding: 0; }
.band { height: 7mm; background: #0b5a7a; }
.cover-inner { padding: 22mm 20mm 0 20mm; }
.cover img { width: 34mm; height: 34mm; object-fit: contain; }
.kicker {
  font-size: 8.6pt; letter-spacing: .22em; text-transform: uppercase;
  color: #0b5a7a; font-weight: 700; margin-top: 9mm;
}
h1 {
  font-size: 27pt; line-height: 1.1; margin: 2.5mm 0 0 0;
  color: #12262f; letter-spacing: -.01em;
}
.sub {
  font-size: 12pt; color: #4a5c69; margin-top: 3.5mm; line-height: 1.35;
}
.rule { height: 1.4px; background: #0b5a7a; width: 42mm; margin: 7mm 0 7mm 0; }
.meta { width: 100%; border-collapse: collapse; font-size: 8.6pt; margin-top: 0; }
.meta td { border: none; padding: 1.1mm 0; border-bottom: .6px solid #e3eaef; }
.meta td:first-child {
  color: #6b7d8a; width: 38mm; text-transform: uppercase;
  font-size: 7.3pt; letter-spacing: .07em; padding-top: 1.5mm;
}
.meta tbody tr:nth-child(even) td { background: transparent; }
.tiles { display: flex; gap: 3mm; margin-top: 8mm; }
.tile {
  flex: 1; border: .8px solid #cfe0e9; border-top: 2.6px solid #0b5a7a;
  padding: 3.2mm 3mm; background: #f7fbfd;
}
.tile .n { font-size: 17pt; font-weight: 700; color: #0b5a7a; line-height: 1; }
.tile .l {
  font-size: 6.9pt; text-transform: uppercase; letter-spacing: .07em;
  color: #5c6e7b; margin-top: 1.8mm; line-height: 1.3;
}
"""


def page(body, header="Aavin Aalumai &middot; CCTV &amp; Network Deployment Specification", n=0, first=False):
    if first:
        inner = '<div class="page cover">' + body + "</div>"
        return inner
    head = (
        '<div class="ph"><div>' + header + "</div><div>" + DOC_REF + " &middot; Rev " + REV + '</div></div>'
    )
    foot = (
        '<div class="pf"><div>' + DOC_REF + " &middot; Rev " + REV + " &middot; " + DATE +
        '</div><div>Page ' + str(n) + " of " + str(TOTAL_PAGES) + "</div></div>"
    )
    return '<div class="page">' + head + body + foot + "</div>"


TOPO_SVG = """
<svg viewBox="0 0 1000 300" width="100%" style="display:block;margin:0 0 2mm 0">
  <defs>
    <marker id="a" markerWidth="9" markerHeight="9" refX="8" refY="4.5" orient="auto">
      <path d="M0,0 L9,4.5 L0,9 z" fill="#0b5a7a"/>
    </marker>
    <marker id="ag" markerWidth="9" markerHeight="9" refX="8" refY="4.5" orient="auto">
      <path d="M0,0 L9,4.5 L0,9 z" fill="#8194a1"/>
    </marker>
  </defs>

  <rect x="8" y="60" width="196" height="185" rx="4" fill="#f7fbfd" stroke="#0b5a7a" stroke-width="1.6"/>
  <text x="106" y="88" text-anchor="middle" font-size="17" font-weight="700" fill="#0b5a7a">20 IP CAMERAS</text>
  <text x="106" y="110" text-anchor="middle" font-size="13" fill="#4a5c69">Fixed, PoE, 1080p</text>
  <text x="106" y="128" text-anchor="middle" font-size="13" fill="#4a5c69">192.168.50.11 - .30</text>
  <g font-size="12" fill="#5c6e7b" text-anchor="middle">
    <text x="106" y="163">CAM-01</text>
    <text x="106" y="181">CAM-02</text>
    <text x="106" y="199">CAM-03</text>
    <text x="106" y="217">...</text>
    <text x="106" y="235">CAM-20</text>
  </g>

  <rect x="352" y="55" width="236" height="200" rx="4" fill="#0b5a7a" stroke="#08445c" stroke-width="1.6"/>
  <text x="470" y="88" text-anchor="middle" font-size="16" font-weight="700" fill="#ffffff">MANAGED PoE+ SWITCH</text>
  <text x="470" y="110" text-anchor="middle" font-size="12.5" fill="#cfe4ee">24 ports &middot; 370 W budget</text>
  <text x="470" y="130" text-anchor="middle" font-size="12.5" fill="#cfe4ee">VLAN 50 &mdash; AAVIN-CAM</text>
  <line x1="368" y1="146" x2="572" y2="146" stroke="#3d7d99" stroke-width="1"/>
  <text x="470" y="167" text-anchor="middle" font-size="12" fill="#cfe4ee">P1-P20 &rarr; cameras (access)</text>
  <text x="470" y="186" text-anchor="middle" font-size="12" fill="#cfe4ee">P21 &rarr; server (access)</text>
  <text x="470" y="205" text-anchor="middle" font-size="12" fill="#cfe4ee">P22 &rarr; office (trunk)</text>
  <text x="470" y="224" text-anchor="middle" font-size="12" fill="#9dc4d6">P23-P24 &rarr; spare</text>
  <text x="470" y="243" text-anchor="middle" font-size="11.5" fill="#9dc4d6">SVI 192.168.50.1 &middot; mgmt 192.168.1.250</text>

  <rect x="742" y="25" width="250" height="122" rx="4" fill="#f1f7fa" stroke="#0b5a7a" stroke-width="1.6"/>
  <text x="867" y="52" text-anchor="middle" font-size="16" font-weight="700" fill="#0b5a7a">AAVIN AALUMAI SERVER</text>
  <text x="867" y="74" text-anchor="middle" font-size="12.5" fill="#4a5c69">Camera NIC (dedicated)</text>
  <text x="867" y="94" text-anchor="middle" font-size="14" font-weight="700" fill="#12262f">192.168.50.10/24</text>
  <text x="867" y="114" text-anchor="middle" font-size="12" fill="#b3261e">No default gateway</text>
  <text x="867" y="134" text-anchor="middle" font-size="12" fill="#4a5c69">Pulls 20 RTSP streams</text>

  <rect x="742" y="196" width="250" height="94" rx="4" fill="#ffffff" stroke="#8194a1" stroke-width="1.4" stroke-dasharray="5 4"/>
  <text x="867" y="222" text-anchor="middle" font-size="14.5" font-weight="700" fill="#4a5c69">OFFICE LAN &middot; VLAN 10</text>
  <text x="867" y="242" text-anchor="middle" font-size="12" fill="#6b7d8a">192.168.1.0/24</text>
  <text x="867" y="262" text-anchor="middle" font-size="12" fill="#6b7d8a">Admin access to cameras only</text>
  <text x="867" y="280" text-anchor="middle" font-size="11.5" fill="#8194a1">No camera traffic routed here</text>

  <line x1="206" y1="120" x2="348" y2="120" stroke="#0b5a7a" stroke-width="2" marker-end="url(#a)"/>
  <line x1="206" y1="210" x2="348" y2="210" stroke="#0b5a7a" stroke-width="2" marker-end="url(#a)"/>
  <text x="277" y="150" text-anchor="middle" font-size="12" font-weight="700" fill="#0b5a7a">PoE + data</text>
  <text x="277" y="168" text-anchor="middle" font-size="11.5" fill="#5c6e7b">Cat6, &le; 90 m</text>

  <line x1="590" y1="112" x2="738" y2="86" stroke="#0b5a7a" stroke-width="2.4" marker-end="url(#a)"/>
  <text x="664" y="82" text-anchor="middle" font-size="12" font-weight="700" fill="#0b5a7a">1 GbE uplink</text>
  <text x="664" y="100" text-anchor="middle" font-size="11.5" fill="#5c6e7b">~95 Mbps peak</text>

  <line x1="590" y1="205" x2="738" y2="238" stroke="#8194a1" stroke-width="1.6" stroke-dasharray="5 4" marker-end="url(#ag)"/>
  <text x="664" y="212" text-anchor="middle" font-size="11.5" fill="#6b7d8a">trunk (mgmt only)</text>
</svg>
"""


def build():
    p = []

    # ---------------- Page 1: cover ----------------
    cover = (
        '<div class="band"></div>'
        '<div class="cover-inner">'
        '<img src="' + os.path.relpath(LOGO, HERE) + '" alt="Aavin Aalumai">'
        '<div class="kicker">Aavin Aalumai</div>'
        "<h1>CCTV &amp; Network<br>Deployment Specification</h1>"
        '<div class="sub">Installation of 20 fixed IP cameras and delivery of<br>'
        '20 verified RTSP endpoints to the Aavin Aalumai server.</div>'
        '<div class="rule"></div>'
        '<table class="meta">'
        "<tr><td>Document</td><td>" + DOC_REF + "</td></tr>"
        "<tr><td>Revision</td><td>" + REV + " (first issue)</td></tr>"
        "<tr><td>Date</td><td>" + DATE + "</td></tr>"
        "<tr><td>Issued to</td><td>CCTV &amp; Network Contractor &mdash; ..................................................................</td></tr>"
        "<tr><td>Issued by</td><td>Aavin Aalumai Project Team &mdash; ....................................................</td></tr>"
        "<tr><td>Site</td><td>..............................................................................................................</td></tr>"
        "</table>"
        '<div class="tiles">'
        '<div class="tile"><div class="n">20</div><div class="l">Cameras<br>2 streams each</div></div>'
        '<div class="tile"><div class="n">1</div><div class="l">Managed PoE+ switch<br>1 GbE uplink</div></div>'
        '<div class="tile"><div class="n">95</div><div class="l">Mbps peak<br>worst case</div></div>'
        '<div class="tile"><div class="n">24/7</div><div class="l">Continuous<br>ingest</div></div>'
        "</div>"
        '<div class="note" style="margin-top:9mm"><b>Read this first.</b> The server, its operating system and the '
        'Aavin Aalumai vision software are already provisioned and are <b>outside your scope</b>. Your job ends when '
        'the 20 camera streams in &sect;8 are proven working from the server, as tested in &sect;10.</div>'

        '<div class="contents">'
        "<div><div class='ct'>Part A &middot; What to build</div>"
        "<p><span>1</span>Scope and responsibility</p>"
        "<p><span>2</span>Site topology and addressing</p>"
        "<p><span>3</span>Switch, PoE and cabling</p>"
        "<p><span>4</span>Camera placement and mounting</p>"
        "<p><span>5</span>Per-camera configuration</p>"
        "</div>"
        "<div><div class='ct'>Part B &middot; How to prove it</div>"
        "<p><span>6</span>Streams and bandwidth budget</p>"
        "<p><span>7</span>RTSP endpoint contract</p>"
        "<p><span>8</span>IP / MAC / port worksheet</p>"
        "<p><span>9</span>Network security and firewall</p>"
        "<p><span>10</span>Acceptance testing</p>"
        "</div>"
        "<div><div class='ct'>Part C &middot; Close-out</div>"
        "<p><span>11</span>Deliverables at handover</p>"
        "<p><span>12</span>Prohibited configurations</p>"
        "<p><span>13</span>Sign-off</p>"
        "<p style='color:#8194a1;margin-top:3mm;font-size:7.6pt'>Sections 12 and 13 are contractual: read them "
        "before you price the job.</p>"
        "</div>"
        "</div>"
        "</div>"
    )
    p.append(page(cover, first=True))

    # ---------------- Page 2: scope ----------------
    body = (
        '<h2><span class="num">1</span>Scope and responsibility</h2>'
        "<p>Aavin Aalumai analyses live video from 20 fixed cameras. This document specifies everything required to "
        "install those cameras and deliver 20 verified RTSP endpoints to the Aavin Aalumai server over a dedicated "
        "camera network.</p>"

        '<h3>1.1&nbsp; In scope &mdash; your responsibility</h3>'
        "<ul>"
        "<li>Supply, mount, aim and commission <b>20 fixed IP cameras</b>.</li>"
        "<li>Supply and configure <b>one managed PoE+ switch</b> and the dedicated camera VLAN.</li>"
        "<li>Provide all <b>structured cabling</b>, patch panel, rack mounting and labelling.</li>"
        "<li>Assign static addressing and configure both video streams, NTP, users and security settings (&sect;5).</li>"
        "<li>Deliver the network isolation and firewall rules in &sect;9.</li>"
        "<li>Prove the installation by the acceptance tests in &sect;10 and hand over the deliverables in &sect;11.</li>"
        "</ul>"

        '<h3>1.2&nbsp; Out of scope</h3>'
        "<ul>"
        "<li>The Aavin Aalumai server: hardware, GPU, operating system, drivers, and the vision application.</li>"
        "<li><b>All video recording.</b> The server records every camera itself. Do not install an NVR or DVR.</li>"
        "<li>Office LAN changes beyond adding one uplink port on the core switch.</li>"
        "</ul>"

        '<h3>1.3&nbsp; Requirement language</h3>'
        '<p><b>MUST</b> indicates a mandatory requirement. Any deviation requires written approval from the Aavin '
        "Aalumai project team <i>before</i> installation. Items marked <b>MUST NOT</b> in &sect;12 will cause the "
        "server to fail and must not be negotiated.</p>"

        '<h3>1.4&nbsp; Why the requirements are strict</h3>'
        "<p>The server does not watch these cameras like a person does. It pulls each stream as a machine, "
        "continuously, 24 hours a day, and runs detection on the frames. Settings that are perfectly acceptable for "
        "human viewing &mdash; variable bitrate, smart codecs, motion-triggered GOPs, tokenised URLs &mdash; break "
        "machine ingest. The configuration in &sect;5 is the subset that is known to work.</p>"

        '<div class="warn"><b>Two failure modes to avoid above all others:</b><br>'
        "1. <b>Smart codec / H.265+ left enabled.</b> It produces long, unpredictable GOPs and the stream stalls or "
        "drifts out of sync in the decoder.<br>"
        "2. <b>Cameras left on DHCP or given the office gateway.</b> An address change silently kills a stream, and a "
        "gateway lets the cameras reach the internet.</div>"

        '<h3>1.5&nbsp; Programme</h3>'
        '<table class="grid">'
        "<thead><tr><th style='width:38mm'>Stage</th><th>Activity</th><th style='width:34mm'>Output</th></tr></thead><tbody>"
        "<tr><td>1</td><td>Site survey, camera positions agreed with the Aavin Aalumai team, cable routes confirmed</td><td>Marked-up floor plan</td></tr>"
        "<tr><td>2</td><td>Switch, cabling, patch panel and rack installed and certified</td><td>Cable test report</td></tr>"
        "<tr><td>3</td><td>Cameras mounted and aimed; view approved by the Aavin Aalumai team</td><td>One still per camera</td></tr>"
        "<tr><td>4</td><td>Addressing, streams, NTP, credentials and security configured (&sect;5, &sect;9)</td><td>IP plan complete</td></tr>"
        "<tr><td>5</td><td>Acceptance testing (&sect;10) with the server team present</td><td>Signed test report</td></tr>"
        "<tr><td>6</td><td>Handover of deliverables (&sect;11)</td><td>Handover pack</td></tr>"
        "</tbody></table>"

        '<div class="note"><b>Coordination.</b> Stages 1, 3 and 5 require the Aavin Aalumai team on site or on call. '
        "Do not fix cameras permanently, or sign off acceptance, without their confirmation.</div>"
    )
    p.append(page(body, n=2))

    # ---------------- Page 3: topology + addressing ----------------
    body = (
        '<h2><span class="num">2</span>Site topology and addressing</h2>'
        "<p>All 20 cameras connect to a <b>dedicated managed PoE+ switch</b>. That switch reaches the server through "
        "<b>one uplink</b> into a <b>dedicated network interface</b> on the server. The camera network is separate "
        "from the office LAN and has no path to the internet.</p>"
        + TOPO_SVG +
        '<h3>2.1&nbsp; Addressing plan</h3>'
        '<table class="grid">'
        "<thead><tr><th style='width:15mm'>VLAN</th><th>Purpose</th><th style='width:36mm'>Subnet</th>"
        "<th style='width:30mm'>Gateway</th></tr></thead><tbody>"
        "<tr><td>10</td><td>Office LAN &mdash; unchanged, existing equipment</td><td>192.168.1.0/24</td><td>192.168.1.1</td></tr>"
        "<tr><td>50</td><td><b>AAVIN-CAM</b> &mdash; camera fleet (all 20 cameras)</td><td>192.168.50.0/24</td><td>192.168.50.1 *</td></tr>"
        "<tr><td>10</td><td>Switch management interface, reached from the office LAN</td><td>192.168.1.250/24</td><td>192.168.1.1</td></tr>"
        "<tr><td>50</td><td><b>Server camera NIC</b> &mdash; dedicated port, nothing else</td><td>192.168.50.10/24</td><td>none</td></tr>"
        "<tr><td>50</td><td>Cameras CAM-01 to CAM-20</td><td>192.168.50.11&ndash;.30</td><td>192.168.50.1 *</td></tr>"
        "<tr><td>50</td><td>Reserved for spares and future cameras</td><td>192.168.50.31&ndash;.49</td><td>&mdash;</td></tr>"
        "</tbody></table>"
        '<p class="small">* 192.168.50.1 is the switch SVI. It must <b>not</b> be routed to the office LAN or the internet. '
        "Cameras must have no working route off the camera VLAN.</p>"

        '<h3>2.2&nbsp; Rules for the server connection</h3>'
        "<ul>"
        "<li>The server&rsquo;s camera NIC MUST be a dedicated port. Do not share it with the office LAN.</li>"
        "<li>The camera NIC MUST be configured <b>192.168.50.10/24</b>.</li>"
        "<li>The camera NIC MUST have <b>no default gateway and no DNS</b>. The Aavin Aalumai team configures this; "
        "you must confirm it is done and that it survives a reboot.</li>"
        "<li>The link MUST negotiate at <b>1 GbE full duplex</b> minimum. 2.5 GbE is preferred if the switch supports it.</li>"
        "<li>Frame size MUST remain <b>1500 bytes (MTU)</b>. Do not enable jumbo frames &mdash; they are not needed and "
        "break RTSP on some cameras.</li>"
        "<li>Provide the server a <b>second, separate uplink to the office LAN</b> for remote administration of the "
        "Aavin Aalumai application. That traffic must not traverse the camera switch.</li>"
        "</ul>"

        '<div class="note"><b>Time source.</b> Every camera MUST synchronise its clock to <b>192.168.50.10</b> over '
        "NTP (UDP 123). The server provides this service. Synchronised timestamps are mandatory: without them, "
        "events from different cameras cannot be correlated, and footage cannot be used as evidence.</div>"

        '<h3>2.3&nbsp; Bringing cameras onto the network</h3>'
        "<p>Cameras ship on a vendor default address and often a default password. Configure each camera "
        "<b>individually</b> from a laptop on a temporary port &mdash; set the final static address, the streams and "
        "the credentials &mdash; then connect it to its assigned switch port. Do not bulk-commission on the live "
        "VLAN, and do not leave a camera on its default address even temporarily.</p>"
        '<p class="small">Before acceptance, confirm that no two devices share an address on 192.168.50.0/24. A '
        "duplicate IP causes intermittent stream failures that are expensive to diagnose after handover.</p>"
    )
    p.append(page(body, n=3))

    # ---------------- Page 4: switch, cabling, placement ----------------
    body = (
        '<h2><span class="num">3</span>Switch, PoE and cabling</h2>'
        '<h3>3.1&nbsp; Switch requirements</h3>'
        '<table class="grid dense">'
        "<thead><tr><th style='width:34mm'>Item</th><th>Requirement</th></tr></thead><tbody>"
        "<tr><td>Type</td><td><b>Managed</b> Layer 2+ switch. Unmanaged switches are not acceptable &mdash; VLANs and port counters are required.</td></tr>"
        "<tr><td>Ports</td><td>24 &times; 10/100/1000BASE-T, of which <b>at least 20 are PoE+</b>.</td></tr>"
        "<tr><td>PoE standard</td><td>IEEE 802.3af/at, auto-negotiated per port.</td></tr>"
        "<tr><td>PoE budget</td><td><b>&ge; 370 W total.</b> 20 cameras &times; 12 W = 240 W &mdash; do not size to the bare minimum.</td></tr>"
        "<tr><td>Uplinks</td><td>&ge; 2 additional 1 GbE ports (one to server, one to office core).</td></tr>"
        "<tr><td>Management</td><td>Web or CLI; 802.1Q VLANs; per-port counters and error statistics; syslog.</td></tr>"
        "<tr><td>Protection</td><td>Storm control, loop protection and port isolation enabled. IGMP snooping not required.</td></tr>"
        "<tr><td>Mounting and power</td><td>19-inch rack, 1U, free front-to-back airflow. Powered from the same UPS as the server.</td></tr>"
        "</tbody></table>"

        '<h3>3.2&nbsp; Port allocation</h3>'
        '<table class="grid dense">'
        "<thead><tr><th style='width:26mm'>Port(s)</th><th>Function</th><th style='width:40mm'>VLAN / mode</th></tr></thead><tbody>"
        "<tr><td>1 &ndash; 20</td><td>CAM-01 to CAM-20, one camera per port, PoE+ enabled</td><td>50, access</td></tr>"
        "<tr><td>21</td><td>Uplink to server camera NIC</td><td>50, access</td></tr>"
        "<tr><td>22</td><td>Uplink to office core switch</td><td>50 tagged, 10 untagged</td></tr>"
        "<tr><td>23 &ndash; 24</td><td>Spare, PoE+</td><td>50, access</td></tr>"
        "</tbody></table>"

        '<h3>3.3&nbsp; Cabling</h3>'
        "<ul>"
        "<li><b>Cat6 U/UTP, solid bare copper.</b> CCA (copper-clad aluminium) is not acceptable for PoE.</li>"
        "<li>Maximum permanent link <b>90 m</b> plus 10 m of patch leads. No exceptions, no repeaters.</li>"
        "<li>One direct run per camera: patch panel &rarr; outlet &rarr; camera. <b>No daisy-chaining</b> and no "
        "intermediate switches between camera and core switch.</li>"
        "<li>Outdoor or wet areas: gel-filled outdoor Cat6 in conduit, plus inline surge protection at the building entry.</li>"
        "<li>Route in dedicated conduit or tray. Never share with mains cabling.</li>"
        "<li>Every run tested with a cable certifier. Report length, wire map and pass/fail for all 20 runs.</li>"
        "<li>Label <b>both ends</b> with the camera ID (CAM-01 &hellip; CAM-20), matching the &sect;8 worksheet.</li>"
        "</ul>"

        '<h3>3.4&nbsp; Surge and earthing</h3>'
        "<p>Outdoor cables and runs longer than 50 m MUST have surge protection on the switch side. All camera "
        "mountings, poles and switchgear MUST be bonded to site earth. Lightning damage to a PoE switch is a "
        "foreseeable event, not an accident.</p>"

        '<h3>3.5&nbsp; Rack, environment and resilience</h3>'
        '<table class="grid dense">'
        "<thead><tr><th style='width:34mm'>Item</th><th>Requirement</th></tr></thead><tbody>"
        "<tr><td>Location</td><td>Enclosed rack in a ventilated, dust-controlled area. Not a production floor, not an open shelf.</td></tr>"
        "<tr><td>Temperature</td><td>Below 40&nbsp;&deg;C at the switch inlet under full PoE load. Measure it in a dairy environment, do not assume.</td></tr>"
        "<tr><td>Dust and moisture</td><td>Serviceable filters. No steam, washdown spray or condensation path onto the switch.</td></tr>"
        "<tr><td>Power</td><td>Switch and server on the same UPS; the camera network must survive a mains blip.</td></tr>"
        "<tr><td>Cable management</td><td>Patch leads dressed, labelled and strain-relieved.</td></tr>"
        "<tr><td>Spares</td><td>Four switch ports and one spare camera left unconfigured.</td></tr>"
        "<tr><td>Config backup</td><td>Switch configuration exported after commissioning and after any change (D4).</td></tr>"
        "</tbody></table>"
    )
    p.append(page(body, n=4))

    # ---------------- Page 5: placement ----------------
    body = (
        '<h2><span class="num">4</span>Camera placement and mounting</h2>'
        '<p>Position determines whether the system works at all. The Aavin Aalumai team analyses what the camera '
        "sees, so a camera can be technically perfect and still useless if it is aimed badly.</p>"

        '<h3>4.1&nbsp; Non-negotiable</h3>'
        "<ul>"
        "<li><b>Fixed cameras only. No PTZ.</b> Pan, tilt or zoom in normal operation breaks tracking and "
        "calibration. A PTZ may be installed fixed and locked, but it MUST NOT move.</li>"
        "<li><b>No wireless cameras</b> and no Wi-Fi bridges. Wired Ethernet only.</li>"
        "<li>No domes with built-in auto-rotating privacy shutters.</li>"
        "</ul>"

        '<h3>4.2&nbsp; Mounting</h3>'
        '<table class="grid dense">'
        "<thead><tr><th style='width:38mm'>Parameter</th><th>Requirement</th></tr></thead><tbody>"
        "<tr><td>Height</td><td>2.5 &ndash; 3.0 m above finished floor, unless the zone requires otherwise.</td></tr>"
        "<tr><td>Downward tilt</td><td>15&deg; &ndash; 30&deg; from horizontal.</td></tr>"
        "<tr><td>Clearance</td><td>Keep 2 m clear in front of the lens &mdash; closer objects are washed out by IR.</td></tr>"
        "<tr><td>Mount surface</td><td>Rigid. No vibration, no ceiling tiles. Waterproof gland and drip loop on every outdoor connection.</td></tr>"
        "<tr><td>Enclosure rating</td><td><b>IP66 or better</b> for outdoor or washdown areas; <b>IK10</b> where exposed to impact.</td></tr>"
        "<tr><td>Lens choice</td><td>Fixed 2.8 mm for wide zones, 4 mm for corridors and gates. Choose so the whole "
        "zone fills the frame &mdash; do not cover extra floor for safety margin.</td></tr>"
        "</tbody></table>"

        '<h3>4.3&nbsp; Scene quality</h3>'
        "<ul>"
        "<li>No fans, AC units, lamps or cabling inside the field of view. Moving objects cause constant false events.</li>"
        "<li>Avoid windows, open doors and strong light sources. Where unavoidable, enable WDR and record it in &sect;8.</li>"
        "<li>Avoid glass between camera and zone (reflections, double images).</li>"
        "<li>Keep 1.5 m from other strong IR sources. Do not face two cameras at each other.</li>"
        "<li>Do not mount where the sun crosses the field of view at shift-change times.</li>"
        "<li>Keep at least 15 cm clearance for the IR ring; do not recess the lens.</li>"
        "</ul>"

        '<h3>4.4&nbsp; View approval</h3>'
        '<div class="note"><b>Mandatory.</b> Before permanent fixing, submit <b>one still image per camera</b> from the '
        "final mounting position, angle and lens. Approval of that image by the Aavin Aalumai team is a precondition "
        "for acceptance testing. A rejected view must be re-aimed and resubmitted &mdash; it fails the whole "
        "installation however well the network performs.</div>"

        '<h3>4.5&nbsp; Physical safety</h3>'
        "<p>Mountings MUST NOT obstruct exits, fire equipment, sprinklers, emergency lighting or statutory signage. "
        "Drilling and cabling must comply with site permits and the site&rsquo;s safe-working procedures.</p>"

        '<h3>4.6&nbsp; Self-check before you submit a view for approval</h3>'
        '<table class="grid dense">'
        "<thead><tr><th style='width:11mm'>Check</th><th>Confirm for every camera</th></tr></thead><tbody>"
        "<tr><td class='tick'>&#9744;</td><td>The whole assigned zone is inside the frame, with no more than 10% waste at the edges.</td></tr>"
        "<tr><td class='tick'>&#9744;</td><td>No fan, lamp, cable, door edge or reflection moving inside the field of view.</td></tr>"
        "<tr><td class='tick'>&#9744;</td><td>The subject is well lit and not silhouetted against a window or a doorway.</td></tr>"
        "<tr><td class='tick'>&#9744;</td><td>The image is level and not rotated. Vertical edges are vertical.</td></tr>"
        "<tr><td class='tick'>&#9744;</td><td>IR is checked at night (or with the lens covered) and does not bloom or hotspot.</td></tr>"
        "<tr><td class='tick'>&#9744;</td><td>The timestamp is legible and correct to the second against the server clock.</td></tr>"
        "<tr><td class='tick'>&#9744;</td><td>The camera ID and location on the worksheet match the physical position.</td></tr>"
        "<tr><td class='tick'>&#9744;</td><td>The still submitted for approval was taken from the final, fixed mounting.</td></tr>"
        "</tbody></table>"
    )
    p.append(page(body, n=5))

    # ---------------- Page 6: camera configuration ----------------
    body = (
        '<h2><span class="num">5</span>Per-camera configuration</h2>'
        "<p>Apply every row below to <b>all 20 cameras</b>. Where a camera firmware does not expose an option, record "
        "that in the worksheet.</p>"
        '<table class="grid dense">'
        "<thead><tr><th style='width:40mm'>Setting</th><th>Required value</th></tr></thead><tbody>"

        '<tr><td class="grp" colspan="2">Network</td></tr>'
        "<tr><td>IP address / mask</td><td><b>Static</b>, 192.168.50.x / 24, per the &sect;8 worksheet. <b>DHCP MUST be disabled.</b></td></tr>"
        "<tr><td>Gateway / DNS</td><td>192.168.50.1 only (switch SVI, no route off-VLAN). No external DNS servers.</td></tr>"
        "<tr><td>NTP server</td><td><b>192.168.50.10</b>, enabled, time zone IST (UTC+5:30)</td></tr>"
        "<tr><td>HTTP / RTSP port</td><td>HTTP 80 (configuration only) &middot; RTSP 554</td></tr>"
        "<tr><td>ONVIF</td><td>Enabled, Profile S. Keep WS-Discovery inside the camera VLAN.</td></tr>"
        "<tr><td>Concurrent RTSP sessions</td><td>Must allow <b>&ge; 3</b>. The server holds 2 per camera.</td></tr>"

        '<tr><td class="grp" colspan="2">Main stream &mdash; on-demand, high quality</td></tr>'
        "<tr><td>Codec</td><td>H.265 (HEVC), Main profile</td></tr>"
        "<tr><td>Resolution</td><td>1920 &times; 1080</td></tr>"
        "<tr><td>Frame rate / GOP</td><td>25 fps <b>fixed</b> (never &ldquo;auto&rdquo;), GOP fixed at 25 frames (1 s)</td></tr>"
        "<tr><td>Bitrate</td><td><b>CBR</b>, 4096 kbps &mdash; not VBR</td></tr>"
        "<tr><td>Audio</td><td><b>Disabled</b></td></tr>"

        '<tr><td class="grp" colspan="2">Sub stream &mdash; continuous, used for detection</td></tr>'
        "<tr><td>Codec</td><td>H.264 (AVC), Main profile</td></tr>"
        "<tr><td>Resolution</td><td>704 &times; 576 (D1) or 640 &times; 480</td></tr>"
        "<tr><td>Frame rate / GOP</td><td>10 fps <b>fixed</b>, GOP fixed at 10 &ndash; 20 frames</td></tr>"
        "<tr><td>Bitrate</td><td><b>CBR</b>, 768 kbps</td></tr>"
        "<tr><td>Audio / third stream</td><td><b>Disabled.</b> No third stream &mdash; it wastes session slots and bandwidth.</td></tr>"

        '<tr><td class="grp" colspan="2">Image</td></tr>'
        "<tr><td>WDR</td><td>Enabled where the scene has a bright background (doors, windows, loading bays)</td></tr>"
        "<tr><td>Day / night and IR</td><td>Auto. Verify IR switches on in low light and does not bloom or hotspot.</td></tr>"
        "<tr><td>Rotation / mirror / privacy mask</td><td>Rotation and mirror <b>disabled</b>. No privacy mask over any monitored zone.</td></tr>"
        "<tr><td>On-screen timestamp</td><td>Enabled, <b>DD-MM-YYYY HH:MM:SS</b>, 24-hour, top-left, legible</td></tr>"
        "<tr><td>Anti-flicker / image tuning</td><td>50 Hz. Sharpness, denoise and saturation at factory default.</td></tr>"

        '<tr><td class="grp" colspan="2">Security</td></tr>'
        "<tr><td>Accounts</td><td>Dedicated <b>aavin_ingest</b> account for the server (password per &sect;7.3). "
        "Change the admin password from factory default. Disable any guest account.</td></tr>"
        "<tr><td>Cloud / P2P / UPnP</td><td><b>Disabled</b> on every camera</td></tr>"
        "<tr><td>Telnet / SSH / FTP / port forwarding</td><td><b>Disabled.</b> No port forwarding, for any reason.</td></tr>"
        "<tr><td>On-camera SD recording</td><td><b>Disabled</b> &mdash; the server records</td></tr>"
        "<tr><td>Motion detection / alarms</td><td>Disabled. The server performs detection.</td></tr>"
        "<tr><td>Firmware</td><td>Latest stable at commissioning; version recorded per camera in the handover pack.</td></tr>"
        "</tbody></table>"

        '<div class="warn"><b>Do not enable:</b> H.265+ / H.264+ / &ldquo;smart codec&rdquo;, SVC / scalable video, '
        "ROI encoding, or any &ldquo;AI coding&rdquo; mode. These change the GOP structure per scene and the server "
        "decoder will stall or fall out of sync. If a camera enables such a mode by default, it MUST be turned off.</div>"
    )
    p.append(page(body, n=6))

    # ---------------- Page 7: streams + RTSP contract ----------------
    body = (
        '<h2><span class="num">6</span>Streams and bandwidth budget</h2>'
        '<table class="grid">'
        "<thead><tr><th>Stream</th><th>Codec</th><th style='width:24mm'>Resolution</th>"
        "<th style='width:16mm'>FPS</th><th style='width:24mm'>Bitrate</th>"
        "<th style='width:14mm'>Count</th><th style='width:24mm'>Subtotal</th></tr></thead><tbody>"
        "<tr><td>Main</td><td>H.265</td><td>1920&times;1080</td><td>25</td><td>4096 kbps CBR</td><td>20</td><td>80.0 Mbps</td></tr>"
        "<tr><td>Sub</td><td>H.264</td><td>704&times;576</td><td>10</td><td>768 kbps CBR</td><td>20</td><td>15.4 Mbps</td></tr>"
        "<tr><td colspan='6'><b>Worst case, all 40 streams active at once</b></td><td><b>95.4 Mbps</b></td></tr>"
        "</tbody></table>"
        '<p class="small">Typical operating load is <b>15&ndash;35 Mbps</b>: the 20 sub streams run continuously and up to '
        "6 main streams are opened on demand. The 1 GbE uplink therefore carries at most <b>~10%</b> of its capacity. "
        "Do not size the uplink on this headroom alone &mdash; keep 1 GbE minimum so a fault-finding session never "
        "starves the ingest.</p>"

        '<h2 style="margin-top:7mm"><span class="num">7</span>RTSP endpoint contract</h2>'
        "<p>The Aavin Aalumai server pulls video over <b>RTSP, TCP transport, port 554</b>. It does not use HTTP, "
        "MJPEG over HTTP, RTMP or vendor cloud services. The endpoint must satisfy all of the following.</p>"
        '<table class="grid">'
        "<thead><tr><th style='width:40mm'>Property</th><th>Requirement</th></tr></thead><tbody>"
        "<tr><td>Transport</td><td>RTSP over TCP. UDP-only streams are not acceptable.</td></tr>"
        "<tr><td>URL stability</td><td><b>The URL must be fixed and permanent.</b> It must not contain a session "
        "token, a generated code, an expiry value or a channel handle that changes on reboot.</td></tr>"
        "<tr><td>Authentication</td><td>Basic or Digest. Prefer Digest where the camera supports it.</td></tr>"
        "<tr><td>Paths</td><td>Separate, documented paths for main and sub streams.</td></tr>"
        "<tr><td>Behaviour after reboot</td><td>Streams must be available again within 60 s of power restoration "
        "with no manual intervention.</td></tr>"
        "</tbody></table>"

        '<h3>7.1&nbsp; URL format to be documented for each camera</h3>'
        "<pre>main:  rtsp://aavin_ingest:&lt;password&gt;@&lt;camera-ip&gt;:554/&lt;main-path&gt;\n"
        "sub:   rtsp://aavin_ingest:&lt;password&gt;@&lt;camera-ip&gt;:554/&lt;sub-path&gt;\n\n"
        "example:  rtsp://aavin_ingest:PASSWORD@192.168.50.11:554/Streaming/Channels/101\n"
        "          rtsp://aavin_ingest:PASSWORD@192.168.50.11:554/Streaming/Channels/102</pre>"
        '<p class="small">Exact paths differ by vendor and model. You must supply the exact, tested URL for both '
        "streams of every camera. A URL that works once is not proof &mdash; it must survive a camera reboot.</p>"

        '<h3>7.2&nbsp; Character restrictions on credentials</h3>'
        "<div class=\"warn\"><b>Use letters and digits only.</b> Many cameras mangle passwords containing "
        "<code>@ : / ? # % &amp;</code> when the value is placed inline in an RTSP URL, and the result is an "
        "authentication failure that is very hard to diagnose. The password will be at least 16 characters, "
        "mixed case plus digits, with <b>no symbols</b>.</div>"

        '<h3>7.3&nbsp; Credentials</h3>'
        "<ul>"
        "<li>One dedicated account, <b>aavin_ingest</b>, created identically on all 20 cameras.</li>"
        "<li>Read-only / live-view rights only. No configuration, no PTZ, no recording rights.</li>"
        "<li>Password issued separately, in a sealed envelope, at handover. Never send it by email or chat.</li>"
        "<li>The admin password on every camera must be changed from the factory default.</li>"
        "</ul>"

        '<div class="note"><b>Verification.</b> At handover the server team will pull all 40 URLs. Any camera whose '
        "URL fails, or whose password fails, will be rejected and the camera returns to you for correction.</div>"
    )
    p.append(page(body, n=7))

    # ---------------- Page 8: worksheet ----------------
    rows = []
    for i in range(1, 21):
        ip = "192.168.50." + str(10 + i)
        rows.append(
            "<tr><td><b>CAM-%02d</b></td><td>%s</td><td></td><td></td><td>%s</td><td>%d</td>"
            "<td class='tick'>&#9744;</td><td class='tick'>&#9744;</td><td></td></tr>"
            % (i, "", ip, i)
        )
    worksheet = (
        '<h2><span class="num">8</span>IP / MAC / port worksheet</h2>'
        "<p>Complete this sheet during commissioning and submit it as part of the handover (&sect;11). CAM ID and IP "
        "are fixed and must not be changed. Port refers to the switch port. The two boxes are the server team&rsquo;s "
        "tick boxes for main and sub stream verification &mdash; leave them unticked.</p>"
        '<table class="grid" style="font-size:7.3pt">'
        "<thead><tr><th style='width:17mm'>CAM ID</th><th style='width:44mm'>Location / zone</th>"
        "<th>Model &amp; serial</th><th style='width:30mm'>MAC address</th>"
        "<th style='width:27mm'>IP address</th><th style='width:11mm'>Port</th>"
        "<th class='tick'>Main</th><th class='tick'>Sub</th><th style='width:30mm'>Remarks</th></tr></thead><tbody>"
        + "".join(rows) +
        "</tbody></table>"
        '<h3>8.1&nbsp; Site-wide details</h3>'
        '<table class="grid">'
        "<thead><tr><th style='width:44mm'>Item</th><th>Detail</th></tr></thead><tbody>"
        "<tr><td>Switch make / model</td><td></td></tr>"
        "<tr><td>Switch serial / firmware</td><td></td></tr>"
        "<tr><td>Switch management IP</td><td></td></tr>"
        "<tr><td>PoE budget / measured draw</td><td></td></tr>"
        "<tr><td>Server uplink port &amp; speed</td><td></td></tr>"
        "<tr><td>Office trunk port</td><td></td></tr>"
        "<tr><td>Measured peak bandwidth</td><td></td></tr>"
        "<tr><td>NTP verified on all cameras (Y/N)</td><td></td></tr>"
        "<tr><td>Total cable runs / certified</td><td></td></tr>"
        "</tbody></table>"
    )
    p.append(page(worksheet, n=8))

    # ---------------- Page 9: security + acceptance ----------------
    body = (
        '<h2><span class="num">9</span>Network security and firewall</h2>'
        "<p>Cameras are typically the weakest devices on any network. They must not be reachable from the office LAN "
        "except for administration, and must never reach the internet.</p>"
        '<table class="grid">'
        "<thead><tr><th style='width:30mm'>From</th><th style='width:30mm'>To</th>"
        "<th style='width:30mm'>Service</th><th>Action</th></tr></thead><tbody>"
        "<tr><td>Server 192.168.50.10</td><td>Camera VLAN 50</td><td>TCP 554</td><td><b>Allow</b> &mdash; this is the ingest path</td></tr>"
        "<tr><td>Camera VLAN 50</td><td>Server 192.168.50.10</td><td>UDP 123</td><td><b>Allow</b> &mdash; NTP only</td></tr>"
        "<tr><td>Office VLAN 10</td><td>Camera VLAN 50</td><td>TCP 80, 443, 554</td><td><b>Allow</b> &mdash; administration only</td></tr>"
        "<tr><td>Camera VLAN 50</td><td>Internet</td><td>any</td><td><b class='bad'>Deny all</b></td></tr>"
        "<tr><td>Camera VLAN 50</td><td>Office VLAN 10</td><td>any</td><td><b class='bad'>Deny all</b></td></tr>"
        "<tr><td>Camera VLAN 50</td><td>Switch SVI / routing</td><td>any (off-VLAN)</td><td><b class='bad'>Deny all</b></td></tr>"
        "<tr><td>Internet</td><td>Any camera</td><td>any</td><td><b class='bad'>Deny all &mdash; no port forwarding, no UPnP</b></td></tr>"
        "</tbody></table>"
        "<ul>"
        "<li>UPnP and NAT-PMP MUST be disabled on the router and on every camera.</li>"
        "<li>Vendor cloud / P2P / remote-view features MUST be disabled, even if unused.</li>"
        "<li>No camera may be given a public address or a port-forwarded rule, under any circumstance.</li>"
        "</ul>"

        '<h2 style="margin-top:6mm"><span class="num">10</span>Acceptance testing</h2>'
        "<p>Run these tests <b>from the server</b> in the presence of the Aavin Aalumai team. Every test must pass "
        "before the installation is accepted. Record the outcome in the test report.</p>"
        '<table class="grid" style="font-size:7.4pt">'
        "<thead><tr><th style='width:12mm'>Test</th><th style='width:34mm'>Check</th><th>Method &mdash; run from the server</th>"
        "<th style='width:38mm'>Pass criteria</th></tr></thead><tbody>"
        "<tr><td>T1</td><td>Reachability</td><td><code>ping -c 3 192.168.50.11</code> for all 20 IPs</td>"
        "<td>0% loss on all 20</td></tr>"
        "<tr><td>T2</td><td>RTSP port</td><td><code>nc -zv 192.168.50.11 554</code> for all 20</td>"
        "<td>All succeed</td></tr>"
        "<tr><td>T3</td><td>Stream profile</td><td><code>ffprobe -v error -rtsp_transport tcp -select_streams v:0 "
        "-show_entries stream=codec_name,width,height,avg_frame_rate -of default=nw=1 &lt;url&gt;</code></td>"
        "<td>Codec, size and frame rate match &sect;5</td></tr>"
        "<tr><td>T4</td><td>10-minute soak</td><td><code>ffmpeg -rtsp_transport tcp -i &lt;url&gt; -t 600 -f null -</code></td>"
        "<td>Completes with no decoder errors</td></tr>"
        "<tr><td>T5</td><td>All 20 at once</td><td>Launch T4 for all 20 cameras in parallel for 60 minutes</td>"
        "<td>No session-limit errors, no stream drops</td></tr>"
        "<tr><td>T6</td><td>Bandwidth</td><td>Switch per-port counters after 30 minutes</td>"
        "<td>Within &sect;6 budget; zero CRC or discard errors</td></tr>"
        "<tr><td>T7</td><td>Time sync</td><td>Compare timestamp overlay on all 20 stills</td>"
        "<td>All within &plusmn;1 s of server time</td></tr>"
        "<tr><td>T8</td><td>Power recovery</td><td>Power-cycle 3 cameras</td>"
        "<td>All streams return within 60 s unattended</td></tr>"
        "<tr><td>T9</td><td>Cabling</td><td>Certifier report</td><td>All 20 runs pass, all &le; 90 m</td></tr>"
        "</tbody></table>"
        "<p class='small'>T4 and T5 require <code>ffmpeg</code> on the server; the server team will provide it. "
        "Do not substitute a vendor mobile app or a VLC window for these tests &mdash; they prove a different thing.</p>"
    )
    p.append(page(body, n=9))

    # ---------------- Page 10: deliverables + prohibited + signoff ----------------
    body = (
        '<h2><span class="num">11</span>Deliverables at handover</h2>'
        '<table class="grid">'
        "<thead><tr><th style='width:12mm'>Ref</th><th style='width:52mm'>Deliverable</th><th>Detail</th>"
        "<th class='tick'>Done</th></tr></thead><tbody>"
        "<tr><td>D1</td><td>Completed IP plan</td><td>&sect;8 worksheet, all columns filled, signed</td><td class='tick'>&#9744;</td></tr>"
        "<tr><td>D2</td><td>RTSP URL list</td><td>Exact main and sub URL for all 20 cameras, each tested after a reboot</td><td class='tick'>&#9744;</td></tr>"
        "<tr><td>D3</td><td>Credentials</td><td>Sealed envelope: <code>aavin_ingest</code> password and camera admin passwords</td><td class='tick'>&#9744;</td></tr>"
        "<tr><td>D4</td><td>Switch backup</td><td>Running-config export and a VLAN / port diagram</td><td class='tick'>&#9744;</td></tr>"
        "<tr><td>D5</td><td>Test report</td><td>Results of T1&ndash;T9 with command output attached</td><td class='tick'>&#9744;</td></tr>"
        "<tr><td>D6</td><td>As-built drawing</td><td>Floor plan with camera IDs, positions, lens and field-of-view cones</td><td class='tick'>&#9744;</td></tr>"
        "<tr><td>D7</td><td>View approval set</td><td>One approved still image per camera</td><td class='tick'>&#9744;</td></tr>"
        "<tr><td>D8</td><td>Asset register</td><td>Model, serial, MAC, firmware, warranty end date per camera and switch</td><td class='tick'>&#9744;</td></tr>"
        "<tr><td>D9</td><td>Cable certification</td><td>Certifier report for all 20 runs</td><td class='tick'>&#9744;</td></tr>"
        "</tbody></table>"

        '<h2 style="margin-top:5mm"><span class="num">12</span>Prohibited configurations</h2>'
        "<p>Each item below has already caused a failed deployment elsewhere. They are <b>MUST NOT</b> requirements.</p>"
        '<table class="grid dense">'
        "<thead><tr><th style='width:56mm'>Prohibited</th><th>Reason</th></tr></thead><tbody>"
        "<tr><td>NVR or DVR in the ingest path</td><td>Adds an extra session limit and a second point of failure. The server records directly.</td></tr>"
        "<tr><td>H.265+ / H.264+ / smart codec / AI coding</td><td>Unpredictable GOPs. The decoder stalls or loses sync.</td></tr>"
        "<tr><td>VBR bitrate control</td><td>Bandwidth becomes unpredictable and peaks exceed the link budget.</td></tr>"
        "<tr><td>Dynamic, tokenised or per-session RTSP URLs</td><td>The server cannot re-establish a stream after a reboot.</td></tr>"
        "<tr><td>PTZ movement in normal operation</td><td>Breaks tracking, calibration and zone mapping.</td></tr>"
        "<tr><td>Wireless cameras or Wi-Fi bridges</td><td>Packet loss corrupts decoded frames.</td></tr>"
        "<tr><td>DHCP on cameras</td><td>An address change silently kills a stream.</td></tr>"
        "<tr><td>Camera default gateway pointing at the office router</td><td>Gives cameras internet access and breaks isolation.</td></tr>"
        "<tr><td>Cloud / P2P / UPnP / port forwarding</td><td>Exposes cameras to the internet and adds hidden traffic.</td></tr>"
        "<tr><td>Shared or factory-default credentials</td><td>Unacceptable on a system used for quality records.</td></tr>"
        "<tr><td>Audio enabled</td><td>Wastes bandwidth and creates a privacy obligation nobody asked for.</td></tr>"
        "<tr><td>Daisy-chained switches or runs over 90 m</td><td>Link instability and PoE voltage drop.</td></tr>"
        "<tr><td>Jumbo frames / MTU changes</td><td>Not needed; breaks RTSP on some firmware.</td></tr>"
        "</tbody></table>"

        '<div class="note"><b>Two-minute summary for the site team.</b> Fixed cameras only, static IPs on '
        "192.168.50.x, H.265 main and H.264 sub stream with fixed GOP and CBR, no smart codec, no audio, no NVR in "
        "the path, no internet access for any camera, and every camera proved with <code>ffmpeg</code> from the "
        "server before you leave.</div>"
    )
    p.append(page(body, n=10))

    # ---------------- Page 11: sign-off ----------------
    body = (
        '<h2><span class="num">13</span>Sign-off</h2>'
        "<p>Acceptance is granted only when all tests in &sect;10 have passed and every deliverable in &sect;11 has "
        "been received and reviewed. Signing this page confirms that the installation matches this specification "
        "and that the prohibited configurations in &sect;12 are absent from all 20 cameras.</p>"

        '<table class="grid">'
        "<thead><tr><th style='width:52mm'>Role</th><th>Name and designation</th>"
        "<th style='width:42mm'>Signature</th><th style='width:28mm'>Date</th></tr></thead><tbody>"
        "<tr><td style='height:20mm'>Installed by &mdash;<br>CCTV &amp; network contractor</td><td></td><td></td><td></td></tr>"
        "<tr><td style='height:20mm'>Checked by &mdash;<br>site IT / network owner</td><td></td><td></td><td></td></tr>"
        "<tr><td style='height:20mm'>Witnessed by &mdash;<br>Aavin Aalumai project team</td><td></td><td></td><td></td></tr>"
        "<tr><td style='height:20mm'>Approved by &mdash;<br>site / plant authority</td><td></td><td></td><td></td></tr>"
        "</tbody></table>"

        '<h3>13.1&nbsp; Test summary</h3>'
        '<table class="grid dense">'
        "<thead><tr><th>Test</th><th style='width:22mm'>T1</th><th style='width:22mm'>T2</th>"
        "<th style='width:22mm'>T3</th><th style='width:22mm'>T4</th><th style='width:22mm'>T5</th>"
        "<th style='width:22mm'>T6</th><th style='width:22mm'>T7</th><th style='width:22mm'>T8</th>"
        "<th style='width:22mm'>T9</th></tr></thead><tbody>"
        "<tr><td>Result (Pass / Fail)</td><td></td><td></td><td></td><td></td><td></td><td></td><td></td>"
        "<td></td><td></td></tr>"
        "</tbody></table>"
        "<p class='small'>Attach the full command output, the cable certification report and the approved still "
        "images for all 20 cameras to this page before signing.</p>"

        '<h3>13.2&nbsp; Revision history</h3>'
        '<table class="grid dense">'
        "<thead><tr><th style='width:16mm'>Rev</th><th style='width:28mm'>Date</th>"
        "<th>Change</th><th style='width:40mm'>Issued by</th></tr></thead><tbody>"
        "<tr><td>1.0</td><td>" + DATE + "</td><td>First issue for contractor quotation and execution</td><td></td></tr>"
        "<tr><td></td><td></td><td></td><td></td></tr>"
        "<tr><td></td><td></td><td></td><td></td></tr>"
        "</tbody></table>"

        '<div class="note"><b>Change control.</b> Any change to addressing, stream profiles, credentials or firewall '
        "rules after sign-off must be recorded here and re-tested against &sect;10. Inform the Aavin Aalumai team "
        "<i>before</i> the change is made, not after &mdash; an undeclared change to a stream profile silently breaks "
        "detection and is very expensive to trace.</div>"

        '<div class="warn"><b>Acceptance is not transferable.</b> Adding cameras, re-addressing the subnet, changing '
        "the switch, or enabling any feature listed in &sect;12 voids this sign-off and requires the tests to be "
        "repeated.</div>"
    )
    p.append(page(body, n=11))

    html = (
        "<!doctype html><html><head><meta charset='utf-8'>"
        "<title>Aavin Aalumai - CCTV &amp; Network Deployment Specification</title>"
        "<style>" + CSS + COVER_CSS + "</style></head><body>" + "".join(p) + "</body></html>"
    )

    with open(OUT_HTML, "w", encoding="utf-8") as f:
        f.write(html)

    chrome = "/usr/bin/google-chrome"
    if not os.path.exists(chrome):
        sys.exit("google-chrome not found")

    cmd = [
        chrome, "--headless", "--disable-gpu", "--no-sandbox",
        "--no-pdf-header-footer", "--print-to-pdf-no-header",
        "--virtual-time-budget=4000",
        "--print-to-pdf=" + OUT_PDF,
        "file://" + OUT_HTML,
    ]
    subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    print("wrote", OUT_PDF)


if __name__ == "__main__":
    build()
