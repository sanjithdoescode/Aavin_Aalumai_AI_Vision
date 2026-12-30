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

type AssetKind = 'script' | 'style';

interface MonitorAssetRef {
  kind: AssetKind;
  src: string;
}

function isValidMonitorHtml(res: Response, body: string): boolean {
  if (!res.ok) return false;
  const contentType = (res.headers.get('content-type') ?? '').toLowerCase();
  if (!contentType.includes('text/html')) return false;
  return body.includes('id="root"') && /<script\b/i.test(body);
}

function extractBuildId(html: string): string | null {
  const m = html.match(/<meta\b[^>]*\bname=["']aavin-build-id["'][^>]*\bcontent=["']([^"']+)["']/i)
    ?? html.match(/<meta\b[^>]*\bcontent=["']([^"']+)["'][^>]*\bname=["']aavin-build-id["']/i);
  return m?.[1]?.trim() || null;
}

function extractMonitorAssets(html: string): MonitorAssetRef[] {
  const assets: MonitorAssetRef[] = [];
  const seen = new Set<string>();
  for (const match of html.matchAll(/<script\b[^>]*\bsrc="([^"]+)"/gi)) {
    const src = match[1];
    if (src && src.startsWith('/') && !seen.has(`script:${src}`)) {
      seen.add(`script:${src}`);
      assets.push({ kind: 'script', src });
    }
  }
  for (const match of html.matchAll(/<link\b[^>]*\brel="([^"]+)"[^>]*\bhref="([^"]+)"/gi)) {
    const rel = (match[1] ?? '').toLowerCase();
    const href = match[2];
    if (!href || !href.startsWith('/')) continue;
    if (rel.split(/\s+/).includes('modulepreload') && !seen.has(`script:${href}`)) {
      seen.add(`script:${href}`);
      assets.push({ kind: 'script', src: href });
    } else if (rel.split(/\s+/).includes('stylesheet') && !seen.has(`style:${href}`)) {
      seen.add(`style:${href}`);
      assets.push({ kind: 'style', src: href });
    }
  }
  for (const match of html.matchAll(/<link\b[^>]*\bhref="([^"]+)"[^>]*\brel="([^"]+)"/gi)) {
    const href = match[1];
    const rel = (match[2] ?? '').toLowerCase();
    if (!href || !href.startsWith('/')) continue;
    if (rel.split(/\s+/).includes('modulepreload') && !seen.has(`script:${href}`)) {
      seen.add(`script:${href}`);
      assets.push({ kind: 'script', src: href });
    } else if (rel.split(/\s+/).includes('stylesheet') && !seen.has(`style:${href}`)) {
      seen.add(`style:${href}`);
      assets.push({ kind: 'style', src: href });
    }
  }
  return assets;
}

function hasValidAssetMime(kind: AssetKind, contentTypeRaw: string | null): boolean {
  const ct = (contentTypeRaw ?? '').toLowerCase();
  if (!ct) return true;
  if (ct.includes('html') || ct.includes('xhtml') || ct.includes('json') || ct.includes('xml')) {
    return false;
  }
  if (kind === 'script') {
    return ct.includes('javascript') || ct.includes('ecmascript') || ct.includes('text/plain');
  }
  return ct.includes('css') || ct.includes('text/plain');
}

async function verifyMonitorAssetsReady(html: string, signal: AbortSignal): Promise<boolean> {
  const assets = extractMonitorAssets(html);
  for (const asset of assets) {
    try {
      const res = await fetch(asset.src, { method: 'HEAD', cache: 'no-store', signal });
      if (!res.ok) return false;
      if (!hasValidAssetMime(asset.kind, res.headers.get('content-type'))) return false;
    } catch {
      return false;
    }
  }
  return true;
}

function computeHtmlSignature(html: string): string {
  const buildId = extractBuildId(html);
  const assets = extractMonitorAssets(html).map((a) => `${a.kind}:${a.src}`).join(',');
  return buildId ? `id:${buildId}|${assets}` : `raw:${html.trim()}`;
}

function readInitialDomBaseline(): { buildId: string | null; assetsSig: string | null } {
  if (typeof document === 'undefined') return { buildId: null, assetsSig: null };
  const buildId = document.querySelector('meta[name="aavin-build-id"]')?.getAttribute('content')?.trim() || null;
  const assetRefs: string[] = [];
  document.querySelectorAll('script[src^="/assets/"]').forEach((el) => {
    const src = el.getAttribute('src');
    if (src) assetRefs.push(`script:${src}`);
  });
  document.querySelectorAll('link[rel="modulepreload"][href^="/assets/"]').forEach((el) => {
    const href = el.getAttribute('href');
    if (href) assetRefs.push(`script:${href}`);
  });
  document.querySelectorAll('link[rel="stylesheet"][href^="/assets/"]').forEach((el) => {
    const href = el.getAttribute('href');
    if (href) assetRefs.push(`style:${href}`);
  });
  return {
    buildId,
    assetsSig: assetRefs.length > 0 ? assetRefs.join(',') : null,
  };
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
  const domBaselineRef = useRef(readInitialDomBaseline());
  const failedAssetAttemptsRef = useRef<{signature: string; count: number; retryAt: number} | null>(null);
  const mountControllerRef = useRef<AbortController | null>(null);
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
    const mountSig = mountControllerRef.current?.signal;
    const onAbort = () => probeController.abort();
    signal.addEventListener('abort', onAbort, { once: true });
    mountSig?.addEventListener('abort', onAbort, { once: true });
    if (signal.aborted || mountSig?.aborted) {
      probeController.abort();
    }
    const timeoutId = window.setTimeout(() => probeController.abort(), PROBE_TIMEOUT_MS);

    try {
      let livezRes: Response;
      try {
        livezRes = await fetch('/livez', { cache: 'no-store', signal: probeController.signal });
      } catch {
        return;
      }
      if (!livezRes.ok || probeController.signal.aborted || unmountedRef.current) return;

      let livezData: LivezPayload;
      try {
        livezData = (await livezRes.json()) as LivezPayload;
      } catch {
        return;
      }
      if (livezData?.live !== true || probeController.signal.aborted || unmountedRef.current) return;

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
      if (html === null || probeController.signal.aborted || unmountedRef.current) return;

      const domBaseline = domBaselineRef.current;
      const htmlSig = computeHtmlSignature(html);
      if (baselineHtmlRef.current === null) {
        const nextBuildId = extractBuildId(html);
        const nextAssetsSig = extractMonitorAssets(html)
          .filter((a) => a.src.startsWith('/assets/'))
          .map((a) => `${a.kind}:${a.src}`)
          .join(',');
        if (domBaseline.buildId && nextBuildId && nextBuildId !== domBaseline.buildId) {
          baselineHtmlRef.current = `dom:${domBaseline.buildId}`;
          shouldReload = true;
        } else if (domBaseline.assetsSig && nextAssetsSig && nextAssetsSig !== domBaseline.assetsSig) {
          baselineHtmlRef.current = `dom:${domBaseline.assetsSig}`;
          shouldReload = true;
        } else {
          baselineHtmlRef.current = html;
        }
      } else if (html !== baselineHtmlRef.current) {
        shouldReload = true;
      }

      if (!shouldReload) return;

      const last = failedAssetAttemptsRef.current;
      const same = last?.signature === htmlSig;
      if (same && performance.now() < last.retryAt) return;
      const failedCount = same ? last.count : 0;

      const assetsReady = await verifyMonitorAssetsReady(html, probeController.signal);
      if (!assetsReady) {
        if (probeController.signal.aborted) return;
        failedAssetAttemptsRef.current = {
          signature: htmlSig,
          count: Math.min(failedCount + 1, 12),
          retryAt: performance.now() + Math.min(60000, 500 * 2 ** failedCount),
        };
        return;
      }
      if (probeController.signal.aborted || unmountedRef.current || reloadingRef.current) return;

      failedAssetAttemptsRef.current = null;
      reloadingRef.current = true;
      reloadPageRef.current();
    } finally {
      window.clearTimeout(timeoutId);
      signal.removeEventListener('abort', onAbort);
      mountSig?.removeEventListener('abort', onAbort);
      checkingRef.current = false;
      if (queuedRef.current && !reloadingRef.current && !unmountedRef.current) {
        queuedRef.current = false;
        const mountSig = mountControllerRef.current?.signal;
        if (mountSig && !mountSig.aborted) {
          void checkForUpdatesRef.current(mountSig, false);
        }
      }
    }
  };

  useEffect(() => {
    unmountedRef.current = false;
    const controller = new AbortController();
    mountControllerRef.current = controller;
    void checkForUpdatesRef.current(controller.signal);

    const onTrigger = (event: Event) => {
      if (event.type === "online") failedAssetAttemptsRef.current = null;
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
      if (mountControllerRef.current === controller) {
        mountControllerRef.current = null;
      }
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
