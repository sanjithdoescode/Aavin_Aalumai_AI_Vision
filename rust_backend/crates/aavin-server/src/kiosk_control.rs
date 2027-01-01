use std::env;
use std::io::{Read, Write};
use std::net::IpAddr;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use aavin_core::{KioskProbeResult, KioskRestartResult};

pub const KIOSK_RESTART_COOLDOWN: Duration = Duration::from_secs(10);
const SSH_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const SSH_RESTART_TIMEOUT: Duration = Duration::from_secs(18);

#[derive(Debug, Clone)]
pub struct KioskControlConfig {
    pub host: String,
    pub user: String,
    pub port: u16,
    pub url: String,
    pub livez_url: String,
    pub key_path: Option<PathBuf>,
    pub known_hosts_path: Option<PathBuf>,
}

const PROBE_SCRIPT: &str = r#"
set -u
LIVEZ_URL="$1"
DISPLAY_OPEN=0
if [ -S /tmp/.X11-unix/X0 ] || DISPLAY=:0 XAUTHORITY="$HOME/.Xauthority" xset q >/dev/null 2>&1; then
  DISPLAY_OPEN=1
fi
CHROMIUM_RUNNING=0
RENDERERS=0
if pgrep -f '(^|/)(chromium|google-chrome|chromium-browser)( |$)' >/dev/null 2>&1; then
  CHROMIUM_RUNNING=1
  RENDERERS=$(ps -eo args | grep -E '(chromium|google-chrome)' | grep -- '--type=renderer' | grep -v -- '--top-chrome-webui' | grep -v -- '--extension-process' | grep -v grep | wc -l | tr -d ' ')
fi
SERVER_OK=0
if command -v curl >/dev/null 2>&1; then
  CODE=$(curl -sS -o /dev/null -w '%{http_code}' --max-time 3 "$LIVEZ_URL" 2>/dev/null || echo '000')
  if [ "$CODE" = "200" ]; then
    SERVER_OK=1
  fi
fi
printf 'DISPLAY_OPEN=%s\nCHROMIUM_RUNNING=%s\nRENDERERS=%s\nSERVER_OK=%s\n' \
  "$DISPLAY_OPEN" "$CHROMIUM_RUNNING" "${RENDERERS:-0}" "$SERVER_OK"
"#;

const RESTART_SCRIPT: &str = r#"
set -u
TARGET_URL="$1"
export DISPLAY=:0
export XAUTHORITY="$HOME/.Xauthority"

if [ ! -S /tmp/.X11-unix/X0 ]; then
  echo "RESULT=NO_DISPLAY"
  exit 1
fi

BROWSER=""
for cand in /usr/lib/chromium/chromium chromium chromium-browser google-chrome; do
  if command -v "$cand" >/dev/null 2>&1; then
    BROWSER=$(command -v "$cand")
    break
  fi
  if [ -x "$cand" ]; then
    BROWSER="$cand"
    break
  fi
done
if [ -z "$BROWSER" ]; then
  echo "RESULT=NO_BROWSER"
  exit 1
fi

pkill -TERM -f '(^|/)(chromium|chromium-browser|google-chrome)( |$)' 2>/dev/null || true
i=0
while [ "$i" -lt 10 ]; do
  if ! pgrep -f '(^|/)(chromium|chromium-browser|google-chrome)( |$)' >/dev/null 2>&1; then
    break
  fi
  sleep 0.5
  i=$((i + 1))
done
if pgrep -f '(^|/)(chromium|chromium-browser|google-chrome)( |$)' >/dev/null 2>&1; then
  pkill -KILL -f '(^|/)(chromium|chromium-browser|google-chrome)( |$)' 2>/dev/null || true
  sleep 1
fi

for prefs in "$HOME/.config/chromium/Default/Preferences" "$HOME/.config/google-chrome/Default/Preferences"; do
  if [ -f "$prefs" ] && command -v python3 >/dev/null 2>&1; then
    python3 - "$prefs" <<'PY' 2>/dev/null || true
