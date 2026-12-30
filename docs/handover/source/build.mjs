// Run from this directory. No running dashboard or camera is needed.
import { chromium } from 'playwright-core'
import fs from 'node:fs'
import path from 'node:path'
import { pathToFileURL } from 'node:url'
import { render } from './book.mjs'

const books = {
  operator: '../Aavin_Aalumai_Operator_Manual.pdf',
  engineering: '../Aavin_Aalumai_Engineering_Handover.pdf',
}

// Executed in the print renderer after all the page assets have loaded.
async function checkLayout() {
  await document.fonts.ready
  await Promise.all(Array.from(document.images, (image) => image.decode()))
  if ([...document.fonts].some((font) => font.status === 'error')) throw Error('Missing font')
  for (const link of document.links) {
    if (!link.hash || !document.getElementById(link.hash.slice(1))) throw Error('Bad target ' + link.href)
  }

  const engineering = document.body.classList.contains('eng')
  const issues = []
  const pages = [...document.querySelectorAll('article')]
  for (const page of pages.slice(1)) {
    const main = page.querySelector('main')
    const safeBottom = page.querySelector('.ref,footer').getBoundingClientRect().top - 16
    const room = () => Math.floor(safeBottom - main.getBoundingClientRect().bottom)
    const size = parseFloat(getComputedStyle(page).fontSize)

    // Allow a small adjustment for dense pages. Substantial overflow needs an edit.
    for (let n = 1; n <= 8 && room() < 0; n++) {
      page.style.setProperty('--gap', (engineering ? 18 - n : 21 - n) + 'px')
      page.style.setProperty('--cell', (engineering ? 8 : 10) - n * 0.5 + 'px')
      page.style.setProperty('--step', (engineering ? 12 - n * 0.6 : 16 - n * 0.7) + 'px')
      page.style.fontSize = size - n * 0.16 + 'px'
    }
    if (room() < 0) issues.push(page.id + ' needs ' + -room() + ' more vertical pixels')
    const right = main.getBoundingClientRect().right
    for (const box of page.querySelectorAll('table, pre, figure, h1, main div, p, li, code, .ref span')) {
      if (box.getBoundingClientRect().right > right + 2) issues.push(page.id + ' too wide ' + box.tagName)
      if (box.tagName !== 'PRE') continue
      const lineHeight = parseFloat(getComputedStyle(box).lineHeight)
      if (
        box.scrollWidth > box.clientWidth + 1 ||
        box.clientHeight > 32 + lineHeight * box.innerText.split('\n').length
      )
        issues.push(page.id + ' has a wrapped code line')
    }
  }
  return { count: pages.length, issues }
}

const browser = await chromium.launch({
  executablePath: process.env.CHROME || '/usr/bin/google-chrome',
  headless: true,
})
try {
  const ids = process.argv.length > 2 ? process.argv.slice(2) : Object.keys(books)
  for (const id of ids) {
    if (!Object.hasOwn(books, id)) throw Error('Choose operator or engineering')
    const { pages } = await import('./' + id + '.mjs')
    pages.forEach((page, index) => {
      if (page.num !== index + 3) throw Error('Check numbering at ' + page.title)
    })
    const file = path.resolve('.' + id + '.' + process.pid + '.html')
    const page = await browser.newPage()
    try {
      fs.writeFileSync(file, render(id === 'engineering', pages))
      await page.emulateMedia({ media: 'print' })
      await page.goto(pathToFileURL(file).href)
      const { count, issues } = await page.evaluate(checkLayout)
      if (issues.length) throw Error(id + '\n' + issues.join('\n'))
      const bytes = await page.pdf({
        preferCSSPageSize: true,
        printBackground: true,
        tagged: true,
        outline: true,
      })
      fs.writeFileSync(books[id], bytes)
      console.log(books[id], count, 'pages')
    } finally {
      fs.rmSync(file, { force: true })
      await page.close()
    }
  }
} finally {
  await browser.close()
}
