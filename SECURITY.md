# Security Policy

## Supported Versions

Security fixes and dependency updates are applied to the active `main` branch
and the latest tagged `v*` production release.

| Target | Supported |
| :--- | :--- |
| `main` | Yes |
| Latest `v*` release tag | Yes |
| Older feature branches / tags | No |

## Reporting a Vulnerability

**Do not open a public GitHub issue for suspected security vulnerabilities.**

Please report security issues privately to the repository maintainers via
GitHub Security Advisories (the **Security -> Advisories -> Report a vulnerability**
tab on `sanjithdoescode/Aavin_Aalumai_AI_Vision`) or directly through the
internal Aavin engineering escalation channel.

Include:
- Affected component (`rust_backend`, `web_dashboard`, `scripts`, `Aavin_Vision_Portable`, or `aavin_deployment_package`)
- Reproduction steps or proof-of-concept
- Potential operational impact (e.g., auth bypass, RTSP credential exposure, DB corruption, unauthenticated control endpoints)

## Automated Security Controls

Every pull request and push to `main` runs:
- **Dependency audits** (`.github/workflows/security.yml`): `cargo audit`, `pip-audit`, and `npm audit --audit-level=high`
- **Static analysis**: `bandit -lll` (Python SAST) and CodeQL (`.github/workflows/codeql.yml` for Python and JavaScript/TypeScript)
- **Secret scanning**: `gitleaks` against working tree and commit history (configured via `.gitleaks.toml`)
- **Weekly dependency updates**: `.github/dependabot.yml` across Cargo, npm, pip, and GitHub Actions

## Operational Security Rules

- Never commit `.env`, `.aavin_api_token`, database files (`*.db*`), or real RTSP credentials.
- Always mask RTSP credentials in logs, diagnostics, and API responses.
- Keep `web_dashboard/.aavin_data_dir.lock` untouched on live hosts; never stage or delete active runtime lock files.
