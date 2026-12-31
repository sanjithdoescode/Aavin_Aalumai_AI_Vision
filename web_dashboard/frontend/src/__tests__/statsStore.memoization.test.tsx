import { Profiler, useState } from 'react';
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, act, cleanup, screen, fireEvent, within } from '@testing-library/react';
import { App } from '../App';
import { KioskApp, KioskShiftTotals } from '../kiosk/KioskApp';
import { KpiStrip } from '../components/KpiStrip';
import { Navbar } from '../components/Navbar';
import { AnimatedCounter } from '@/components/ui/animated-counter';
import { QualityControl } from '../views/QualityControl';
import { LiveOperations } from '../views/LiveOperations';
import { AnalyticsView } from '../views/AnalyticsView';
import { createStatsStore, shallowEqual } from '../hooks/useSSE';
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

function makeStats(overrides?: Partial<ProductionStats>, frameOverrides?: Partial<ProductionStats['current_frame']>): ProductionStats {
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
    ...overrides,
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
      fps: 29.8,
      latency_ms: 14.2,
      is_stalled: false,
      capture_fps: 30.0,
      inference_fps: 29.8,
      encode_fps: 29.5,
      stream_fps: 25.0,
      frame_age_ms: 12,
      pipeline_status: 'LIVE',
      decode_mode: 'NVDEC',
      stream_subscribers: 2,
      active_is_passed_locked: true,
      active_is_logged: false,
      inspection_ready: true,
      logging_eligible: true,
      ...frameOverrides,
    },
  };
}

function makeCrates(count = 10): CrateRecord[] {
  return Array.from({ length: count }, (_, i) => ({
    crate_id: `CR-${1000 + i}`,
    timestamp: '08:00:00',
    dominant_name: 'Toned Milk 500 ml',
    dominant_id: i % 2 === 0 ? 'blue_500ml' : 'green_500ml',
    total_packets: i % 5 === 0 ? 22 : 24,
    raw_optical_packets: i % 5 === 0 ? 22 : 24,
    verified_packets: i % 5 === 0 ? 22 : 24,
    expected_packets: 24,
    total_liters: i % 5 === 0 ? 11.0 : 12.0,
    total_value_rs: 624,
    verdict: i % 5 === 0 ? 'UNDERFILLED (22/24)' : 'PASSED (24/24)',
    verdict_level: i % 5 === 0 ? 'defect' : 'pass',
    breakdown: { blue_500ml: 24 },
    snapshot_url: '/snapshots/test.jpg',
  }));
}

let fetchMock: ReturnType<typeof vi.fn>;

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

  fetchMock = vi.fn(async (url: string) => {
    const data = url.includes('/api/stats')
      ? makeStats()
      : url.includes('/api/crates')
        ? makeCrates()
        : url.includes('/api/alerts')
          ? []
          : url.includes('/api/auth/status')
            ? { authenticated: false }
            : {};
    return new Response(JSON.stringify(data), { status: 200, headers: { 'Content-Type': 'application/json' } });
  });
  vi.stubGlobal('fetch', fetchMock);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  window.history.pushState(null, '', '/');
});

