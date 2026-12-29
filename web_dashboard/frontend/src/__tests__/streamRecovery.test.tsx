import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { renderHook, render, act, cleanup, screen } from '@testing-library/react';
import { useSSE } from '../hooks/useSSE';
import { useCameraFeed } from '../hooks/useCameraFeed';
import { KioskApp } from '../kiosk/KioskApp';
import type { ProductionStats } from '../types';

class MockEventSource {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSED = 2;
  static instances: MockEventSource[] = [];

  url: string;
  readyState: number = MockEventSource.CONNECTING;
  onopen: ((ev: Event) => void) | null = null;
  onerror: ((ev: Event) => void) | null = null;
  private listeners = new Map<string, Array<(ev: MessageEvent<string>) => void>>();
  closed = false;

  constructor(url: string) {
    this.url = url;
    MockEventSource.instances.push(this);
  }

  addEventListener(type: string, cb: EventListenerOrEventListenerObject) {
    const fn = typeof cb === 'function' ? cb : cb.handleEvent.bind(cb);
    const arr = this.listeners.get(type) ?? [];
    arr.push(fn as (ev: MessageEvent<string>) => void);
    this.listeners.set(type, arr);
  }

  close() {
    this.closed = true;
    this.readyState = MockEventSource.CLOSED;
  }

  emitOpen() {
    this.readyState = MockEventSource.OPEN;
    this.onopen?.(new Event('open'));
  }

  emitEvent(type: string, data: unknown) {
    const ev = new MessageEvent(type, { data: typeof data === 'string' ? data : JSON.stringify(data) });
    for (const cb of this.listeners.get(type) ?? []) cb(ev);
  }
}

function makeStats(
  verdict = 'PASSED (12.0L / 24 Pkts)',
  level: 'pass' | 'warn' | 'defect' | 'normal' = 'pass',
  frameId = 10,
): ProductionStats {
  return {
    shift_start: '2026-12-28T09:00:00',
    server_time: '2026-12-28T10:00:00',
    total_crates: 1,
    passed_crates: 1,
    defect_crates: 0,
    pass_rate_pct: 100,
    total_packets: 24,
    total_liters: 12.0,
    total_value_rs: 528.0,
    crate_variant_counts: { blue_500: 1 },
    variant_counts: { blue_500: 24 },
    model_mode: 'TensorRT FP16',
    gpu_vram_mb: 1200,
    gpu_total_mb: 8192,
    gpu_name: 'RTX 3050',
    camera_index: 'cctv',
    confidence_threshold: 0.45,
    auto_log_enabled: true,
    persistence_ok: true,
    source_frame_id: frameId,
    source_generation: 1,
    source_state: 'ready',
    app_version: '2.0',
    current_frame: {
      has_crate: true,
      conveyor_state: 'MOVING',
      conveyor_speed_px: 2.0,
      crates_in_view: 1,
      raw_optical_packets: 24,
      temporal_smoothed_packets: 24,
      verified_packets: 24,
      total_packets: 24,
      total_liters: 12.0,
      total_value_rs: 528.0,
      is_compensated: false,
      compensation_type: 'DIRECT',
      regulation_note: 'ok',
      regulation_confidence: 1,
      overlap_note: '',
      dominant_sku: 'blue_500',
      dominant_name: 'Aavin Delite 500ml',
      dominant_id: 'blue_500',
      expected_packets: 24,
      verdict,
      verdict_level: level,
      breakdown: { blue_500: 24 },
      fps: 30,
      latency_ms: 10,
      is_stalled: false,
      capture_fps: 30,
      inference_fps: 30,
      encode_fps: 30,
      stream_fps: 30,
      frame_age_ms: 12,
      pipeline_status: 'LIVE',
      decode_mode: 'NVDEC',
      stream_subscribers: 1,
    },
  };
}

