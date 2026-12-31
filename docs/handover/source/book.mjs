import { coverArt } from './art.mjs'
import { readdirSync } from 'node:fs'
const pictures = readdirSync('screens')
  .filter((x) => /^\d\d.*png$/.test(x))
  .sort()
const num = (n) => String(n).padStart(2, '0')
export const code = (s) => '<code>' + s + '</code>'
const esc = (s) => s.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;')
export const terminal = (s) =>
  '<pre>' +
  esc(s)
    .split('\n')
    .map((l) => (l.startsWith('#') ? '<span>' + l + '</span>' : l))
    .join('\n') +
  '</pre>'
export const part = (title, ...paragraphs) =>
  '<div class="block">' +
  (title ? '<h2>' + title + '</h2>' : '') +
  paragraphs.map((p) => '<p>' + p + '</p>').join('') +
  '</div>'
export const pair = (a, b, style = 'cols') => '<div class="pair ' + style + '">' + a + b + '</div>'
export const stack = (...items) => '<div class="stack">' + items.join('') + '</div>'
export const note = (title, text, kind = '') =>
  '<aside class="note ' + kind + '"><b>' + title + '</b><div>' + text + '</div></aside>'
export const steps = (...items) =>
  '<ol class="steps">' +
  items.map(([a, b]) => '<li><div><h3>' + a + '</h3>' + b + '</div></li>').join('') +
  '</ol>'
export const checks = (...items) =>
  '<ul class="checks">' + items.map((x) => '<li>' + x + '</li>').join('') + '</ul>'
export const lines = (...items) =>
  '<div class="write">' + items.map((x) => '<div>' + x + '</div>').join('') + '</div>'
export const table = (head, rows, widths = []) =>
  '<table><colgroup>' +
  widths.map((w) => '<col style="width:' + w + '%">').join('') +
  '</colgroup><thead><tr>' +
  head.map((h) => '<th scope="col">' + h + '</th>').join('') +
  '</tr></thead><tbody>' +
  rows.map((r) => '<tr>' + r.map((x) => '<td>' + x + '</td>').join('') + '</tr>').join('') +
  '</tbody></table>'
export const flow = (...rows) =>
  '<div class="flow">' +
  rows.map(([title, desc]) => '<div><b>' + title + '</b>' + desc + '</div>').join('') +
  '</div>'
export const see = (n, t) => '<a class="links" href="#p' + n + '">' + t + ' · ' + num(n) + '</a>'
export function pic(id, rect, caption = '', width = 100, points = []) {
  const src =
    typeof id === 'number'
      ? 'screens/' + pictures.find((name) => name.startsWith(num(id) + '_'))
      : 'screens/' + id + '.png'
  const [x, y, w, h] = rect ?? [0, 0, 1440, 960]
  const labels = points
    .map(
      ([a, b], i) =>
        `<i aria-hidden="true" style="position:absolute;left:${(100 * (a - x)) / w}%;top:${(100 * (b - y)) / h}%;transform:translate(-50%,-50%)">${String.fromCharCode(65 + i)}</i>`,
    )
    .join('')
  return `<figure style="width:${width}%"><div class="frame"><div class="crop" style="aspect-ratio:${w}/${h}"><img alt="${esc(caption).replaceAll('"', '&quot;')}" src="${src}" style="width:${144000 / w}%;left:${(-100 * x) / w}%;top:${(-100 * y) / h}%">${labels}</div></div>${caption ? '<figcaption><b>FIGURE</b>' + caption + '</figcaption>' : ''}</figure>`
}
export function render(engineer, pages) {
  const guide = engineer ? 'Engineering handover' : 'Operator manual'
  const title = 'Aavin Aalumai • ' + guide
  const cover = `<article id="p1" class="cover"><div class="brand"><img src="../../images/Aavin_dairy_logo.svg" alt="Aavin"><div>Aavin Aalumai</div></div><div class="serial">Madurai &nbsp; / &nbsp; 0${engineer ? 2 : 1}</div>
 <div class="headline"><div class="eyebrow">Conveyor inspection &nbsp; / &nbsp; ${engineer ? 'Engineering' : 'Operations'}</div><h1 aria-label="${guide}">${guide.replace(' ', '&nbsp;<br>')}</h1>
 <div class="subtitle">${engineer ? 'From camera capture to a saved inspection.<br>Code, deployment and recovery.' : 'A step-by-step guide to inspecting milk crates and keeping shift records.'}</div></div>
 ${coverArt(engineer)}
 <div class="colophon"><span>Aavin Vision AI &nbsp; / &nbsp; 2.1.0-rs</span><span>${engineer ? '3eb9dca &nbsp; / &nbsp; ' : ''}December 2026</span></div></article>`
  const groups = Object.groupBy(pages, (p) => p.group)
  const toc =
    '<div class="toc">' +
    Object.entries(groups)
      .map(
        ([k, v], i) =>
          '<section><h2>' +
          num(i + 1) +
          ' &nbsp; ' +
          k +
          '</h2>' +
          v
            .map((p) => '<a href="#p' + p.num + '"><span>' + p.short + '</span><b>' + num(p.num) + '</b></a>')
            .join('') +
          '</section>',
      )
      .join('') +
    '</div>'
  const contents = {
    num: 2,
    group: 'Navigation',
    title: engineer ? 'Engineering reference' : 'Find a task',
    lead: engineer
      ? 'Start on page 3. For a line incident, go to page 31 and record the last confirmed crate ID.'
      : 'Choose a topic below. For a new shift, start on page 3. If logging stops, use the fault guide on page ' +
        pages.find((p) => p.short === 'When logging stops').num +
        '.',
    body:
      toc +
      (engineer
        ? ''
        : note(
            'Reading the pictures',
            'These examples show the Madurai dashboard. Counts, times and camera names will change. Use the words on screen to confirm the result.',
          )),
    ref: '',
  }
  const body = [contents, ...pages]
    .map((p) => {
      const index = Object.keys(groups).indexOf(p.group)
      return `<article id="p${p.num}" style="${p.style || ''}"><header><div class="brand">Aavin Aalumai</div><a href="#p2">${guide} &nbsp; / &nbsp; Contents</a></header>
 <div class="edge" style="top:${95 + Math.max(0, index) * 100}px"></div><main><div class="eyebrow">${index === -1 ? 'Contents' : num(index + 1) + ' &nbsp; / &nbsp; ' + p.group}</div><h1>${p.title}</h1><p class="lead">${p.lead}</p><div class="content">${p.body}</div></main>
 ${
   p.ref
     ? '<div class="ref"><b>Source</b>' +
       p.ref
         .split(' · ')
         .map((x) => '<span>' + x + '</span>')
         .join(' · ') +
       '</div>'
     : ''
 }
 <footer><a href="#p2">↑ &nbsp; Contents</a><span class="vv">${engineer ? '3eb9dca &nbsp; / &nbsp; ' : ''}Aavin Vision AI &nbsp; 2.1.0-rs</span><span><b>${num(p.num)}</b> / ${num(pages.length + 2)}</span></footer></article>`
    })
    .join('')
  let fig = 0
  return `<!doctype html><html lang="en"><head><meta charset="utf-8"><title>${title}</title><link rel="stylesheet" href="layout.css"></head><body class="${engineer ? 'eng' : 'ops'}">${cover + body.replaceAll('FIGURE</b>', () => 'Fig. ' + num(++fig) + '</b>')}</body></html>`
}