describe('statsStore and dashboard memoization', () => {
  it('shallowEqual compares primitives, arrays, and plain objects accurately', () => {
    expect(shallowEqual({ a: 1, b: 'x' }, { a: 1, b: 'x' })).toBe(true);
    expect(shallowEqual({ a: 1, b: 'x' }, { a: 1, b: 'y' })).toBe(false);
    expect(shallowEqual({ a: 1 }, { a: 1, b: 2 })).toBe(false);
    expect(shallowEqual([1, 2], [1, 2])).toBe(true);
    expect(shallowEqual([1, 2], [1, 3])).toBe(false);
    expect(shallowEqual(null, null)).toBe(true);
    expect(shallowEqual(null, {})).toBe(false);
  });

  it('causes zero re-renders of App, Navbar, KpiStrip, QualityControl, and AnimatedCounter across 10 consecutive ticks with identical shift totals', async () => {
    // Preload lazy NotificationStack and motion features so async import resolution cannot land inside the 10-tick window on slow CI runners.
    await Promise.all([
      import('@/components/motion/notification-stack'),
      import('@/components/motion/motion-provider').then((mod) => mod.loadMotionFeatures()),
    ]);

    // 1. Test App + Navbar with 10 consecutive SSE tick events
    let appCommits = 0;
    let measuringApp = false;

    await act(async () => {
      render(
        <Profiler id="App" onRender={() => { if (measuringApp) appCommits++; }}>
          <App />
        </Profiler>,
      );
    });
    await act(async () => { await new Promise((r) => setTimeout(r, 80)); });

    const es = MockEventSource.instances[0];
    await act(async () => {
      es.emitOpen();
      es.emitEvent('tick', makeStats({}, { fps: 29.0, latency_ms: 14.0, frame_age_ms: 10 }));
    });
    // Flush initial post-tick state
    await act(async () => { await new Promise((r) => setTimeout(r, 10)); });

    measuringApp = true;
    for (let i = 1; i <= 10; i++) {
      await act(async () => {
        es.emitEvent('tick', makeStats({}, {
          fps: 29.0 + i * 0.1,
          inference_fps: 29.0 + i * 0.1,
          latency_ms: 14.0 + i * 0.2,
          frame_age_ms: 10 + i,
        }));
      });
    }
    measuringApp = false;
    expect(appCommits).toBe(0);
    cleanup();

    // 2. Test Navbar, KpiStrip, QualityControl, and AnimatedCounter directly against statsStore
    const store = createStatsStore(makeStats());
    const crates = makeCrates(12);
    let navbarRenders = 0;
    let kpiRenders = 0;
    let qualityRenders = 0;
    let counterRenders = 0;
    let measuringLeaves = false;

    let navbarChildRenders = 0;
    function StableChild() {
      navbarChildRenders++;
      return <div>Body</div>;
    }

    const stableAuth = <span>Unlock</span>;
    const stableChildren = <StableChild />;

    function TestHarness() {
      const [, setTick] = useState(0);
      return (
        <div>
          <button type="button" onClick={() => setTick((t) => t + 1)}>rerender-parent</button>
          <Profiler id="Navbar" onRender={() => { if (measuringLeaves) navbarRenders++; }}>
            <Navbar path="/" live={true} degraded={false} connectionLabel="Live data" authControls={stableAuth}>
              {stableChildren}
            </Navbar>
          </Profiler>
          <Profiler id="KpiStrip" onRender={() => { if (measuringLeaves) kpiRenders++; }}>
            <KpiStrip statsStore={store} />
          </Profiler>
          <Profiler id="QualityControl" onRender={() => { if (measuringLeaves) qualityRenders++; }}>
            <QualityControl statsStore={store} crates={crates} live={true} recordsState="loaded" />
          </Profiler>
          <Profiler id="AnimatedCounter" onRender={() => { if (measuringLeaves) counterRenders++; }}>
            <AnimatedCounter value={120} grouping="indian" />
          </Profiler>
        </div>
      );
    }

    await act(async () => {
      render(<TestHarness />);
    });
    const childRendersBefore = navbarChildRenders;

    measuringLeaves = true;
    for (let i = 1; i <= 10; i++) {
      await act(async () => {
        store.set(makeStats({}, {
          fps: 28 + i * 0.2,
          inference_fps: 28 + i * 0.2,
          latency_ms: 13 + i * 0.5,
          frame_age_ms: 15 + i,
          verified_packets: i % 2 === 0 ? 24 : 23,
        }));
      });
    }
    measuringLeaves = false;

    expect(navbarRenders).toBe(0);
    expect(kpiRenders).toBe(0);
    expect(qualityRenders).toBe(0);
    expect(counterRenders).toBe(0);

    // Also verify parent re-render with identical props skips re-rendering memoized Navbar & AnimatedCounter
    await act(async () => {
      screen.getByText('rerender-parent').click();
    });
    expect(navbarChildRenders).toBe(childRendersBefore);
    expect((Navbar as unknown as { $$typeof?: symbol }).$$typeof).toBe(Symbol.for('react.memo'));
    expect((AnimatedCounter as unknown as { $$typeof?: symbol }).$$typeof).toBe(Symbol.for('react.memo'));
  });

  it('executes QualityControl crate aggregation only when crates reference changes, not on 4 Hz tick events', async () => {
    let scanCount = 0;
    const trackScans = (items: CrateRecord[]) =>
      items.map((item, idx) =>
        idx === 0
          ? new Proxy(item, {
              get(target, prop, receiver) {
                if (prop === 'verdict_level') scanCount++;
                return Reflect.get(target, prop, receiver);
              },
            })
          : item,
      );

    const store = createStatsStore(makeStats());
    const initialCrates = trackScans(makeCrates(10));

    const { rerender } = render(
      <QualityControl statsStore={store} crates={initialCrates} live={true} recordsState="loaded" />,
    );
    const scansAfterMount = scanCount;
    expect(scansAfterMount).toBeGreaterThan(0);

    // Dispatch 10 consecutive 4 Hz ticks with frame changes and identical shift totals
    for (let i = 1; i <= 10; i++) {
      await act(async () => {
        store.set(makeStats({}, { fps: 29 + i * 0.1, frame_age_ms: 10 + i }));
      });
    }
    expect(scanCount).toBe(scansAfterMount);

    // Even when shift totals change, crates array reference is unchanged so aggregation must NOT re-run
    await act(async () => {
      store.set(makeStats({ total_crates: 121, passed_crates: 117 }));
    });
    expect(scanCount).toBe(scansAfterMount);

    // When crates array reference changes, aggregation runs once more
    const nextCrates = trackScans([...makeCrates(10), { ...makeCrates(1)[0], crate_id: 'CR-9999' }]);
    rerender(
      <QualityControl statsStore={store} crates={nextCrates} live={true} recordsState="loaded" />,
    );
    expect(scanCount).toBe(scansAfterMount * 2);
  });

  it('clears stale live readings and keeps replay inspections read-only', () => {
    const store = createStatsStore(makeStats());
    const noop = async () => {};
    render(<LiveOperations statsStore={store} live onTriggerInspection={noop} onResetShift={noop} />);
    const panel = screen.getByRole('region', { name: 'Crate inspection' });
    expect(panel.textContent).toContain('24 / 24');
    expect(panel.textContent).toContain('PASSED');

    act(() => store.set(makeStats({}, { frame_age_ms: 5100 })));
    expect(panel.textContent).toContain('Camera feed paused');
    expect(panel.textContent).not.toContain('24 / 24');
    expect(panel.textContent).not.toContain('PASSED');
    expect(panel.textContent).not.toContain('Pass Locked');
    expect((screen.getByRole('button', { name: 'Inspect crate' }) as HTMLButtonElement).disabled).toBe(true);

    act(() => store.set(makeStats({}, { pipeline_status: 'REPLAY', logging_eligible: false })));
    expect(screen.getByText('Replay (read-only)')).toBeTruthy();
    expect((screen.getByRole('button', { name: 'Replay mode' }) as HTMLButtonElement).disabled).toBe(true);
  });

  it('updates LiveOperations and KioskApp verdict panels on current_frame changes without re-rendering shift KPI cards', async () => {
    // Part A: LiveOperations + KpiStrip
    const store = createStatsStore(makeStats({}, { verdict: 'PASSED (24/24)', verified_packets: 24, verdict_level: 'pass' }));
    let kpiRenders = 0;
    let measuringKpi = false;
    const noop = async () => {};

    render(
      <div>
        <LiveOperations statsStore={store} live={true} onTriggerInspection={noop} onResetShift={noop} />
        <Profiler id="LiveKpiStrip" onRender={() => { if (measuringKpi) kpiRenders++; }}>
          <KpiStrip statsStore={store} />
        </Profiler>
      </div>,
    );

    expect(screen.getByText('PASSED (24/24)')).toBeTruthy();

    measuringKpi = true;
    await act(async () => {
      store.set(makeStats({}, { verdict: 'UNDERFILLED (22/24)', verified_packets: 22, verdict_level: 'defect' }));
    });
    measuringKpi = false;

    expect(screen.getByText('UNDERFILLED (22/24)')).toBeTruthy();
    expect(kpiRenders).toBe(0);
    cleanup();

    // Part B: KioskApp + KioskShiftTotals
    const kioskStore = createStatsStore(makeStats({}, { verdict: 'PASSED (24/24)', verified_packets: 24, verdict_level: 'pass' }));
    let kioskShiftRenders = 0;
    let measuringKioskShift = false;

    await act(async () => {
      render(
        <div>
          <KioskApp />
          <Profiler id="KioskShiftTotals" onRender={() => { if (measuringKioskShift) kioskShiftRenders++; }}>
            <KioskShiftTotals statsStore={kioskStore} live={true} />
          </Profiler>
        </div>,
      );
    });

    const es = MockEventSource.instances[0];
    await act(async () => {
      es.emitOpen();
      es.emitEvent('tick', makeStats({}, { verdict: 'PASSED (24/24)', verified_packets: 24, verdict_level: 'pass' }));
    });
    expect(screen.getByText('PASSED (24/24)')).toBeTruthy();

    measuringKioskShift = true;
    await act(async () => {
      const updated = makeStats({}, { verdict: 'MIXED VARIANTS (24/24)', verified_packets: 24, verdict_level: 'warn' });
      es.emitEvent('tick', updated);
      kioskStore.set(updated);
    });
    measuringKioskShift = false;

    expect(screen.getByText('MIXED VARIANTS (24/24)')).toBeTruthy();
    expect(kioskShiftRenders).toBe(0);
  });

  it('clears store slices and triggers re-hydration on reset events identically to baseline behavior', async () => {
    let statsCallCount = 0;
    let cratesCallCount = 0;
    let alertsCallCount = 0;
    let nextStatsResponse = makeStats({ total_crates: 120, passed_crates: 116 });

    fetchMock.mockImplementation(async (url: string) => {
      if (url.includes('/api/stats')) {
        statsCallCount++;
        return new Response(JSON.stringify(nextStatsResponse), { status: 200, headers: { 'Content-Type': 'application/json' } });
      }
      if (url.includes('/api/crates')) {
        cratesCallCount++;
        return new Response(JSON.stringify(makeCrates(2)), { status: 200, headers: { 'Content-Type': 'application/json' } });
      }
      if (url.includes('/api/alerts')) {
        alertsCallCount++;
        return new Response(JSON.stringify([]), { status: 200, headers: { 'Content-Type': 'application/json' } });
      }
      return new Response(JSON.stringify({ authenticated: false }), { status: 200, headers: { 'Content-Type': 'application/json' } });
    });

    await act(async () => {
      render(<App />);
    });
    await act(async () => { await new Promise((r) => setTimeout(r, 30)); });

    const es = MockEventSource.instances[0];
    await act(async () => {
      es.emitOpen();
      es.emitEvent('tick', makeStats({ total_crates: 120, passed_crates: 116 }));
    });

    const statsBeforeReset = statsCallCount;
    const cratesBeforeReset = cratesCallCount;
    const alertsBeforeReset = alertsCallCount;

    // Emit reset event with empty/zeroed post-reset hydration response
    nextStatsResponse = makeStats({ total_crates: 0, passed_crates: 0, defect_crates: 0, pass_rate_pct: 0, total_packets: 0, total_liters: 0, total_value_rs: 0 });
    await act(async () => {
      es.emitEvent('reset');
    });
    await act(async () => { await new Promise((r) => setTimeout(r, 30)); });

    // Re-hydration triggered for stats, crates, and alerts
    expect(statsCallCount).toBe(statsBeforeReset + 1);
    expect(cratesCallCount).toBe(cratesBeforeReset + 1);
    expect(alertsCallCount).toBe(alertsBeforeReset + 1);
    // Live flag reset to false until next tick arrives
    expect(screen.getByText('Connecting')).toBeTruthy();
  });

  it('keeps AnalyticsView elapsed-hours calculation accurate when server_time advances without re-rendering on frame-only ticks', async () => {
    const store = createStatsStore(makeStats({
      shift_start: '2026-12-24 06:00:00',
      server_time: '2026-12-24 08:00:00', // 2 hours elapsed -> 120 / 2 = 60 crates/hr
      total_crates: 120,
      total_liters: 1440,
    }));

    let analyticsRenders = 0;
    let measuring = false;

    render(
      <Profiler id="AnalyticsView" onRender={() => { if (measuring) analyticsRenders++; }}>
        <AnalyticsView statsStore={store} live={true} />
      </Profiler>,
    );

    expect(screen.getByText('60')).toBeTruthy();

    // Frame-only tick should NOT re-render AnalyticsView
    measuring = true;
    await act(async () => {
      store.set(makeStats({
        shift_start: '2026-12-24 06:00:00',
        server_time: '2026-12-24 08:00:00',
        total_crates: 120,
        total_liters: 1440,
      }, { fps: 28.5, latency_ms: 19.1 }));
    });
    expect(analyticsRenders).toBe(0);

    // Advancing server_time by 2 more hours (4 hours total -> 120 / 4 = 30 crates/hr) MUST update AnalyticsView
    await act(async () => {
      store.set(makeStats({
        shift_start: '2026-12-24 06:00:00',
        server_time: '2026-12-24 10:00:00',
        total_crates: 120,
        total_liters: 1440,
      }));
    });
    measuring = false;

    expect(analyticsRenders).toBe(1);
    expect(screen.getByText('30')).toBeTruthy();
  });

  it('keeps KioskApp at zero commits across sub-display 4 Hz telemetry jitter without AnimatedCounter in footer', async () => {
    let kioskCommits = 0;
    let measuring = false;

    await act(async () => {
      render(
        <Profiler id="KioskApp" onRender={() => { if (measuring) kioskCommits++; }}>
          <KioskApp />
        </Profiler>,
      );
    });
    await act(async () => { await new Promise((r) => setTimeout(r, 30)); });

    const es = MockEventSource.instances[0];
    await act(async () => {
      es.emitOpen();
      es.emitEvent('tick', makeStats({}, {
        fps: 29.81,
        inference_fps: 29.81,
        latency_ms: 14.21,
        frame_age_ms: 12,
      }));
    });
    await act(async () => { await new Promise((r) => setTimeout(r, 10)); });

    const footerList = screen.getByText('Decode').closest('dl');
    expect(footerList).not.toBeNull();
    expect(footerList?.querySelectorAll('[data-slot="animated-counter"]')).toHaveLength(0);
    expect(footerList?.textContent).toContain('29.8 fps');
    expect(footerList?.textContent).toContain('14.2 ms');

    measuring = true;
    for (let i = 1; i <= 20; i++) {
      await act(async () => {
        es.emitEvent('tick', makeStats({}, {
          fps: 29.81 + (i % 4) * 0.01,
          inference_fps: 29.81 + (i % 4) * 0.01,
          latency_ms: 14.21 + (i % 4) * 0.01,
          frame_age_ms: 10 + i,
        }));
      });
    }
    measuring = false;
    expect(kioskCommits).toBe(0);

    await act(async () => {
      es.emitEvent('tick', makeStats({}, {
        fps: 31.4,
        inference_fps: 31.4,
        latency_ms: 11.7,
        frame_age_ms: 10,
      }));
    });
    expect(footerList?.textContent).toContain('31.4 fps');
    expect(footerList?.textContent).toContain('11.7 ms');
  });
});

