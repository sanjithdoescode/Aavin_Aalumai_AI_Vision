import { useEffect, useRef } from 'react';

const DEFAULT_DISCONNECTED_PROBE_MS = 3000;
const DEFAULT_CONNECTED_CHECK_MS = 30000;
const PROBE_TIMEOUT_MS = 5000;

export interface UseKioskAutoReloadOptions {
  live: boolean;
  connected: boolean;
  streamError: boolean;
  reconnectCount: number;
  probeIntervalDisconnectedMs?: number;
  checkIntervalConnectedMs?: number;
  reloadPage?: () => void;
}

interface LivezPayload {
  live?: unknown;
  boot_id?: unknown;
}

function defaultReloadPage() {
  window.location.reload();
}

function isValidMonitorHtml(res: Response, body: string): boolean {
  if (!res.ok) return false;
  const contentType = (res.headers.get('content-type') ?? '').toLowerCase();
  if (!contentType.includes('text/html')) return false;
  return body.includes('id="root"') && /<script\b/i.test(body);
}

function extractMonitorScriptSrcs(html: string): string[] {
  const srcs: string[] = [];
  for (const match of html.matchAll(/<script\b[^>]*\bsrc="([^"]+)"/gi)) {
    const src = match[1];
    if (src && src.startsWith('/')) srcs.push(src);
  }
  return srcs;
}

async function verifyEntryScriptsReady(html: string, signal: AbortSignal): Promise<boolean> {
  const srcs = extractMonitorScriptSrcs(html);
  for (const src of srcs) {
    try {
      const res = await fetch(src, { method: 'HEAD', cache: 'no-store', signal });
      if (!res.ok) return false;
    } catch {
      return false;
    }
  }
  return true;
}

async function fetchValidMonitorHtml(signal: AbortSignal): Promise<string | null> {
  try {
    const res = await fetch('/monitor', { cache: 'no-store', signal });
    const text = await res.text();
    if (!isValidMonitorHtml(res, text)) return null;
    return text.trim();
  } catch {
    return null;
  }
}

/**
 * Keeps an unmanned kiosk display self-healing across backend restarts and
 * frontend rebuilds without flashing on transient stream hiccups.
 */
export function useKioskAutoReload({
  live,
  connected,
  streamError,
  reconnectCount,
  probeIntervalDisconnectedMs = DEFAULT_DISCONNECTED_PROBE_MS,
  checkIntervalConnectedMs = DEFAULT_CONNECTED_CHECK_MS,
  reloadPage = defaultReloadPage,
}: UseKioskAutoReloadOptions): void {
  const baselineBootIdRef = useRef<string | null | undefined>(undefined);
  const baselineHtmlRef = useRef<string | null>(null);
  const checkingRef = useRef(false);
  const queuedRef = useRef(false);
  const reloadingRef = useRef(false);
  const unmountedRef = useRef(false);
  const reloadPageRef = useRef(reloadPage);
  reloadPageRef.current = reloadPage;

  const checkForUpdatesRef = useRef<(signal: AbortSignal, queueIfBusy?: boolean) => Promise<void>>(async () => {});

  checkForUpdatesRef.current = async (signal: AbortSignal, queueIfBusy = false) => {
    if (reloadingRef.current || unmountedRef.current || signal.aborted) return;
    if (checkingRef.current) {
      if (queueIfBusy) queuedRef.current = true;
      return;
    }
    checkingRef.current = true;

    const probeController = new AbortController();
    const onParentAbort = () => probeController.abort();
    signal.addEventListener('abort', onParentAbort, { once: true });
    const timeoutId = window.setTimeout(() => probeController.abort(), PROBE_TIMEOUT_MS);

    try {
      let livezRes: Response;
      try {
        livezRes = await fetch('/livez', { cache: 'no-store', signal: probeController.signal });
      } catch {
        return;
      }
      if (!livezRes.ok || probeController.signal.aborted) return;

      let livezData: LivezPayload;
      try {
        livezData = (await livezRes.json()) as LivezPayload;
      } catch {
        return;
      }
      if (livezData?.live !== true || probeController.signal.aborted) return;

      const nextBootId =
        typeof livezData.boot_id === 'string' && livezData.boot_id.length > 0
          ? livezData.boot_id
          : null;

      let shouldReload = false;
      if (baselineBootIdRef.current === undefined) {
        baselineBootIdRef.current = nextBootId;
      } else if (nextBootId !== baselineBootIdRef.current) {
        shouldReload = true;
      }

      const html = await fetchValidMonitorHtml(probeController.signal);
      if (html === null || probeController.signal.aborted) return;

      if (baselineHtmlRef.current === null) {
        baselineHtmlRef.current = html;
      } else if (html !== baselineHtmlRef.current) {
        shouldReload = true;
      }

      if (!shouldReload) return;

      const assetsReady = await verifyEntryScriptsReady(html, probeController.signal);
      if (!assetsReady || probeController.signal.aborted || reloadingRef.current) return;

      reloadingRef.current = true;
      reloadPageRef.current();
    } finally {
      window.clearTimeout(timeoutId);
      signal.removeEventListener('abort', onParentAbort);
      checkingRef.current = false;
      if (queuedRef.current && !reloadingRef.current && !unmountedRef.current) {
        queuedRef.current = false;
        const followUp = new AbortController();
        void checkForUpdatesRef.current(followUp.signal, false);
      }
    }
  };

  useEffect(() => {
    unmountedRef.current = false;
    const controller = new AbortController();
    void checkForUpdatesRef.current(controller.signal);

    const onTrigger = () => {
      if (document.visibilityState === 'hidden') return;
      void checkForUpdatesRef.current(controller.signal, true);
    };

    window.addEventListener('online', onTrigger);
    document.addEventListener('visibilitychange', onTrigger);
    return () => {
      unmountedRef.current = true;
      window.removeEventListener('online', onTrigger);
      document.removeEventListener('visibilitychange', onTrigger);
      controller.abort();
    };
  }, []);

  useEffect(() => {
    if (reconnectCount === 0) return;
    const controller = new AbortController();
    void checkForUpdatesRef.current(controller.signal, true);
    return () => controller.abort();
  }, [reconnectCount]);

  const disconnected = !connected || streamError || !live;
  const intervalMs = disconnected ? probeIntervalDisconnectedMs : checkIntervalConnectedMs;

  useEffect(() => {
    const controller = new AbortController();
    const timer = window.setInterval(() => {
      void checkForUpdatesRef.current(controller.signal);
    }, intervalMs);
    return () => {
      window.clearInterval(timer);
      controller.abort();
    };
  }, [intervalMs]);
}
