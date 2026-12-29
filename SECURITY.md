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
- Affected component (`rust_backend`, `web_dashboard`, `scripts`, or `deploy`)
- Reproduction steps or proof-of-concept
- Potential operational impact (e.g., auth bypass, RTSP credential exposure, DB corruption, unauthenticated control endpoints)

## Automated Security Controls

Every pull request and push to `main` runs:
- **Dependency audits** (`.github/workflows/security.yml`): `cargo audit`, `pip-audit`, and `npm audit --audit-level=high`
- **Static analysis**: `bandit -lll` (Python SAST) and CodeQL (`.github/workflows/codeql.yml` for Python and JavaScript/TypeScript)
- **Secret scanning**: `gitleaks` against working tree and commit history (configured via `.gitleaks.toml`)
- **Weekly dependency updates**: `.github/dependabot.yml` across Cargo, npm, pip, and GitHub Actions

## Production Transport, Reverse Proxy & Endpoint Auth

- **TLS Termination & Secure Cookies**: Terminate TLS at the reverse proxy (`deploy/nginx-aavin-vision.conf` or `deploy/Caddyfile`) over the Unix socket `/run/aavin-vision/gunicorn.sock` (`0660`), preserve the client `Host` header for CSRF `Origin`/`Referer` enforcement, emit `Strict-Transport-Security`, and set `AAVIN_COOKIE_SECURE=1` in `/etc/aavin-vision/aavin-vision.env` so `aavin_session` cookies carry the `Secure`, `HttpOnly`, and `SameSite=Strict` attributes.
- **HTTP Security Headers**: `aavin-server` attaches `X-Content-Type-Options: nosniff`, `X-Frame-Options: SAMEORIGIN`, `Referrer-Policy: strict-origin-when-cross-origin`, `Permissions-Policy: camera=(), microphone=(), geolocation=()`, and a strict `Content-Security-Policy` to every response.
- **Authenticated Endpoints**:
  - Control writes (`POST /api/settings`, `/api/trigger_crate`, `/api/reset_shift`, `/api/upload_video`, `/api/outbox/quarantine/{id}/resolve`) require operator authentication plus CSRF same-origin validation for cookie sessions.
  - Sensitive reads & exports (`GET /api/export_csv`, `/api/logs/*`, `/api/cameras`, `/api/v1/diagnostics`, `/api/outbox/quarantine`, `/metrics`) always require operator authentication (`Authorization: Bearer`, `X-Aavin-Token`, or `aavin_session` cookie).
  - Kiosk telemetry & video reads (`GET /api/stats`, `/api/crates`, `/api/alerts`, `/api/v1/stream`, `/video_feed`) default to authenticated (`AAVIN_KIOSK_PUBLIC_READS=0`) whenever bound to a non-loopback host or Unix socket, and allow unauthenticated loopback-only reads only when bound to `127.0.0.1`/`::1`/`localhost` (or explicitly opted in via `AAVIN_KIOSK_PUBLIC_READS=1`).

## Operational Security Rules

- Never commit `.env`, `.aavin_api_token`, database files (`*.db*`), or real RTSP credentials.
- Always mask RTSP credentials in logs, diagnostics, and API responses.
- Keep `web_dashboard/.aavin_data_dir.lock` untouched on live hosts; never stage or delete active runtime lock files.