import json, sys
p = sys.argv[1]
with open(p, "r", encoding="utf-8") as f:
    data = json.load(f)
profile = data.get("profile")
if isinstance(profile, dict):
    profile["exit_type"] = "Normal"
    profile["exited_cleanly"] = True
with open(p, "w", encoding="utf-8") as f:
    json.dump(data, f)
PY
  fi
done

# Remove stale session restore files so a single clean kiosk tab opens.
for sdir in "$HOME/.config/chromium/Default/Sessions" "$HOME/.config/google-chrome/Default/Sessions"; do
  if [ -d "$sdir" ]; then
    rm -f "$sdir"/Tabs_* "$sdir"/Session_* 2>/dev/null || true
  fi
done

nohup "$BROWSER" \
  --kiosk \
  --no-first-run \
  --no-default-browser-check \
  --noerrdialogs \
  --disable-infobars \
  --disable-session-crashed-bubble \
  --hide-crash-restore-bubble \
  --disable-dev-shm-usage \
  --disable-features=Translate \
  "$TARGET_URL" >/dev/null 2>&1 </dev/null &

sleep 2
if pgrep -f '(^|/)(chromium|chromium-browser|google-chrome)( |$)' >/dev/null 2>&1; then
  echo "RESULT=OK"
  exit 0
fi
echo "RESULT=START_FAILED"
exit 1
"#;

pub fn is_valid_kiosk_host(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.starts_with('-') {
        return false;
    }
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => v4.is_private() || v4.is_link_local() || v4.is_loopback(),
            IpAddr::V6(v6) => {
                let segs = v6.segments();
                v6.is_loopback() || (segs[0] & 0xfe00) == 0xfc00 || (segs[0] & 0xffc0) == 0xfe80
            }
        };
    }
    trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

pub fn is_valid_ssh_user(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 32 {
        return false;
    }
    let bytes = trimmed.as_bytes();
    if !(bytes[0].is_ascii_lowercase() || bytes[0] == b'_') {
        return false;
    }
    bytes
        .iter()
        .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

pub fn is_valid_kiosk_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 256 {
        return false;
    }
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return false;
    }
    trimmed.bytes().all(|b| {
        b.is_ascii_graphic()
            && !matches!(
                b,
                b'\'' | b'"' | b'`' | b'$' | b'\\' | b';' | b'|' | b'<' | b'>' | b'(' | b')'
            )
    })
}

pub fn derive_livez_url(kiosk_url: &str) -> Option<String> {
    let (scheme, rest) = kiosk_url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() {
        return None;
    }
    Some(format!("{scheme}://{authority}/livez"))
}

impl KioskControlConfig {
    pub fn from_env() -> Option<Self> {
        let host = env::var("AAVIN_KIOSK_SSH_HOST").ok()?.trim().to_string();
        let user = env::var("AAVIN_KIOSK_SSH_USER").ok()?.trim().to_string();
        let url = env::var("AAVIN_KIOSK_URL").ok()?.trim().to_string();
        if !is_valid_kiosk_host(&host) || !is_valid_ssh_user(&user) || !is_valid_kiosk_url(&url) {
            eprintln!(
                "[KioskControl] Ignoring invalid AAVIN_KIOSK_SSH_HOST / USER / URL configuration"
            );
            return None;
        }
        let port = env::var("AAVIN_KIOSK_SSH_PORT")
            .ok()
            .and_then(|s| s.trim().parse::<u16>().ok())
            .filter(|&p| p > 0)
            .unwrap_or(22);
        let key_path = env::var("AAVIN_KIOSK_SSH_KEY")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let known_hosts_path = env::var("AAVIN_KIOSK_SSH_KNOWN_HOSTS")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let livez_url = derive_livez_url(&url)?;
        Some(Self {
            host,
            user,
            port,
            url,
            livez_url,
            key_path,
            known_hosts_path,
        })
    }

