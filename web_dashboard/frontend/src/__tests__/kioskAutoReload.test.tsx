import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { act, cleanup, render, renderHook, screen } from '@testing-library/react';
import { KioskApp } from '../kiosk/KioskApp';
import { useSSE } from '../hooks/useSSE';
import { useCameraFeed } from '../hooks/useCameraFeed';
import { useKioskAutoReload } from '../hooks/useKioskAutoReload';
import type { ProductionStats } from '../types';

class MockEventSource {
  static CONNECTING = 0;
  static OPEN = 1;
  static CLOSED = 2;
  static instances: MockEventSource[] = [];

  url: string;
  readyState: number = MockEventSource.CONNECTING;
  onopen: ((ev: Event) => void) | null = null;
  onerror: ((ev: Event) => void) | null = null;
  closed = false;
  private listeners = new Map<string, Set<(ev: MessageEvent<string>) => void>>();

  constructor(url: string) {
    this.url = url;
    MockEventSource.instances.push(this);
  }

  addEventListener(type: string, listener: (ev: MessageEvent<string>) => void) {
    let set = this.listeners.get(type);
    if (!set) {
      set = new Set();
      this.listeners.set(type, set);
    }
    set.add(listener);
  }

  removeEventListener(type: string, listener: (ev: MessageEvent<string>) => void) {
    this.listeners.get(type)?.delete(listener);
  }

  close() {
    this.closed = true;
    this.readyState = MockEventSource.CLOSED;
  }

  emitOpen() {
    this.readyState = MockEventSource.OPEN;
    this.onopen?.(new Event('open'));
  }

  emitClosedError() {
    this.readyState = MockEventSource.CLOSED;
    this.onerror?.(new Event('error'));
  }

  emitEvent(type: string, data?: unknown) {
    const ev = new MessageEvent(type, { data: data === undefined ? '' : JSON.stringify(data) });
    this.listeners.get(type)?.forEach((fn) => fn(ev));
  }
}

const VALID_MONITOR_HTML_V1 = `<!DOCTYPE html>
<html lang="en">
  <head>
    <title>Overhead Conveyor Kiosk</title>
    <script type="module" crossorigin src="/assets/monitor-v1.js"></script>
  </head>
  <body><div id="root"></div></body>
</html>`;

const VALID_MONITOR_HTML_V2 = `<!DOCTYPE html>
<html lang="en">
  <head>
    <title>Overhead Conveyor Kiosk</title>
    <script type="module" crossorigin src="/assets/monitor-v2.js"></script>
  </head>
  <body><div id="root"></div></body>
</html>`;

function minimalStats(): ProductionStats {
  return {
    shift_start: '2026-12-28 06:00:00',
    server_time: '2026-12-28 08:00:00',
    total_crates: 1,
    passed_crates: 1,
    defect_crates: 0,
    pass_rate_pct: 100,
    total_packets: 24,
    total_liters: 12,
    total_value_rs: 624,
    crate_variant_counts: {},
    variant_counts: {},
    model_mode: 'TensorRT FP16',
    gpu_vram_mb: 1000,
    gpu_total_mb: 8192,
    gpu_name: 'RTX 4060',
    camera_index: 'cctv',
    confidence_threshold: 0.4,
    auto_log_enabled: true,
    app_version: '2.0.0',
    current_frame: {
      has_crate: false,
      conveyor_state: 'MOVING',
      conveyor_speed_px: 0,
      crates_in_view: 0,
      raw_optical_packets: 0,
      temporal_smoothed_packets: 0,
      verified_packets: 0,
      total_packets: 0,
      total_liters: 0,
      total_value_rs: 0,
      is_compensated: false,
      compensation_type: 'none',
      regulation_note: '',
      regulation_confidence: 1,
      overlap_note: '',
      dominant_sku: '',
      dominant_name: '',
      dominant_id: '',
      expected_packets: 24,
      verdict: 'WAITING',
      verdict_level: 'normal',
      breakdown: {},
      fps: 30,
      latency_ms: 10,
      is_stalled: false,
      capture_fps: 30,
      inference_fps: 30,
      encode_fps: 30,
      stream_fps: 30,
      frame_age_ms: 10,
      pipeline_status: 'LIVE',
      decode_mode: 'NVDEC',
      stream_subscribers: 1,
    },
  };
}

