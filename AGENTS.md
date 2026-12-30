# Repository Agent Guidelines

Follow these repository conventions across all agent harnesses (`Antigravity`, `Codex`, `Claude Code`, `T3 Code`) when creating or updating pull requests in `sanjithdoescode/Aavin_Aalumai_AI_Vision`.

## Pull Request Standard (PR #106 Style)

Every PR must follow the visual structure and rigor of PR `#106` and [`.github/PULL_REQUEST_TEMPLATE.md`](.github/PULL_REQUEST_TEMPLATE.md):

1. **Title:** Plain imperative sentence summarizing the change (no `[Tag]` or conventional-commit prefix in the PR title).
2. **`## Summary`:**
   - Concise narrative covering what changed and why.
   - Review-scope breakdown table (`| Review scope | High | Medium | Low |` or P1/P2/P3 counts).
   - `> [!IMPORTANT]` or `> [!NOTE]` callout for operational, durability, or rollout impact when applicable.
   - `### Where to start reviewing` with a `compare/<base>...<head>` link and a table grouping key files/links against what reviewers should verify.
3. **`## Verification`:**
   - Exact revision/environment verified and a `| Area | Result |` summary table.
   - Gate checklist (`- [x]` / `- [ ]`) covering local checks, CI gates, hardware gates (`gpu-hardware-tests.yml` / `./scripts/verify_release_readiness.sh --with-gpu` when CUDA/NVDEC/RTSP/TensorRT/5MP code changed), and counting/DB invariants.
   - **Regression coverage** summary + file links, and **Key invariants preserved**.
   - Report only checks actually observed on the tested tree; name any skipped, filtered, or unverified checks explicitly.
4. **`## Findings and fixes`:**
   - Collapsible `<details><summary><strong>Group</strong> · N issues/findings</summary>` markdown tables linking each issue/finding ID, priority, validated problem, and change.
   - Include explicit GitHub closing keywords (`Closes #<issue>`) for every resolved issue.
5. **`## Deployment and rollback`:** Numbered operator build, restore/pre-flight, validation, and rollback steps.
6. **`## Exceptions / Waivers`:** Honest statement of omitted checks, hardware exclusions, or requested waivers.

### Tooling & Linking

- When host `pull_request_*` tools are available, use them first; if blocked by permissions or explicitly instructed to use `gh`, open/edit via `gh pr create` / `gh pr edit` and call `link_pull_request` on the full PR URL afterward.
- Link every worked issue to the thread (`link_issue`) and include `Closes #<number>` in the PR body.

## PR Artifacts (`gh pr-artifact`)

When opening or updating a non-trivial PR (and `gh pr-artifact` is available via `github/gh-pr-artifact`), consider publishing supplementary Markdown or HTML evidence documents attached to the PR head commit:

```bash
gh pr-artifact publish <pr-number> <path/to/report.md> --name "Verification and Issue Audit Report"
```

- Good candidates: verification matrices, issue-triage/audit tables, benchmark results, or HTML visual comparisons.
- Do not include parentheses in `--name` values (`gh pr-artifact` strips them), keep artifacts strictly accurate to the PR head commit, and keep the main PR description concise and scannable.

## Verification & Operational Invariants

Before committing or opening a PR, follow [`CONTRIBUTING.md`](CONTRIBUTING.md) for local verification commands and preserve all non-negotiable invariants (`200ml -> 60`, `500ml -> 24`, `1000ml -> 12`, replay isolation, single-owner `.aavin_data_dir.lock` `flock`, and credential safety).