    fn build_ssh_command(&self, remote_arg: &str) -> Command {
        let mut cmd = Command::new("ssh");
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .arg("-T")
            .arg("-o")
            .arg("BatchMode=yes")
            .arg("-o")
            .arg("ConnectTimeout=5")
            .arg("-o")
            .arg("ConnectionAttempts=1")
            .arg("-o")
            .arg("ServerAliveInterval=3")
            .arg("-o")
            .arg("ServerAliveCountMax=1")
            .arg("-o")
            .arg("StrictHostKeyChecking=yes")
            .arg("-p")
            .arg(self.port.to_string());
        if let Some(ref key) = self.key_path {
            cmd.arg("-o").arg("IdentitiesOnly=yes").arg("-i").arg(key);
        }
        if let Some(ref kh) = self.known_hosts_path {
            cmd.arg("-o")
                .arg(format!("UserKnownHostsFile={}", kh.display()));
        }
        cmd.arg("--")
            .arg(format!("{}@{}", self.user, self.host))
            .arg("sh")
            .arg("-s")
            .arg("--")
            .arg(remote_arg);
        cmd
    }
}

fn run_ssh_script_blocking(
    cfg: KioskControlConfig,
    script: &'static str,
    remote_arg: String,
    timeout: Duration,
) -> Result<Output, String> {
    let mut child = cfg
        .build_ssh_command(&remote_arg)
        .spawn()
        .map_err(|e| format!("Failed to invoke ssh client: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(script.as_bytes());
        let _ = stdin.flush();
    }

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stdout_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stderr_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err("SSH request timed out".to_string());
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(format!("SSH command error: {e}"));
            }
        }
    };

    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

async fn run_ssh_script(
    cfg: &KioskControlConfig,
    script: &'static str,
    remote_arg: &str,
    timeout: Duration,
) -> Result<Output, String> {
    let cfg = cfg.clone();
    let remote_arg = remote_arg.to_string();
    tokio::task::spawn_blocking(move || run_ssh_script_blocking(cfg, script, remote_arg, timeout))
        .await
        .map_err(|e| format!("SSH worker task failed: {e}"))?
}

fn parse_kv_flag(stdout: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    stdout
        .lines()
        .find_map(|line| line.trim().strip_prefix(&prefix).map(str::to_string))
}

fn compact_stderr(stderr: &[u8]) -> String {
    let raw = String::from_utf8_lossy(stderr);
    raw.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(200)
        .collect()
}

pub async fn probe_kiosk_remote(cfg: &KioskControlConfig) -> KioskProbeResult {
    match run_ssh_script(cfg, PROBE_SCRIPT, &cfg.livez_url, SSH_PROBE_TIMEOUT).await {
        Ok(out) if out.status.success() => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let display_open = parse_kv_flag(&stdout, "DISPLAY_OPEN").as_deref() == Some("1");
            let chromium_running =
                parse_kv_flag(&stdout, "CHROMIUM_RUNNING").as_deref() == Some("1");
            let tab_count = parse_kv_flag(&stdout, "RENDERERS")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(0);
            let server_ok = parse_kv_flag(&stdout, "SERVER_OK").as_deref() == Some("1");
            let message = if !display_open {
                "Kiosk laptop is reachable, but graphical display (:0) is not open.".to_string()
            } else if !server_ok {
                "Kiosk laptop is reachable, but cannot reach the vision server /livez endpoint."
                    .to_string()
            } else if !chromium_running {
                "Kiosk laptop is online, but Chromium is not running.".to_string()
            } else if tab_count > 1 {
                format!("Kiosk online with {tab_count} browser renderer tabs open.")
            } else {
                "Kiosk laptop is reachable and Chromium is running.".to_string()
            };
            KioskProbeResult {
                configured: true,
                target_host: Some(cfg.host.clone()),
                host_reachable: true,
                ssh_ok: true,
                chromium_running,
                tab_count,
                display_open,
                server_reachable_from_kiosk: server_ok,
                message,
            }
        }
        Ok(out) => {
            let err = compact_stderr(&out.stderr);
            let host_up = tokio::time::timeout(
                Duration::from_secs(2),
                tokio::net::TcpStream::connect((cfg.host.as_str(), cfg.port)),
            )
            .await
            .is_ok_and(|r| r.is_ok());
            KioskProbeResult {
                configured: true,
                target_host: Some(cfg.host.clone()),
                host_reachable: host_up,
                ssh_ok: false,
                chromium_running: false,
                tab_count: 0,
                display_open: false,
                server_reachable_from_kiosk: false,
                message: if err.is_empty() {
                    "SSH connection to kiosk laptop failed.".to_string()
                } else {
                    format!("SSH failed: {err}")
                },
            }
        }
        Err(err) => KioskProbeResult {
            configured: true,
            target_host: Some(cfg.host.clone()),
            host_reachable: false,
            ssh_ok: false,
            chromium_running: false,
            tab_count: 0,
            display_open: false,
            server_reachable_from_kiosk: false,
            message: err,
        },
    }
}