describe('kiosk resilience and auto-reload', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    MockEventSource.instances = [];
    vi.stubGlobal('EventSource', MockEventSource);
  });

  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it('recreates EventSource and increments reconnectCount when SSE closes on 502/503', async () => {
    vi.stubGlobal('fetch', vi.fn(async () =>
      new Response(JSON.stringify(minimalStats()), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      }),
    ));

    const { result } = renderHook(() => useSSE({ monitor: true }));

    expect(MockEventSource.instances).toHaveLength(1);
    expect(result.current.reconnectCount).toBe(0);

    await act(async () => {
      MockEventSource.instances[0].emitOpen();
    });
    expect(result.current.connected).toBe(true);
    expect(result.current.reconnectCount).toBe(0);

    // Simulate Nginx 502 Bad Gateway -> browser closes EventSource permanently
    await act(async () => {
      MockEventSource.instances[0].emitClosedError();
    });
    expect(result.current.connected).toBe(false);
    expect(result.current.streamError).toBe(true);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(3000);
    });
    expect(MockEventSource.instances).toHaveLength(2);

    await act(async () => {
      MockEventSource.instances[1].emitOpen();
    });
    expect(result.current.connected).toBe(true);
    expect(result.current.reconnectCount).toBe(1);
  });

  it('updates video_feed cache-buster when reconnectKey advances even without onError', async () => {
    const { result, rerender } = renderHook(
      ({ key }: { key: number }) => useCameraFeed(key),
      { initialProps: { key: 0 } },
    );

    expect(result.current.imageProps.src).toBe('/video_feed');

    rerender({ key: 1 });
    expect(result.current.imageProps.src).not.toBe('/video_feed');
    const firstRetrySrc = result.current.imageProps.src;

    // Also verifies repeated onError keeps scheduling 3s retries
    act(() => {
      result.current.imageProps.onError();
    });
    expect(result.current.unavailable).toBe(true);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(3000);
    });
    expect(result.current.imageProps.src).not.toBe(firstRetrySrc);
    const secondRetrySrc = result.current.imageProps.src;

    act(() => {
      result.current.imageProps.onError();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3000);
    });
    expect(result.current.imageProps.src).not.toBe(secondRetrySrc);
  });

  it('reloads once when /livez boot_id changes after restart and /monitor returns 200 HTML', async () => {
    let phase: 'v1' | 'down' | 'v2' = 'v1';
    const reloadPage = vi.fn();

    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/livez')) {
        if (phase === 'down') {
          return new Response('<html>502 Bad Gateway</html>', {
            status: 502,
            headers: { 'Content-Type': 'text/html' },
          });
        }
        return new Response(
          JSON.stringify({
            status: 'alive',
            live: true,
            boot_id: phase === 'v1' ? 'boot-aaa-111' : 'boot-bbb-222',
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url === '/monitor') {
        if (phase === 'down') {
          return new Response('<html>502 Bad Gateway</html>', {
            status: 502,
            headers: { 'Content-Type': 'text/html' },
          });
        }
        return new Response(VALID_MONITOR_HTML_V1, {
          status: 200,
          headers: { 'Content-Type': 'text/html' },
        });
      }
      return new Response('', { status: 200 });
    }));

    const { rerender } = renderHook(
      (props: { live: boolean; connected: boolean; streamError: boolean; reconnectCount: number }) =>
        useKioskAutoReload({
          ...props,
          probeIntervalDisconnectedMs: 3000,
          checkIntervalConnectedMs: 30000,
          reloadPage,
        }),
      { initialProps: { live: true, connected: true, streamError: false, reconnectCount: 0 } },
    );

    // Flush initial baseline probes
    await act(async () => {
      for (let i = 0; i < 8; i++) await Promise.resolve();
    });
    expect(reloadPage).not.toHaveBeenCalled();

    // Server goes down (502): must NOT reload onto error page
    phase = 'down';
    rerender({ live: false, connected: false, streamError: true, reconnectCount: 0 });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(6500);
    });
    expect(reloadPage).not.toHaveBeenCalled();

    // Server comes back up with a new boot_id -> reload once
    phase = 'v2';
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3000);
    });
    expect(reloadPage).toHaveBeenCalledTimes(1);

    // Further polls must NOT call reloadPage a second time
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10000);
    });
    expect(reloadPage).toHaveBeenCalledTimes(1);
  });

  it('does not reload on transient SSE reconnect when boot_id and monitor.html are unchanged', async () => {
    const reloadPage = vi.fn();

    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/livez')) {
        return new Response(
          JSON.stringify({ status: 'alive', live: true, boot_id: 'boot-same-111' }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url === '/monitor') {
        return new Response(VALID_MONITOR_HTML_V1, {
          status: 200,
          headers: { 'Content-Type': 'text/html' },
        });
      }
      return new Response('', { status: 200 });
    }));

    const { rerender } = renderHook(
      (props: { live: boolean; connected: boolean; streamError: boolean; reconnectCount: number }) =>
        useKioskAutoReload({
          ...props,
          probeIntervalDisconnectedMs: 3000,
          checkIntervalConnectedMs: 30000,
          reloadPage,
        }),
      { initialProps: { live: true, connected: true, streamError: false, reconnectCount: 0 } },
    );

    await act(async () => {
      for (let i = 0; i < 8; i++) await Promise.resolve();
    });

    // Simulate transient SSE lag reconnect
    rerender({ live: true, connected: true, streamError: false, reconnectCount: 1 });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60000);
    });

    expect(reloadPage).not.toHaveBeenCalled();
  });

  it('reloads when monitor.html bundle changes on disk without server restart after verifying entry script', async () => {
    let monitorHtml = VALID_MONITOR_HTML_V1;
    let entryScriptReady = false;
    const reloadPage = vi.fn();

    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/livez')) {
        return new Response(
          JSON.stringify({ status: 'alive', live: true, boot_id: 'boot-same-111' }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.includes('/assets/monitor-v2.js')) {
        return new Response(entryScriptReady ? '// v2' : 'Not found', {
          status: entryScriptReady ? 200 : 404,
        });
      }
      if (url === '/monitor') {
        return new Response(monitorHtml, {
          status: 200,
          headers: { 'Content-Type': 'text/html' },
        });
      }
      return new Response('', { status: 200 });
    }));

    renderHook(() =>
      useKioskAutoReload({
        live: true,
        connected: true,
        streamError: false,
        reconnectCount: 0,
        probeIntervalDisconnectedMs: 3000,
        checkIntervalConnectedMs: 30000,
        reloadPage,
      }),
    );

    await act(async () => {
      for (let i = 0; i < 8; i++) await Promise.resolve();
    });

    // New monitor.html written while entry asset is still missing -> must wait
    monitorHtml = VALID_MONITOR_HTML_V2;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(30000);
    });
    expect(reloadPage).not.toHaveBeenCalled();

    // Entry asset finishes writing -> next check reloads cleanly
    entryScriptReady = true;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(30000);
    });
    expect(reloadPage).toHaveBeenCalledTimes(1);
  });

  it('wires KioskApp end-to-end: recovers SSE after 502, busts camera feed, and reloads on server restart', async () => {
    let phase: 'v1' | 'down' | 'v2' = 'v1';
    const reloadPage = vi.fn();

    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/api/stats')) {
        if (phase === 'down') {
          return new Response('<html>502 Bad Gateway</html>', { status: 502 });
        }
        return new Response(JSON.stringify(minimalStats()), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.includes('/livez')) {
        if (phase === 'down') {
          return new Response('<html>502 Bad Gateway</html>', { status: 502 });
        }
        return new Response(
          JSON.stringify({
            status: 'alive',
            live: true,
            boot_id: phase === 'v1' ? 'boot-kiosk-1' : 'boot-kiosk-2',
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url === '/monitor') {
        if (phase === 'down') {
          return new Response('<html>502 Bad Gateway</html>', { status: 502 });
        }
        return new Response(VALID_MONITOR_HTML_V1, {
          status: 200,
          headers: { 'Content-Type': 'text/html' },
        });
      }
      return new Response('', { status: 200 });
    }));

    render(<KioskApp reloadPage={reloadPage} />);
    await act(async () => {
      for (let i = 0; i < 8; i++) await Promise.resolve();
    });

    await act(async () => {
      MockEventSource.instances[0].emitOpen();
      MockEventSource.instances[0].emitEvent('tick', minimalStats());
    });

    const img = screen.getByAltText('Overhead view of the conveyor inspection line') as HTMLImageElement;
    expect(img.getAttribute('src')).toBe('/video_feed');
    expect(reloadPage).not.toHaveBeenCalled();

    // Server restarts with Nginx 502 in between
    phase = 'down';
    await act(async () => {
      MockEventSource.instances[0].emitClosedError();
    });
    expect(screen.getByText('Reconnecting')).toBeTruthy();

    // Server comes back up on same boot first -> SSE reconnects & camera URL is cache-busted (no reload)
    phase = 'v1';
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2600);
      for (let i = 0; i < 8; i++) await Promise.resolve();
    });
    expect(MockEventSource.instances.length).toBeGreaterThanOrEqual(2);
    await act(async () => {
      MockEventSource.instances[1].emitOpen();
      for (let i = 0; i < 8; i++) await Promise.resolve();
    });
    expect(img.getAttribute('src')).toMatch(/^\/video_feed\?retry=\d+$/);
    expect(reloadPage).not.toHaveBeenCalled();

    // Now simulate actual new process restart -> boot_id changes -> reloads once
    phase = 'down';
    await act(async () => {
      MockEventSource.instances[1].emitClosedError();
    });
    phase = 'v2';
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3100);
      for (let i = 0; i < 8; i++) await Promise.resolve();
    });
    expect(reloadPage).toHaveBeenCalledTimes(1);
  });

  it('BUG-19: detects deployment completed before first probe via DOM build_id/asset baseline', async () => {
    const reloadPage = vi.fn();
    const meta = document.createElement('meta');
    meta.setAttribute('name', 'aavin-build-id');
    meta.setAttribute('content', 'build-v1');
    document.head.appendChild(meta);

    try {
      vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
        const url = String(input);
        if (url.includes('/livez')) {
          return new Response(
            JSON.stringify({ status: 'alive', live: true, boot_id: 'boot-same' }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url === '/monitor') {
          return new Response(
            `<!doctype html><html><head><meta name="aavin-build-id" content="build-v2" /></head><body><div id="root"></div><script type="module" src="/assets/monitor-v2.js"></script></body></html>`,
            { status: 200, headers: { 'Content-Type': 'text/html' } },
          );
        }
        if (url.includes('/assets/monitor-v2.js')) {
          return new Response('// v2', { status: 200, headers: { 'Content-Type': 'application/javascript' } });
        }
        return new Response('', { status: 200 });
      }));

      renderHook(() =>
        useKioskAutoReload({
          live: true,
          connected: true,
          streamError: false,
          reconnectCount: 0,
          probeIntervalDisconnectedMs: 3000,
          checkIntervalConnectedMs: 30000,
          reloadPage,
        }),
      );

      await act(async () => {
        for (let i = 0; i < 10; i++) await Promise.resolve();
      });
      expect(reloadPage).toHaveBeenCalledTimes(1);
    } finally {
      meta.remove();
    }
  });

  it('BUG-19: blocks reload on missing modulepreload/CSS or HTML returned for JS', async () => {
    const reloadPage = vi.fn();
    let scenario: 'v1' | 'missing_css' | 'missing_preload' | 'html_for_js' | 'ready' = 'v1';

    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/livez')) {
        return new Response(
          JSON.stringify({ status: 'alive', live: true, boot_id: 'boot-same' }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url === '/monitor') {
        const html = scenario === 'v1'
          ? VALID_MONITOR_HTML_V1
          : `<!doctype html><html><head><link rel="modulepreload" href="/assets/vendor-v2.js" /><link rel="stylesheet" href="/assets/style-v2.css" /></head><body><div id="root"></div><script type="module" src="/assets/monitor-v2.js"></script></body></html>`;
        return new Response(html, { status: 200, headers: { 'Content-Type': 'text/html' } });
      }
      if (url.includes('/assets/style-v2.css')) {
        return scenario === 'missing_css'
          ? new Response('missing', { status: 404 })
          : new Response('body{}', { status: 200, headers: { 'Content-Type': 'text/css' } });
      }
      if (url.includes('/assets/vendor-v2.js')) {
        return scenario === 'missing_preload'
          ? new Response('missing', { status: 404 })
          : new Response('// vendor', { status: 200, headers: { 'Content-Type': 'application/javascript' } });
      }
      if (url.includes('/assets/monitor-v2.js')) {
        return scenario === 'html_for_js'
          ? new Response('<!doctype html><html>SPA fallback</html>', { status: 200, headers: { 'Content-Type': 'text/html' } })
          : new Response('// v2', { status: 200, headers: { 'Content-Type': 'application/javascript' } });
      }
      return new Response('', { status: 200 });
    }));

    renderHook(() =>
      useKioskAutoReload({
        live: true,
        connected: true,
        streamError: false,
        reconnectCount: 0,
        probeIntervalDisconnectedMs: 3000,
        checkIntervalConnectedMs: 30000,
        reloadPage,
      }),
    );

    await act(async () => {
      for (let i = 0; i < 8; i++) await Promise.resolve();
    });

    for (const bad of ['missing_css', 'missing_preload', 'html_for_js'] as const) {
      scenario = bad;
      await act(async () => {
        await vi.advanceTimersByTimeAsync(30000);
        for (let i = 0; i < 8; i++) await Promise.resolve();
      });
      expect(reloadPage).not.toHaveBeenCalled();
    }

    scenario = 'ready';
    await act(async () => {
      await vi.advanceTimersByTimeAsync(30000);
      for (let i = 0; i < 8; i++) await Promise.resolve();
    });
    expect(reloadPage).toHaveBeenCalledTimes(1);
  });

  it('BUG-19: aborts queued follow-up probe on unmount and handles flapping/reload-once', async () => {
    const reloadPage = vi.fn();
    let releaseFirstProbe!: (r: Response) => void;
    const queuedSignals: AbortSignal[] = [];
    let callCount = 0;

    vi.stubGlobal('fetch', vi.fn((input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.includes('/livez')) {
        callCount += 1;
        if (callCount === 1) {
          return new Promise<Response>((resolve) => {
            releaseFirstProbe = resolve;
          });
        }
        if (init?.signal) queuedSignals.push(init.signal);
        // Hold the queued follow-up request pending while component unmounts
        return new Promise<Response>(() => {});
      }
      return Promise.resolve(new Response(VALID_MONITOR_HTML_V2, { status: 200, headers: { 'Content-Type': 'text/html' } }));
    }));

    const { unmount } = renderHook(() =>
      useKioskAutoReload({
        live: true,
        connected: true,
        streamError: false,
        reconnectCount: 0,
        reloadPage,
      }),
    );

    // Queue a follow-up check via online trigger while first probe is still in-flight
    await act(async () => {
      window.dispatchEvent(new Event('online'));
      releaseFirstProbe(
        new Response(JSON.stringify({ status: 'alive', live: true, boot_id: 'boot-1' }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        }),
      );
      await Promise.resolve();
    });

    // Unmount immediately while queued follow-up is running -> must abort its AbortSignal
    unmount();
    await act(async () => {
      for (let i = 0; i < 8; i++) await Promise.resolve();
    });
    expect(queuedSignals.length).toBeGreaterThanOrEqual(1);
    expect(queuedSignals.every((s) => s.aborted)).toBe(true);
    expect(reloadPage).not.toHaveBeenCalled();

    // Separate test: flapping boot_id (boot-1 -> boot-2 (monitor 502) -> boot-1) never reloads,
    // and valid ready boot-2 reloads strictly once across subsequent intervals.
    const reloadOnce = vi.fn();
    let bootSeq = ['boot-1', 'boot-2', 'boot-1', 'boot-2', 'boot-2'];
    let idx = 0;
    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/livez')) {
        const boot = bootSeq[Math.min(idx, bootSeq.length - 1)];
        idx += 1;
        return new Response(JSON.stringify({ status: 'alive', live: true, boot_id: boot }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url === '/monitor') {
        if (idx === 2) {
          return new Response('<html>502</html>', { status: 502 });
        }
        return new Response(VALID_MONITOR_HTML_V1, { status: 200, headers: { 'Content-Type': 'text/html' } });
      }
      return new Response('', { status: 200 });
    }));

    renderHook(() =>
      useKioskAutoReload({
        live: true,
        connected: true,
        streamError: false,
        reconnectCount: 0,
        probeIntervalDisconnectedMs: 3000,
        checkIntervalConnectedMs: 30000,
        reloadPage: reloadOnce,
      }),
    );

    await act(async () => {
      for (let i = 0; i < 8; i++) await Promise.resolve();
    });
    expect(reloadOnce).not.toHaveBeenCalled();

    // Second check sees boot-2 with 502 monitor -> no reload
    await act(async () => {
      await vi.advanceTimersByTimeAsync(30000);
      for (let i = 0; i < 8; i++) await Promise.resolve();
    });
    expect(reloadOnce).not.toHaveBeenCalled();

    // Third check flaps back to boot-1 -> no reload
    await act(async () => {
      await vi.advanceTimersByTimeAsync(30000);
      for (let i = 0; i < 8; i++) await Promise.resolve();
    });
    expect(reloadOnce).not.toHaveBeenCalled();

    // Fourth check sees ready boot-2 -> reloads strictly once even if another interval fires
    await act(async () => {
      await vi.advanceTimersByTimeAsync(30000);
      await vi.advanceTimersByTimeAsync(30000);
      for (let i = 0; i < 8; i++) await Promise.resolve();
    });
    expect(reloadOnce).toHaveBeenCalledTimes(1);
  });
});
