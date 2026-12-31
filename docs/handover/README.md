# Aavin Aalumai handover

These two A4 books describe the Madurai inspection system at revision `3eb9dca`, application `2.1.0-rs`. Each PDF works offline. Use the linked contents on page 2 or the PDF bookmarks. Print the last page of each book as a worksheet.

Paths and screenshots reflect that edition. Consult the [documentation index](../README.md) for the current repository layout and release procedure.

- [Operator manual](Aavin_Aalumai_Operator_Manual.pdf) covers routine inspections, reports, settings, shift handover and fault escalation. Start on page 3.
- [Engineering handover](Aavin_Aalumai_Engineering_Handover.pdf) covers ownership, simulation, the vision and storage pipelines, deployment, maintenance and recovery. Page 31 starts incident response. Page 43 distinguishes local checks from the hardware and site checks still needed.

Keep the operator copy at the line and the engineering copy with the release records. Complete the ownership worksheet with the incoming team. The PDFs contain no site passwords or operator tokens. The camera views and inspection history are internal examples. Follow the site's rules for sharing them.

## Rebuild from this repository

Use Node 22, npm, Google Chrome or Chromium and a system fallback font with the rupee sign, such as Noto Sans. The default browser path is `/usr/bin/google-chrome`. Set `CHROME` to a different executable if needed. The build reads the [repository logo](../images/Aavin_dairy_logo.svg). The other artwork, screenshots and pinned font packages are part of the documentation project.

```sh
cd docs/handover/source
npm ci --ignore-scripts
npm run build
```

To rebuild one book, use `npm run build -- operator` or `npm run build -- engineering`. This replaces the corresponding PDF in the parent folder. No server, data directory, GPU, credentials or model weights are used. The builder checks numbering, destinations, loaded images and fonts, available page space and code wrapping. A layout error identifies the page to edit.

## Update an edition

1. Edit the numbered pages in `source/operator.mjs` or `source/engineering.mjs`. The first two pages are generated. Keep numbers consecutive from 3 and update both linked and written page references.
2. Update dates, the software version and the revision in `source/book.mjs` and in the text. Recheck the measurements on engineering page 43 against the release being documented. Replace the reported outcomes with results from that release.
3. Replace images under `source/screens/` when a control changes. The numbered images came from the project dashboard examples. The settings, reset, source list and simulation screens came from a separate lab session. The camera list uses example labels. The annotated JPEG came from the image test on engineering page 40. Never use screenshots containing credentials or private camera addresses.
4. Picture coordinates use a 1440 × 960 CSS-pixel viewport. The four crop values are left, top, width and height. The live-screen markers use positions in the original viewport. Check them after every screenshot change. Shared styling is in `layout.css`. The cover and architecture drawing are in `art.mjs` and `diagram.mjs`.
5. Rebuild both books. Open the new PDFs, check the pictures and tables at reading size, follow the incident and recovery links, and print a worksheet. Test revised commands in a disposable environment. Keep the sources and both PDFs together in version control.

An optional independent check reads the finished PDFs and tests page numbering, bookmarks, internal destinations, text and A4 dimensions. Run it from the source directory with Python and PyMuPDF available.

```sh
python3 verify.py
```
