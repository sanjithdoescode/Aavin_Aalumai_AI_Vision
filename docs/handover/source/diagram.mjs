// The picture and the saved inspection have different failure modes.
export function architecture() {
  const node = (x, y, w, name, info, tone = 0) => `<g transform="translate(${x},${y})">
<rect width="${w}" height="68" rx="5" fill="${['#e7f5f4', '#e9f2fe', '#103050'][tone]}"/>
<text x="${w / 2}" y="27" font-size="17" font-weight="750" fill="${tone === 2 ? '#fff' : '#113354'}">${name}</text>
<text x="${w / 2}" y="49" font-size="14.5" fill="${tone === 2 ? '#bcdce7' : '#3e5a71'}">${info}</text></g>`
  const line = (d) => `<path d="${d}" marker-end="url(#head)" stroke="#287582" fill="none" stroke-width="1.8"/>`
  return `<figure><svg viewBox="0 0 670 386" role="img" aria-label="Camera to inference and tracking. From tracking the preview goes to the browser while automatic exits enter the inspection writer. Committed results return to the dashboard." style="display:block;font-family:Sans;text-anchor:middle">
<defs><marker id="head" markerWidth="6" markerHeight="6" refX="5" refY="3" orient="auto"><path d="M0 0L6 3L0 6Z" fill="#287582"/></marker></defs>
${node(0, 0, 194, 'aavin-video', 'Latest camera frame')}${node(238, 0, 194, 'aavin-infer', 'Boxes and labels')}${node(476, 0, 194, 'aavin-track', 'Crate identity and count')}
${line('M194 34H233')}${line('M432 34H471')}${line('M573 68V110')}
${node(476, 115, 194, 'VisionPipeline', 'Freeze each eligible exit', 2)}
${node(0, 115, 194, 'Browser', 'Dashboard and kiosk', 1)}${node(238, 115, 194, 'Axum', 'MJPEG and SSE', 1)}
${line('M476 149H437')}${line('M238 149H199')}${line('M573 183V251')}
${node(476, 256, 194, 'Staging', 'Up to 32 in memory', 1)}
${node(238, 256, 194, 'InspectionWriter', 'SQLite journal and JPEG', 2)}
${node(0, 256, 194, 'Production DB', 'Inspection and totals', 2)}
${line('M476 290H437')}${line('M238 290H199')}${line('M97 256V219H335V188')}
<text x="205" y="210" font-size="14" fill="#175f76">Committed events</text>
<text x="618" y="223" font-size="14" fill="#175f76">Auto-log</text>
${line('M97 324V344')}<text x="97" y="366" font-size="16" font-weight="700" fill="#175f76">Shift CSV</text>
<text x="449" y="366" font-size="14" fill="#405d73">Automatic path shown · manual path on page 19</text>
</svg></figure>`
}
