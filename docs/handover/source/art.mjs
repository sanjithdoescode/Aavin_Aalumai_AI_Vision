// Original vector drawings for the two cover plates.
const repeat = (n, f) => Array.from({ length: n }, (_, i) => f(i)).join('')
export function coverArt(dark) {
  const ink = dark ? '#6bcbf1' : '#175a9a',
    glint = dark ? '#ffcc63' : '#05837d',
    body = dark ? '#143e69' : '#f8a91f',
    end = dark ? '#0c3056' : '#df7615',
    rim = dark ? '#2c6191' : '#ffd158',
    side = dark ? '#082041' : '#a55519',
    outline = dark ? '#81dafc' : '#dc851a',
    belt = dark ? '#0d2c51' : '#c0d9eb',
    roll = dark ? '#214971' : '#f7fcff',
    pouch = dark ? '#235483' : '#fffefa',
    trim = dark ? '#8ddfff' : '#4677cf'
  const face = (
    w,
    n,
    fill,
  ) => `<rect width="${w}" height="121" fill="${fill}" stroke="${outline}" stroke-width="2"/>
 <path d="M0 8H${w} M0 111H${w}" stroke="${rim}" stroke-width="8"/>
 ${repeat(n, (i) => `<g transform="translate(${(i * w) / n + 10} 0)"><rect y="42" width="${w / n - 20}" height="50" rx="6" fill="${side}"/><path d="M0 87v-40q0-6 6-6h${w / n - 29}" stroke="${outline}" stroke-width="2" fill="none"/><path d="M-7 15V106" stroke="${rim}" stroke-width="5"/></g>`)}
 <rect x="${w / 2 - 44}" y="16" width="88" height="16" rx="8" fill="${side}"/>`
  const pack = `<path d="M0 0L51 0Q47 32 51 59L0 59Q5 31 0 0" fill="${pouch}" stroke="${ink}" stroke-width="1.3"/>
 <path d="M3 5h45M3 54h45" stroke="${trim}" stroke-width="2.4"/>
 <path d="M3 28Q14 39 21 33T34 31T48 22V39Q30 50 18 43T3 43Z" fill="${trim}"/>
 <path d="M13 16H35M19 21H29" stroke="${trim}" stroke-width="3" stroke-linecap="round"/>`
  return `<svg viewBox="0 0 800 600" aria-hidden="true" class="art">
 <defs><pattern id="dots" width="22" height="22" patternUnits="userSpaceOnUse"><circle cx="1" cy="1" r="1.05" fill="${ink}" opacity=".27"/></pattern></defs>
 <rect width="800" height="600" fill="url(#dots)"/>
 <g transform="translate(125 314)">
 <g transform="matrix(1 -.345 .64 .445 0 0)">
 <rect x="-500" y="-62" width="1350" height="420" fill="${belt}" stroke="${ink}" stroke-width="2"/>
 ${repeat(31, (i) => `<g transform="translate(${-474 + 42 * i} -45)"><rect width="37" height="382" rx="10" fill="${roll}" stroke="${ink}" stroke-width="1.4"/><path d="M7 5V376" stroke="${ink}" stroke-width="6" opacity=".2"/></g>`)}
 <path d="M-500 -65H872 M-500 355H872" fill="none" stroke="${ink}" stroke-width="12"/>
 <rect x="-2" y="20" width="390" height="302" rx="14" fill="#09274a" opacity=".22"/>
 </g>
 <g transform="matrix(1 -.345 0 1 -276.64 327.805)"><rect width="1400" height="61" fill="${dark ? '#17426b' : '#3976b6'}" stroke="${ink}" stroke-width="2"/><path d="M0 6H1400 M0 55H1400" stroke="${roll}" stroke-width="3"/>${repeat(18, (i) => `<circle cx="${26 + 80 * i}" cy="29" r="6" fill="${belt}" stroke="${ink}" stroke-width="2"/>`)}</g>
 <g transform="matrix(.64 .445 0 1 0 -121)">${face(288, 7, end)}</g>
 <g transform="matrix(1 -.345 0 1 184.32 7.16)">${face(360, 9, body)}</g>
 <g transform="matrix(1 -.345 .64 .445 0 -121)">
 <rect x="-5" y="-5" width="370" height="298" rx="7" fill="${rim}" stroke="${outline}" stroke-width="3"/>
 <rect x="8" y="8" width="344" height="272" rx="9" fill="${side}" stroke="${outline}" stroke-width="3"/>
 ${repeat(24, (i) => `<g transform="translate(${14 + 56 * (i % 6)} ${16 + 65 * Math.floor(i / 6)})rotate(${((i * 7) % 9) - 4} 26 30)">${pack}</g>`)}
 <path fill="none" stroke="${glint}" stroke-linecap="square" stroke-width="6" d="M-20 20V-21H36M324 -21H380V20M380 265V309H324M36 309H-20V265"/>
 </g></g>
 ${
   dark
     ? `<g fill="none" stroke="${glint}" stroke-width="1.4" stroke-dasharray="6 5"><path d="M403 30L125 193M403 30L485 69M403 30L669 197M403 30L309 321"/></g>
 <g transform="translate(403 27)" stroke="${glint}" fill="#092944" stroke-width="2"><path d="M-43 -4L19 -24L48 -5V18L-14 40L-43 21Z"/><path d="M-43 -4L-14 13L48 -5M-14 13V40"/><ellipse cx="4" cy="36" rx="18" ry="8"/><ellipse cx="4" cy="36" rx="7" ry="3" fill="${glint}"/></g>`
     : ''
 }
 <g font-family="Plex" font-size="12" letter-spacing="1.2" fill="${ink}"><path d="M33 97H120L176 152M754 443H662L597 395" fill="none" stroke="${ink}"/><circle fill="${glint}" cx="176" cy="152" r="4"/><circle fill="${glint}" cx="597" cy="395" r="4"/><text x="33" y="86">${dark ? '01 / CAPTURE' : '01 / INSPECT'}</text><text x="754" text-anchor="end" y="464">${dark ? '02 / TRACK' : '02 / RECORD'}</text></g>
 </svg>`
}