pub async fn restart_kiosk_remote(cfg: &KioskControlConfig) -> KioskRestartResult {
    match run_ssh_script(cfg, RESTART_SCRIPT, &cfg.url, SSH_RESTART_TIMEOUT).await {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let result = parse_kv_flag(&stdout, "RESULT").unwrap_or_default();
            if out.status.success() && result == "OK" {
                return KioskRestartResult {
                    success: true,
                    configured: true,
                    target_host: Some(cfg.host.clone()),
                    host_reachable: true,
                    chromium_running: true,
                    message: format!(
                        "Reopened kiosk in fullscreen mode on {} ({}).",
                        cfg.host, cfg.url
                    ),
                };
            }
            let message = match result.as_str() {
                "NO_DISPLAY" => {
                    "Kiosk laptop is reachable, but graphical session (:0) is unavailable."
                        .to_string()
                }
                "NO_BROWSER" => {
                    "No Chromium or Google Chrome executable was found on the kiosk laptop."
                        .to_string()
                }
                "START_FAILED" => {
                    "Attempted to launch Chromium on the kiosk laptop, but it did not stay running."
                        .to_string()
                }
                _ => {
                    let err = compact_stderr(&out.stderr);
                    if err.is_empty() {
                        "Failed to reopen kiosk browser over SSH.".to_string()
                    } else {
                        format!("SSH restart failed: {err}")
                    }
                }
            };
            KioskRestartResult {
                success: false,
                configured: true,
                target_host: Some(cfg.host.clone()),
                host_reachable: out.status.code().is_some() && !result.is_empty(),
                chromium_running: false,
                message,
            }
        }
        Err(err) => KioskRestartResult {
            success: false,
            configured: true,
            target_host: Some(cfg.host.clone()),
            host_reachable: false,
            chromium_running: false,
            message: err,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_kiosk_host_user_and_url_strictly() {
        assert!(is_valid_kiosk_host("192.168.1.10"));
        assert!(is_valid_kiosk_host("10.0.0.25"));
        assert!(is_valid_kiosk_host("aavin-aalumai-kiosk.local"));
        assert!(!is_valid_kiosk_host("8.8.8.8"));
        assert!(!is_valid_kiosk_host("-oProxyCommand=bad"));
        assert!(!is_valid_kiosk_host("192.168.1.10;id"));

        assert!(is_valid_ssh_user("aavin_kiosk"));
        assert!(is_valid_ssh_user("pi"));
        assert!(!is_valid_ssh_user("root;id"));
        assert!(!is_valid_ssh_user("-bad"));
        assert!(!is_valid_ssh_user(""));

        assert!(is_valid_kiosk_url("http://192.168.1.3:5000/monitor"));
        assert!(is_valid_kiosk_url("https://vision.aavin.local/monitor"));
        assert!(!is_valid_kiosk_url("file:///etc/passwd"));
        assert!(!is_valid_kiosk_url("http://192.168.1.3:5000/monitor;id"));
        assert!(!is_valid_kiosk_url("http://192.168.1.3:5000/$(id)"));
        assert_eq!(
            derive_livez_url("http://192.168.1.3:5000/monitor"),
            Some("http://192.168.1.3:5000/livez".to_string())
        );
    }
}
