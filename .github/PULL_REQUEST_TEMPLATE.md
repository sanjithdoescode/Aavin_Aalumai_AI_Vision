## Summary

<!-- Describe what failed/changed and why in 1-2 concise paragraphs. -->

| Review scope | High | Medium | Low |
| --- | ---: | ---: | ---: |
| **N items** | 0 | 0 | 0 |

> [!NOTE]
> <!-- Highlight rollout risks, operational notes, or baseline context. -->

### Where to start reviewing

<!-- Link compare/<base-sha>...<head-sha> when available. -->

| Review path | What to check |
| --- | --- |
| <!-- `[Component](blob/<sha>/path)` --> | <!-- Specific invariants and behavior to inspect --> |

## Verification

<!-- State exact commit SHA / profile tested and how to reproduce. -->

| Area | Result |
| --- | --- |
| Rust | <!-- Command outcomes and exact pass/ignored/skipped counts --> |
| Python | <!-- `ruff`, `compileall`, `pytest` outcomes --> |
| Dashboard | <!-- `npm run build` and `npm test` outcomes --> |
| Operations | <!-- `bash -n`, `shellcheck`, config/workflow checks --> |

- [ ] `CI Required Gate` (`python`, `rust`, `frontend`, `launch`, `ops-and-config`) passes
- [ ] `Security Required Gate` (`rust-audit`, `python-audit`, `npm-audit`, `python-sast`, `secret-scan`) passes
- [ ] If CUDA / NVDEC / RTSP / TensorRT / 5MP pipeline code changed: verified on GPU hardware (`gpu-hardware-tests.yml` or `./scripts/verify_release_readiness.sh --with-gpu`)
- [ ] Counting / DB / shift log invariants remain preserved (`200ml -> 60`, `500ml -> 24`, `1000ml -> 12`, replay isolation, single-owner `flock`)

**Regression coverage:** <!-- List and link newly added or updated regression tests. -->

### Key invariants preserved

- <!-- List key durability, accuracy, or security invariants verified. -->

## Findings and fixes

<details>
<summary><strong>Group title</strong> · N items</summary>

| Issue / ID | Priority | Problem & validation | Change |
| --- | --- | --- | --- |
| <!-- `#123` --> | <!-- High / Medium / Low --> | <!-- Root cause / reproduction summary --> | <!-- Minimal verified fix --> |

</details>

### Linked issues

<!-- Closes #... -->

## Deployment and rollback

1. <!-- Build/pre-flight check -->
2. <!-- Live rollout verification -->
3. <!-- Safe rollback procedure -->

## Exceptions / Waivers

<!-- Document any skipped, filtered, or unverified checks (e.g., GPU hardware gate, missing local tools, or waivers with scope/owner/expiry). -->