describe('BUG-20 silent stream recovery', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    MockEventSource.instances = [];
    vi.stubGlobal('EventSource', MockEventSource);
    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/livez')) {
        return new Response(JSON.stringify({ status: 'alive', live: true, boot_id: 'boot-1' }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url === '/monitor') {
        return new Response('<!doctype html><body><div id="root"></div><script src="/assets/m.js"></script></body>', {
          status: 200,
          headers: { 'Content-Type': 'text/html' },
        });
      }
      return new Response(JSON.stringify(makeStats()), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }));
  });

  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it('closes and recreates EventSource when opened silently with zero ticks, ignoring late old callbacks', async () => {
    const { result, unmount } = renderHook(() => useSSE({ monitor: true }));
    expect(MockEventSource.instances).toHaveLength(1);
    const first = MockEventSource.instances[0];

    await act(async () => {
      first.emitOpen();
    });
    expect(result.current.live).toBe(false);

    // Advance past silent open deadline + bounded reconnect jitter
    await act(async () => {
      await vi.advanceTimersByTimeAsync(9000);
    });
    expect(first.closed).toBe(true);
    expect(MockEventSource.instances.length).toBeGreaterThanOrEqual(2);
    expect(result.current.streamError || !result.current.live).toBe(true);

    const second = MockEventSource.instances[MockEventSource.instances.length - 1];
    // Late tick on superseded EventSource must NOT make stream live
    await act(async () => {
      first.emitEvent('tick', makeStats('OLD', 'defect'));
    });
    expect(result.current.live).toBe(false);

    await act(async () => {
      second.emitOpen();
      second.emitEvent('tick', makeStats());
    });
    expect(result.current.live).toBe(true);

    unmount();
    expect(vi.getTimerCount()).toBe(0);
  });

  it('recreates EventSource after one tick followed by silence and rehydrates on recovery', async () => {
    const { result, unmount } = renderHook(() => useSSE({ monitor: false }));
    const es1 = MockEventSource.instances[0];
    await act(async () => {
      es1.emitOpen();
      es1.emitEvent('tick', makeStats());
    });
    expect(result.current.live).toBe(true);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(8000);
    });
    expect(result.current.live).toBe(false);
    expect(es1.closed).toBe(true);
    expect(MockEventSource.instances.length).toBeGreaterThanOrEqual(2);

    const fetchMock = globalThis.fetch as ReturnType<typeof vi.fn>;
    const callsBeforeOpen = fetchMock.mock.calls.length;
    const es2 = MockEventSource.instances[MockEventSource.instances.length - 1];
    await act(async () => {
      es2.emitOpen();
      es2.emitEvent('tick', makeStats('PASS 2', 'pass', 11));
      for (let i = 0; i < 6; i++) await Promise.resolve();
    });
    expect(result.current.live).toBe(true);
    expect(fetchMock.mock.calls.length).toBeGreaterThan(callsBeforeOpen);

    unmount();
    expect(vi.getTimerCount()).toBe(0);
  });

  it('recovers useCameraFeed when first image never finishes loading while never churning healthy streams', async () => {
    const { result, rerender, unmount } = renderHook(
      (props: { reconnectKey: number; live: boolean; stalled: boolean }) =>
        useCameraFeed(props.reconnectKey, { live: props.live, stalled: props.stalled }),
      { initialProps: { reconnectKey: 0, live: true, stalled: false } },
    );

    expect(result.current.imageProps.src).toBe('/video_feed');
    expect(result.current.unavailable).toBe(false);

    // First image hangs past initial load deadline -> shows unavailable/stale and bumps retry
    await act(async () => {
      await vi.advanceTimersByTimeAsync(8000);
    });
    expect(result.current.unavailable).toBe(true);
    expect(result.current.imageProps.src).toMatch(/^\/video_feed\?retry=\d+$/);

    // Stream loads -> healthy stream stays stable across 90s without periodic replacement
    act(() => {
      result.current.imageProps.onLoad();
    });
    expect(result.current.unavailable).toBe(false);
    const stableSrc = result.current.imageProps.src;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(90000);
    });
    expect(result.current.imageProps.src).toBe(stableSrc);

    // Telemetry stalls -> marks stale and refreshes on recovery
    rerender({ reconnectKey: 0, live: true, stalled: true });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(4000);
    });
    rerender({ reconnectKey: 0, live: true, stalled: false });
    expect(result.current.imageProps.src).not.toBe(stableSrc);

    unmount();
  });

  it('does not retain a stale green PASS verdict in KioskApp when initial image load hangs even while SSE ticks', async () => {
    render(<KioskApp />);
    const es = MockEventSource.instances[0];
    await act(async () => {
      es.emitOpen();
      es.emitEvent('tick', makeStats('PASSED (12.0L / 24 Pkts)', 'pass', 10));
    });
    expect(screen.getByText(/PASSED/)).toBeTruthy();

    // Keep SSE ticks alive every 2s while <img> never finishes onLoad
    for (const frameId of [11, 12, 13, 14]) {
      await act(async () => {
        await vi.advanceTimersByTimeAsync(2000);
        es.emitEvent('tick', makeStats('PASSED (12.0L / 24 Pkts)', 'pass', frameId));
      });
    }
    expect(screen.queryByText(/PASSED/)).toBeNull();
  });
});
