import { Profiler } from 'react';
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, act, cleanup } from '@testing-library/react';
import { App } from '../App';
import { KioskApp } from '../kiosk/KioskApp';
import type { ProductionStats, CrateRecord } from '../types';

class MockEventSource {
  static instances: MockEventSource[] = [];
  url: string;
  onopen: ((ev: Event) => void) | null = null;
  onerror: ((ev: Event) => void) | null = null;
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

  close() {}

  emitOpen() {
    this.onopen?.(new Event('open'));
  }

  emitEvent(type: string, data?: unknown) {
    const ev = new MessageEvent(type, { data: data === undefined ? '' : JSON.stringify(data) });
    this.listeners.get(type)?.forEach((fn) => fn(ev));
  }
}

function makeStats(tickIndex: number): ProductionStats {
  return {
    shift_start: '2026-12-24 06:00:00',
    server_time: '2026-12-24 08:00:00',
    total_crates: 120,
    passed_crates: 116,
    defect_crates: 4,
    pass_rate_pct: 96.7,
    total_packets: 2880,
    total_liters: 1440,
    total_value_rs: 74880,
    crate_variant_counts: { blue_500ml: 60, green_500ml: 40, orange_500ml: 20 },
    variant_counts: { blue_500ml: 1440, green_500ml: 960, orange_500ml: 480 },
    current_frame: {
      has_crate: true,
      conveyor_state: 'MOVING',
      conveyor_speed_px: 14,
      crates_in_view: 1,
      raw_optical_packets: 24,
      temporal_smoothed_packets: 24,
      verified_packets: 24,
      total_packets: 24,
      total_liters: 12.0,
      total_value_rs: 624,
      is_compensated: false,
      compensation_type: 'none',
      regulation_note: '',
      regulation_confidence: 1,
      overlap_note: '',
      dominant_sku: 'blue_500ml',
      dominant_name: 'Toned Milk 500 ml',
      dominant_id: 'blue_500ml',
      expected_packets: 24,
      verdict: 'PASSED (24/24)',
      verdict_level: 'pass',
      breakdown: { blue_500ml: 24 },
      fps: 29.5 + (tickIndex % 3) * 0.1,
      latency_ms: 14.2 + (tickIndex % 4) * 0.3,
      is_stalled: false,
      capture_fps: 30.0,
      inference_fps: 29.5 + (tickIndex % 3) * 0.1,
      encode_fps: 29.5,
      stream_fps: 25.0,
      frame_age_ms: 12 + (tickIndex % 5),
      pipeline_status: 'LIVE',
      decode_mode: 'NVDEC',
      stream_subscribers: 2,
      active_is_passed_locked: true,
      active_is_logged: false,
      inspection_ready: true,
      logging_eligible: true,
    },
    model_mode: 'TensorRT FP16',
    gpu_vram_mb: 1200,
    gpu_total_mb: 8192,
    gpu_name: 'RTX 4060',
    camera_index: '0',
    confidence_threshold: 0.4,
    auto_log_enabled: true,
    strict_counting: false,
    error_correction_enabled: true,
    effective_error_correction: true,
    ready: true,
    counting_active: true,
    persistence_ok: true,
    journal_blocked: false,
    journal_paused: false,
    pending_inspections: 0,
    quarantined_outbox_count: 0,
    unresolved_exits: 0,
    app_version: '2.0.0',
  };
}

const sampleCrates: CrateRecord[] = Array.from({ length: 40 }, (_, i) => ({
  crate_id: `CR-${1000 + i}`,
  timestamp: '08:00:00',
  dominant_name: 'Toned Milk 500 ml',
  dominant_id: i % 2 === 0 ? 'blue_500ml' : 'green_500ml',
  total_packets: i % 10 === 0 ? 22 : 24,
  raw_optical_packets: i % 10 === 0 ? 22 : 24,
  verified_packets: i % 10 === 0 ? 22 : 24,
  expected_packets: 24,
  total_liters: i % 10 === 0 ? 11.0 : 12.0,
  total_value_rs: 624,
  verdict: i % 10 === 0 ? 'UNDERFILLED (22/24)' : 'PASSED (24/24)',
  verdict_level: i % 10 === 0 ? 'defect' : 'pass',
  breakdown: { blue_500ml: 24 },
  snapshot_url: '/snapshots/test.jpg',
}));

beforeEach(() => {
  MockEventSource.instances = [];
  vi.stubGlobal('EventSource', MockEventSource);
  vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addListener: vi.fn(),
    removeListener: vi.fn(),
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    dispatchEvent: vi.fn(),
  })));
  vi.stubGlobal('ResizeObserver', class {
    observe() {}
    unobserve() {}
    disconnect() {}
  });
  Object.defineProperty(SVGElement.prototype, 'getTotalLength', {
    configurable: true,
    value: () => 100,
  });
  Object.defineProperty(SVGElement.prototype, 'getPointAtLength', {
    configurable: true,
    value: (len: number) => ({ x: 0, y: len }),
  });
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    const data = url.includes('/api/stats')
      ? makeStats(0)
      : url.includes('/api/crates')
        ? sampleCrates
        : url.includes('/api/alerts')
          ? []
          : url.includes('/api/auth/status')
            ? { authenticated: false }
            : {};
    return new Response(JSON.stringify(data), { status: 200, headers: { 'Content-Type': 'application/json' } });
  }));
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  window.history.pushState(null, '', '/');
});

describe('React Profiler 4 Hz benchmark', () => {
  it('measures commits on /, /quality, and /monitor during 20 idle 4 Hz ticks', async () => {
    // Preload lazy route/overlay modules so async import resolution cannot land inside the 20-tick window on slow CI runners.
    await Promise.all([
      import('../views/QualityControl'),
      import('@/components/motion/notification-stack'),
    ]);

    const results: Record<string, { commits: number; totalActualDurationMs: number }> = {};

    for (const route of ['/', '/quality', '/monitor'] as const) {
      MockEventSource.instances = [];
      let commits = 0;
      let totalActualDurationMs = 0;
      let measuring = false;

      if (route !== '/monitor') {
        window.history.pushState(null, '', route);
      }

      const onRender = (_id: string, _phase: string, actualDuration: number) => {
        if (measuring) {
          commits++;
          totalActualDurationMs += actualDuration;
        }
      };

      await act(async () => {
        render(
          <Profiler id={route} onRender={onRender}>
            {route === '/monitor' ? <KioskApp /> : <App />}
          </Profiler>,
        );
      });

      // Wait for lazy views and initial hydration
      await act(async () => {
        await new Promise((r) => setTimeout(r, 150));
      });

      const es = MockEventSource.instances[0];
      await act(async () => {
        es.emitOpen();
        es.emitEvent('tick', makeStats(0));
      });

      // Start measuring across 20 consecutive 4 Hz ticks with identical shift totals
      measuring = true;
      for (let i = 1; i <= 20; i++) {
        await act(async () => {
          es.emitEvent('tick', makeStats(i));
        });
      }
      measuring = false;

      results[route] = {
        commits,
        totalActualDurationMs: Number(totalActualDurationMs.toFixed(2)),
      };
      cleanup();
    }

    console.log('PROFILER_RESULTS:', JSON.stringify(results));
    expect(results['/'].commits).toBe(0);
    expect(results['/quality'].commits).toBe(0);
    expect(results['/monitor']).toBeDefined();
  });
});
