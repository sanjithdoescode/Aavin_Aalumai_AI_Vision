import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from '@testing-library/react';
import { App } from '../App';
import { useSSE } from '../hooks/useSSE';
import { KioskApp } from '../kiosk/KioskApp';

class MockEventSource {
  static instances: MockEventSource[] = [];
  onopen: ((ev: Event) => void) | null = null;
  onerror: ((ev: Event) => void) | null = null;
  closed = false;
  private listeners = new Map<string, Array<(ev: MessageEvent<string>) => void>>();
  addEventListener(type: string, cb: EventListenerOrEventListenerObject) {
    const fn = typeof cb === 'function' ? cb : cb.handleEvent.bind(cb);
    const arr = this.listeners.get(type) ?? [];
    arr.push(fn as (ev: MessageEvent<string>) => void);
    this.listeners.set(type, arr);
  }
  removeEventListener() {}
  close() {
    this.closed = true;
  }
  emitOpen() {
    this.onopen?.(new Event('open'));
  }
  emitEvent(type: string, data: unknown) {
    const ev = new MessageEvent(type, { data: typeof data === 'string' ? data : JSON.stringify(data) });
    for (const cb of this.listeners.get(type) ?? []) cb(ev);
  }
  constructor(_url: string) {
    MockEventSource.instances.push(this);
  }
}

function makeStats() {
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
    current_frame: {
      has_crate: false,
      conveyor_state: 'MOVING',
      pipeline_status: 'LIVE',
      decode_mode: 'NVDEC',
      fps: 30,
      capture_fps: 30,
      inference_fps: 30,
      encode_fps: 30,
      stream_fps: 25,
      latency_ms: 10,
      frame_age_ms: 10,
      is_stalled: false,
      stream_subscribers: 1,
      breakdown: {},
    },
  };
}

function makeDiagnostics() {
  return {
    gstreamer_caps: { nvh265dec: true },
    gstreamer_logs: ['pipeline active'],
    gpu_vram_mb: 1200,
    gpu_total_mb: 8192,
    gpu_name: 'RTX 4060',
    model_mode: 'TensorRT FP16',
    camera_source: '0',
    active_source_label: 'Camera 0',
    pipeline_status: 'LIVE',
    decode_mode: 'NVDEC',
    stream_subscribers: 1,
    app_version: '2.0.0',
  };
}

