import { useEffect, useRef } from 'react';

const KIOSK_CLIENT_ID_STORAGE_KEY = 'aavin_kiosk_client_id';
const DEFAULT_HEARTBEAT_INTERVAL_MS = 10_000;
const HEARTBEAT_TIMEOUT_MS = 5_000;

let fallbackClientId: string | null = null;

function generateClientId(): string {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
    return `kiosk-${crypto.randomUUID().replace(/-/g, '').slice(0, 16)}`;
  }
  return `kiosk-${Math.random().toString(36).slice(2, 10)}${Date.now().toString(36).slice(-6)}`;
}

export function getOrCreateKioskClientId(): string {
  try {
    const existing = window.localStorage.getItem(KIOSK_CLIENT_ID_STORAGE_KEY)?.trim();
    if (existing && /^[a-zA-Z0-9_-]{1,64}$/.test(existing)) {
      return existing;
    }
    const created = generateClientId();
    window.localStorage.setItem(KIOSK_CLIENT_ID_STORAGE_KEY, created);
    return created;
  } catch {
    if (!fallbackClientId) fallbackClientId = generateClientId();
    return fallbackClientId;
  }
}

export interface UseKioskHeartbeatOptions {
  live: boolean;
  cameraOk: boolean;
  kioskLocked: boolean;
  fullscreen: boolean;
  enabled?: boolean;
  intervalMs?: number;
  timeoutMs?: number;
}

/**
 * Reports the kiosk page's live visibility and rendering health to the server
 * so remote operators can verify the on-site LAN display is actively running.
 */
export function useKioskHeartbeat({
  live,
  cameraOk,
  kioskLocked,
  fullscreen,
  enabled = true,
  intervalMs = DEFAULT_HEARTBEAT_INTERVAL_MS,
  timeoutMs = HEARTBEAT_TIMEOUT_MS,
}: UseKioskHeartbeatOptions): void {
  const stateRef = useRef({ live, cameraOk, kioskLocked, fullscreen });
  stateRef.current = { live, cameraOk, kioskLocked, fullscreen };
  const sendRef = useRef<() => void>(() => {});
  const didMountEffectRef = useRef(false);

  useEffect(() => {
    if (!enabled) return;
    const clientId = getOrCreateKioskClientId();
    let disposed = false;
    let inFlight = false;
    let pending = false;
    let activeController: AbortController | null = null;
    let activeTimeoutId: number | undefined;

    const clearActiveRequest = () => {
      if (activeTimeoutId !== undefined) {
        window.clearTimeout(activeTimeoutId);
        activeTimeoutId = undefined;
      }
      if (activeController) {
        activeController.abort();
        activeController = null;
      }
    };

    const sendHeartbeat = () => {
      if (disposed) return;
      if (inFlight) {
        pending = true;
        return;
      }
      inFlight = true;
      const controller = new AbortController();
      activeController = controller;
      let settled = false;

      const finish = () => {
        if (settled) return;
        settled = true;
        if (activeTimeoutId !== undefined) {
          window.clearTimeout(activeTimeoutId);
          activeTimeoutId = undefined;
        }
        if (activeController === controller) {
          activeController = null;
        }
        inFlight = false;
        if (pending && !disposed) {
          pending = false;
          sendHeartbeat();
        }
      };

      activeTimeoutId = window.setTimeout(() => {
        controller.abort();
        // Release the in-flight lock even if a stalled transport delays promise rejection.
        finish();
      }, timeoutMs);

      const current = stateRef.current;
      const payload = {
        client_id: clientId,
        page: typeof window !== 'undefined' ? window.location.pathname || '/monitor' : '/monitor',
        visible: typeof document !== 'undefined' ? document.visibilityState === 'visible' : true,
        focused: typeof document !== 'undefined' && typeof document.hasFocus === 'function' ? document.hasFocus() : false,
        fullscreen: current.fullscreen || (typeof document !== 'undefined' && Boolean(document.fullscreenElement)),
        live: current.live,
        camera_ok: current.cameraOk,
        kiosk_locked: current.kioskLocked,
      };
      void fetch('/api/kiosk/heartbeat', {
        method: 'POST',
        credentials: 'same-origin',
        cache: 'no-store',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(payload),
        signal: controller.signal,
      })
        .catch(() => {
          // Heartbeat failures must never interrupt the kiosk display.
        })
        .finally(finish);
    };

    sendRef.current = sendHeartbeat;
    sendHeartbeat();
    const timer = window.setInterval(sendHeartbeat, intervalMs);
    const onStateEvent = () => sendHeartbeat();
    document.addEventListener('visibilitychange', onStateEvent);
    window.addEventListener('focus', onStateEvent);
    window.addEventListener('blur', onStateEvent);
    document.addEventListener('fullscreenchange', onStateEvent);

    return () => {
      disposed = true;
      sendRef.current = () => {};
      window.clearInterval(timer);
      clearActiveRequest();
      document.removeEventListener('visibilitychange', onStateEvent);
      window.removeEventListener('focus', onStateEvent);
      window.removeEventListener('blur', onStateEvent);
      document.removeEventListener('fullscreenchange', onStateEvent);
    };
  }, [enabled, intervalMs, timeoutMs]);

  useEffect(() => {
    if (!enabled) return;
    if (!didMountEffectRef.current) {
      didMountEffectRef.current = true;
      return;
    }
    sendRef.current();
  }, [enabled, live, cameraOk, kioskLocked, fullscreen]);
}
