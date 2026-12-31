# Operator dashboard performance

The live screen keeps the full camera frame, verdict and inspection action together. At tablet widths the shift totals should fit below them without requiring a second screen. A missing frame must clear the prior crate's measurements. Recent history and shift totals have separate scopes.

## Measurement log

Baseline `3aa620f` and the revised frontend used Node 22.23.4 and the same lockfile. The size checks sum individually gzipped assets referenced by each production HTML entry, including module preloads. They exclude deferred scripts, images, streams and fonts.

| Experiment | Baseline | Result | Decision |
| --- | ---: | ---: | --- |
| Use the existing clsx helper in controls, shell and counters | 105,926 B dashboard JS | 95,477 B before UI additions | Kept. These callers compose classes without requiring Tailwind conflict resolution. The toast and filter use the same helper to avoid moving the merger into deferred code. |
| Exclude test fixtures and unused component examples from Tailwind scanning | 15,877 B dashboard CSS | 14,391 B before UI additions | Kept. Remove the corresponding exclusion when adopting an example. |
| Preload the existing local Inter font | 326 ms median completion | 164 ms in the preload experiment | Kept. The browser requested one font file and started fetching it before rendering the shell. |
| Subscribe analytics to the rates and elapsed time as displayed | 20 React commits | 0 commits | Kept. Twenty one-second updates with unchanged display values now skip rendering. Advancing to the next minute still produces one commit. |

## Final build and regression checks

Run `npm run build` followed by `npm test` from this directory. The bundle tests enforce the compressed budgets below. The stats store tests cover clock changes, changing variant totals, and stale data. The profiler benchmark checks idle telemetry updates.

| Entry | Baseline JS | Final JS | JS budget | Baseline CSS | Final CSS | CSS budget |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Dashboard | 105,926 B | 96,674 B | 100,000 B | 15,877 B | 15,182 B | 16,000 B |
| Kiosk | 92,541 B | 82,190 B | 85,000 B | 11,921 B | 10,518 B | 11,000 B |

Five cold loads per build in headless Chrome 159 at 1440 × 900 used intercepted production assets, a static conveyor frame from the operator manual, 60 inspection records and synthetic 4 Hz telemetry. Delays were 75 ms for ordinary assets, 150 ms for the font, 220 ms for API reads and 300 ms for the frame. The median font completion time was 165 ms in the final build. Median cumulative layout shift decreased from 0.0090 to 0.0055. Median largest contentful paint was 472 ms before and 480 ms after, within the observed variation. These are local measurements. No production traffic or hardware was sampled.