it('skips analytics commits until a displayed shift value changes', () => {
  const shift = { shift_start: '2026-12-24T06:00:00.000000', total_crates: 2, total_liters: 24 };
  const store = createStatsStore(makeStats(shift));
  let commits = 0;
  render(
    <Profiler id="analytics" onRender={() => { commits++; }}>
      <AnalyticsView statsStore={store} live />
    </Profiler>,
  );
  commits = 0;
  for (let second = 1; second <= 20; second++) {
    act(() => store.set(makeStats({ ...shift, server_time: `2026-12-24 08:00:${String(second).padStart(2, '0')}` })));
  }
  expect(commits).toBe(0);
  act(() => store.set(makeStats({ ...shift, server_time: '2026-12-24 08:01:00' })));
  expect(screen.getByText('2h 1m')).toBeTruthy();
  expect(commits).toBe(1);
});

it('switches between independent shift counts and reflects updates and empty results', () => {
  const shift = {
    variant_counts: { blue_200: 60, gold_500: 24 },
    crate_variant_counts: { blue_200: 1, gold_500: 1 },
  };
  const store = createStatsStore(makeStats(shift));
  render(<AnalyticsView statsStore={store} live />);
  const mix = within(screen.getByRole('region', { name: 'Milk variant mix' }));
  expect(mix.getByText('71.4%')).toBeTruthy();
  fireEvent.click(mix.getByRole('radio', { name: 'Crates' }));
  expect(mix.getAllByText('50.0%')).toHaveLength(2);
  act(() => store.set(makeStats({ ...shift, crate_variant_counts: { blue_200: 3, gold_500: 1 } })));
  expect(mix.getByText('75.0%')).toBeTruthy();
  act(() => store.set(makeStats({ ...shift, crate_variant_counts: {} })));
  expect(mix.getByRole('status').textContent).toBe('No crates recorded this shift.');
  fireEvent.click(mix.getByRole('radio', { name: 'Pouches' }));
  expect(mix.getByText('60 pouches')).toBeTruthy();
});