describe('BUG-22 auth session and passive diagnostics safety', () => {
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
  });

  afterEach(() => {
    cleanup();
    window.localStorage.clear();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    window.history.pushState(null, '', '/');
  });

  it('does not open login dialog on passive /settings diagnostics 401 or after clicking Lock', async () => {
    let authed = false;
    let diagCallsWhileLocked = 0;

    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/api/auth/status')) {
        return new Response(JSON.stringify({ authenticated: authed, auth_required: true }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.includes('/api/auth/login')) {
        authed = true;
        return new Response(JSON.stringify({ success: true, authenticated: true }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.includes('/api/auth/logout')) {
        authed = false;
        return new Response(JSON.stringify({ success: true, authenticated: false }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.includes('/api/v1/diagnostics')) {
        if (!authed) {
          diagCallsWhileLocked++;
          return new Response(JSON.stringify({ success: false, error: 'Unauthorized' }), {
            status: 401,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response(JSON.stringify(makeDiagnostics()), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.includes('/api/cameras')) {
        if (!authed) {
          return new Response(JSON.stringify({ success: false, message: 'Operator authentication required' }), {
            status: 401,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response(JSON.stringify([{ id: 'cctv', name: 'CCTV', active: true, source_type: 'cctv' }]), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.includes('/api/crates') || url.includes('/api/alerts')) {
        return new Response(JSON.stringify([]), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      return new Response(JSON.stringify(makeStats()), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }));

    window.history.pushState(null, '', '/settings');
    await act(async () => {
      render(<App />);
    });
    await screen.findByRole('heading', { name: /Pipeline diagnostics/i });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 60));
    });

    // Passive 401 on initial /settings load must NOT open the Operator Sign-In modal.
    expect(diagCallsWhileLocked).toBeGreaterThanOrEqual(1);
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.getByRole('button', { name: /Unlock operator controls/i })).toBeTruthy();

    // Operator explicitly clicks Unlock and signs in.
    fireEvent.click(screen.getByRole('button', { name: /Unlock operator controls/i }));
    expect(screen.getByRole('dialog')).toBeTruthy();
    fireEvent.change(screen.getByLabelText(/Operator Token/i), { target: { value: 'secret-token' } });
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /^Unlock$/i }));
      await new Promise((r) => setTimeout(r, 60));
    });

    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.getByRole('button', { name: /Lock operator session/i })).toBeTruthy();

    // Locking the session while on /settings must clear diagnostics and NOT re-fetch 401 or reopen login!
    const diagCallsBeforeLock = diagCallsWhileLocked;
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Lock operator session/i }));
      await new Promise((r) => setTimeout(r, 60));
    });

    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.getByRole('button', { name: /Unlock operator controls/i })).toBeTruthy();
    expect(diagCallsWhileLocked).toBe(diagCallsBeforeLock);

    // A stale 401 arriving after a login must NOT reopen the modal.
    fireEvent.click(screen.getByRole('button', { name: /Unlock operator controls/i }));
    fireEvent.change(screen.getByLabelText(/Operator Token/i), { target: { value: 'secret-token' } });
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /^Unlock$/i }));
      await new Promise((r) => setTimeout(r, 40));
    });
    await act(async () => {
      window.dispatchEvent(new CustomEvent('aavin-auth-required', { detail: { generation: 0 } }));
    });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.getByRole('button', { name: /Lock operator session/i })).toBeTruthy();
  });

  it('ignores stale /api/auth/status resolution that arrives after loginOperator completes', async () => {
    let resolveAuthStatus!: (value: Response) => void;
    const authStatusPromise = new Promise<Response>((resolve) => {
      resolveAuthStatus = resolve;
    });

    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/api/auth/status')) {
        return authStatusPromise;
      }
      if (url.includes('/api/auth/login')) {
        return new Response(JSON.stringify({ success: true, authenticated: true }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.includes('/api/crates') || url.includes('/api/alerts') || url.includes('/api/cameras')) {
        return new Response(JSON.stringify([]), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      return new Response(JSON.stringify(makeStats()), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }));

    window.history.pushState(null, '', '/');
    await act(async () => {
      render(<App />);
    });

    // User unlocks before slow initial /api/auth/status returns
    fireEvent.click(screen.getByRole('button', { name: /Unlock operator controls/i }));
    fireEvent.change(screen.getByLabelText(/Operator Token/i), { target: { value: 'secret-token' } });
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /^Unlock$/i }));
      await new Promise((r) => setTimeout(r, 40));
    });
    expect(screen.getByRole('button', { name: /Lock operator session/i })).toBeTruthy();

    // Now the stale initial status response resolves with authenticated=false
    await act(async () => {
      resolveAuthStatus(
        new Response(JSON.stringify({ authenticated: false, auth_required: true }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        }),
      );
      await new Promise((r) => setTimeout(r, 40));
    });

    // Must remain authenticated (Lock button visible, modal closed)
    expect(screen.getByRole('button', { name: /Lock operator session/i })).toBeTruthy();
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('gates KioskApp telemetry and video feed when kiosk_public_reads is false until unlocked', async () => {
    let authed = false;
    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/api/auth/status')) {
        return new Response(
          JSON.stringify({ authenticated: authed, auth_required: true, kiosk_public_reads: false }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.includes('/api/auth/login')) {
        authed = true;
        return new Response(JSON.stringify({ success: true, authenticated: true }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.includes('/api/stats')) {
        if (!authed) {
          return new Response(JSON.stringify({ success: false, auth_required: true }), {
            status: 401,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response(JSON.stringify(makeStats()), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      return new Response(JSON.stringify({ status: 'alive', live: true, boot_id: 'b1' }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }));

    await act(async () => {
      render(<KioskApp reloadPage={vi.fn()} />);
      await new Promise((r) => setTimeout(r, 40));
    });

    expect(screen.getByRole('heading', { name: /Kiosk Operator Sign-In/i })).toBeTruthy();
    expect(screen.queryByAltText('Overhead view of the conveyor inspection line')).toBeNull();

    fireEvent.change(screen.getByLabelText(/Operator Token/i), { target: { value: 'kiosk-secret' } });
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /^Unlock Kiosk$/i }));
      await new Promise((r) => setTimeout(r, 50));
    });

    expect(screen.queryByRole('heading', { name: /Kiosk Operator Sign-In/i })).toBeNull();
    const img = screen.getByAltText('Overhead view of the conveyor inspection line') as HTMLImageElement;
    expect(img.getAttribute('src')).toBe('/video_feed');
  });

  it('automatically re-unlocks KioskApp on reload after service restart using saved token', async () => {
    window.localStorage.setItem('aavin_operator_token', 'kiosk-secret');
    let authed = false;
    let loginCalls = 0;

    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/api/auth/status')) {
        return new Response(
          JSON.stringify({ authenticated: authed, auth_required: true, kiosk_public_reads: false }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.includes('/api/auth/login')) {
        loginCalls++;
        authed = true;
        return new Response(JSON.stringify({ success: true, authenticated: true }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.includes('/api/stats')) {
        if (!authed) {
          return new Response(JSON.stringify({ success: false, auth_required: true }), {
            status: 401,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response(JSON.stringify(makeStats()), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      return new Response(JSON.stringify({ status: 'alive', live: true, boot_id: 'b2' }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }));

    await act(async () => {
      render(<KioskApp reloadPage={vi.fn()} />);
      await new Promise((r) => setTimeout(r, 60));
    });

    expect(loginCalls).toBe(1);
    expect(screen.queryByRole('heading', { name: /Kiosk Operator Sign-In/i })).toBeNull();
    const img = screen.getByAltText('Overhead view of the conveyor inspection line') as HTMLImageElement;
    expect(img.getAttribute('src')).toBe('/video_feed');
  });

  it('clears cached telemetry and discards delayed pre-lock responses on logout and HTTP 401', async () => {
    let authed = true;
    let delayOldStats = false;
    let resolveDelayedStats: ((resp: Response) => void) | null = null;

    vi.stubGlobal('fetch', vi.fn((input: RequestInfo | URL) => {
      const path = String(input);
      if (delayOldStats && path === '/api/stats') {
        delayOldStats = false;
        return new Promise<Response>((resolve) => {
          resolveDelayedStats = resolve;
        });
      }
      if (!authed) {
        return Promise.resolve(new Response(JSON.stringify({
          success: false,
          auth_required: true,
        }), { status: 401, headers: { 'Content-Type': 'application/json' } }));
      }
      return Promise.resolve(new Response(JSON.stringify(
        path === '/api/stats'
          ? { ...makeStats(), total_crates: 31337 }
          : path === '/api/crates'
            ? [{ crate_id: 'FIXTURE-CRATE', timestamp: '10:00:00', verdict: 'PASSED', verdict_level: 'pass', total_packets: 24, total_liters: 12, total_value_rs: 528, dominant_id: 'blue_500', dominant_name: 'Delite', raw_optical_packets: 24, verified_packets: 24, expected_packets: 24, is_compensated: false, overlap_note: '', breakdown: {}, snapshot_url: '', thumbnail_url: '' }]
            : [{ timestamp: '10:00:00', message: 'FIXTURE-ALERT', level: 'defect', crate_id: 'FIXTURE-CRATE' }],
      ), { status: 200, headers: { 'Content-Type': 'application/json' } }));
    }));

    const { result } = renderHook(() => useSSE());
    await waitFor(() => expect(result.current.crates).toHaveLength(1));
    expect(result.current.statsStore.get()?.total_crates).toBe(31337);
    expect(result.current.alerts).toHaveLength(1);
    const firstEs = MockEventSource.instances[0];

    // Trigger an in-flight /api/stats from the authenticated session, then immediately lock
    delayOldStats = true;
    act(() => {
      result.current.retry();
    });

    authed = false;
    await act(async () => {
      window.dispatchEvent(new CustomEvent('aavin-auth-changed', {
        detail: { authenticated: false, generation: 1 },
      }));
    });

    await waitFor(() => expect(result.current.authRequired).toBe(true));
    expect(firstEs.closed).toBe(true);
    expect(result.current.statsStore.get()).toBeNull();
    expect(result.current.crates).toHaveLength(0);
    expect(result.current.alerts).toHaveLength(0);

    // Delayed response from the old authenticated session must NOT repopulate telemetry
    await act(async () => {
      resolveDelayedStats?.(new Response(JSON.stringify({ ...makeStats(), total_crates: 99999 }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      }));
      await Promise.resolve();
    });
    expect(result.current.authRequired).toBe(true);
    expect(result.current.statsStore.get()).toBeNull();
    expect(result.current.crates).toHaveLength(0);
    expect(result.current.alerts).toHaveLength(0);

    // Unlocking re-hydrates fresh telemetry cleanly
    authed = true;
    await act(async () => {
      window.dispatchEvent(new CustomEvent('aavin-auth-changed', {
        detail: { authenticated: true, generation: 2 },
      }));
    });
    await waitFor(() => expect(result.current.authRequired).toBe(false));
    await waitFor(() => expect(result.current.statsStore.get()?.total_crates).toBe(31337));
    expect(result.current.crates).toHaveLength(1);
  });

  it('replaces private App views with a locked placeholder and clears stale telemetry/alerts on Lock', async () => {
    let authed = true;
    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/api/auth/status')) {
        return new Response(JSON.stringify({ authenticated: authed, auth_required: true, kiosk_public_reads: false }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.includes('/api/auth/logout')) {
        authed = false;
        return new Response(JSON.stringify({ success: true, authenticated: false }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (!authed) {
        return new Response(JSON.stringify({ success: false, auth_required: true }), {
          status: 401,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.includes('/api/crates')) {
        return new Response(JSON.stringify([]), { status: 200, headers: { 'Content-Type': 'application/json' } });
      }
      if (url.includes('/api/alerts')) {
        return new Response(JSON.stringify([{ timestamp: '10:00:00', message: 'PRIVATE-ALERT', level: 'defect', crate_id: 'CR-PRIV-1' }]), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      return new Response(JSON.stringify({ ...makeStats(), total_crates: 42 }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }));

    window.history.pushState(null, '', '/');
    await act(async () => {
      render(<App />);
    });

    const es = MockEventSource.instances[0];
    await act(async () => {
      es.emitOpen();
      es.emitEvent('tick', { ...makeStats(), total_crates: 42 });
    });

    await screen.findByText('Shift summary');
    expect(screen.getAllByText('PRIVATE-ALERT').length).toBeGreaterThan(0);

    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Lock operator session/i }));
      await new Promise((r) => setTimeout(r, 60));
    });

    expect(screen.queryByText('Shift summary')).toBeNull();
    expect(screen.queryByText('Last reported shift summary')).toBeNull();
    expect(screen.queryByText('PRIVATE-ALERT')).toBeNull();
    expect(screen.getByRole('heading', { name: /Dashboard Locked/i })).toBeTruthy();
  });

  it('replaces authenticated cache with fresh public telemetry when public kiosk reads remain enabled', async () => {
    let authed = true;
    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const path = String(input);
      if (path === '/api/stats') {
        return new Response(JSON.stringify({
          ...makeStats(),
          total_crates: authed ? 777 : 12,
        }), { status: 200, headers: { 'Content-Type': 'application/json' } });
      }
      return new Response(JSON.stringify([]), { status: 200, headers: { 'Content-Type': 'application/json' } });
    }));

    const { result } = renderHook(() => useSSE());
    await waitFor(() => expect(result.current.statsStore.get()?.total_crates).toBe(777));

    authed = false;
    await act(async () => {
      window.dispatchEvent(new CustomEvent('aavin-auth-changed', {
        detail: { authenticated: false, generation: 1 },
      }));
    });

    await waitFor(() => expect(result.current.statsStore.get()?.total_crates).toBe(12));
    expect(result.current.authRequired).toBe(false);
  });
});