it('removes stale recent issues and passes from quality reports when history is unavailable', () => {
  const statsStore = createStatsStore(makeStats());
  const crates = [{ ...makeCrates(1)[0], dominant_id: 'gold_500', verdict: 'UNDERFILLED', verdict_level: 'defect' }];
  const { rerender } = render(<QualityControl statsStore={statsStore} crates={crates} recordsState="loaded" live />);
  expect(screen.getByText('Underfilled')).toBeTruthy();
  rerender(<QualityControl statsStore={statsStore} crates={crates} recordsState="unavailable" live />);
  expect(screen.queryByText('Underfilled')).toBeNull();
  expect(screen.queryByText('0 / 1')).toBeNull();
  expect(screen.getByRole('status').textContent).toContain('unavailable');
});

it('hides and restores the desktop sidebar without resetting its width', () => {
  render(<Navbar path="/" live connectionLabel="Live data"><div>Dashboard</div></Navbar>);
  const separator = screen.getByRole('separator', { name: 'Resize sidebar' });
  fireEvent.keyDown(separator, { key: 'ArrowRight' });
  const width = separator.getAttribute('aria-valuenow');
  fireEvent.click(screen.getByRole('button', { name: 'Hide sidebar' }));
  expect(screen.queryByRole('navigation')).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Show sidebar' }));
  expect(screen.getByRole('navigation')).toBeTruthy();
  expect(screen.getByRole('separator').getAttribute('aria-valuenow')).toBe(width);
});
