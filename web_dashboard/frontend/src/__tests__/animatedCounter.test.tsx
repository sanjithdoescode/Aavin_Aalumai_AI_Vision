import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, act, cleanup } from '@testing-library/react';
import { LazyMotion, domMax } from 'motion/react';
import { AnimatedCounter } from '@/components/ui/animated-counter';
import { App } from '../App';

describe('AnimatedCounter', () => {
  afterEach(() => {
    cleanup();
  });

  it('renders a single tabular-nums span with no nested spans or duplicate sr-only/aria-hidden trees', () => {
    const { container } = render(
      <AnimatedCounter value={123456} grouping="indian" prefix="₹" suffix=" total" />,
    );

    const spans = container.querySelectorAll('span');
    expect(spans).toHaveLength(1);
    const root = spans[0];
    expect(root.getAttribute('data-slot')).toBe('animated-counter');
    expect(root.className).toContain('tabular-nums');
    expect(root.textContent).toBe('₹1,23,456 total');
    expect(container.querySelector('.sr-only')).toBeNull();
    expect(container.querySelector('[aria-hidden]')).toBeNull();
  });

  it('formats Western and Indian grouping accurately', () => {
    const { container, rerender } = render(<AnimatedCounter value={1234567} />);
    expect(container.textContent).toBe('1,234,567');

    rerender(<AnimatedCounter value={1234567} grouping="indian" />);
    expect(container.textContent).toBe('12,34,567');

    rerender(<AnimatedCounter value={100000} grouping="indian" />);
    expect(container.textContent).toBe('1,00,000');

    rerender(<AnimatedCounter value={999} grouping="indian" />);
    expect(container.textContent).toBe('999');

    rerender(<AnimatedCounter value={1000} grouping="indian" />);
    expect(container.textContent).toBe('1,000');
  });

  it('supports decimals, padStart, custom separators, prefix, suffix, and ignored duration', () => {
    const { container, rerender } = render(
      <AnimatedCounter value={12.345} decimals={1} duration={1.2} suffix="%" />,
    );
    expect(container.textContent).toBe('12.3%');

    rerender(<AnimatedCounter value={12} decimals={2} prefix="$" />);
    expect(container.textContent).toBe('$12.00');

    rerender(<AnimatedCounter value={7} padStart={4} />);
    expect(container.textContent).toBe('0,007');

    rerender(<AnimatedCounter value={7} padStart={4} separator="" />);
    expect(container.textContent).toBe('0007');

    rerender(<AnimatedCounter value={5} decimals={2} padStart={3} separator=" " decimalSeparator="," />);
    expect(container.textContent).toBe('005,00');
  });

  it('handles negative values, -0, NaN, Infinity, and values above MAX_SAFE_INTEGER', () => {
    const { container, rerender } = render(<AnimatedCounter value={-12345} />);
    expect(container.textContent).toBe('-12,345');

    rerender(<AnimatedCounter value={-123456} grouping="indian" />);
    expect(container.textContent).toBe('-1,23,456');

    rerender(<AnimatedCounter value={-0.001} decimals={0} />);
    expect(container.textContent).toBe('0');

    rerender(<AnimatedCounter value={-0} />);
    expect(container.textContent).toBe('0');

    rerender(<AnimatedCounter value={Number.NaN} />);
    expect(container.textContent).toBe('0');

    rerender(<AnimatedCounter value={Number.POSITIVE_INFINITY} />);
    expect(container.textContent).toBe('0');

    rerender(<AnimatedCounter value={Number.NEGATIVE_INFINITY} />);
    expect(container.textContent).toBe('0');

    rerender(<AnimatedCounter value={1e30} />);
    expect(container.textContent).toBe('9,007,199,254,740,991');
  });
});

describe('LazyMotion strict mode across dashboard routes', () => {
  beforeEach(() => {
    class MockEventSource {
      onopen: ((ev: Event) => void) | null = null;
      onerror: ((ev: Event) => void) | null = null;
      addEventListener() {}
      removeEventListener() {}
      close() {}
    }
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
      const data = url.includes('/api/crates') || url.includes('/api/alerts') || url.includes('/api/cameras')
        ? []
        : url.includes('/api/logs/hierarchy')
          ? { months: [] }
          : url.includes('/api/v1/diagnostics')
            ? {
                gstreamer_caps: { nvh265dec: true },
                gstreamer_logs: [],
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
              }
            : url.includes('/api/auth/status')
          ? { authenticated: false }
          : {
              shift_start: '2026-12-24 06:00:00',
              server_time: '2026-12-24 08:00:00',
              total_crates: 10,
              passed_crates: 9,
              defect_crates: 1,
              pass_rate_pct: 90.0,
              total_packets: 240,
              total_liters: 120,
              total_value_rs: 6240,
              crate_variant_counts: {},
              variant_counts: {},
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
                latency_ms: 12,
                frame_age_ms: 10,
                is_stalled: false,
                stream_subscribers: 1,
                breakdown: {},
              },
            };
      return new Response(JSON.stringify(data), { status: 200, headers: { 'Content-Type': 'application/json' } });
    }));
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    window.history.pushState(null, '', '/');
  });

  it('renders /, /quality, /audit, /analytics, and /settings inside LazyMotion strict without warnings or errors', async () => {
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => {});
    const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {});

    for (const route of ['/', '/quality', '/audit', '/analytics', '/settings']) {
      window.history.pushState(null, '', route);
      await act(async () => {
        render(
          <LazyMotion strict features={domMax}>
            <App />
          </LazyMotion>,
        );
      });
      await act(async () => {
        await new Promise((r) => setTimeout(r, 30));
      });
      cleanup();
    }

    expect(errorSpy).not.toHaveBeenCalled();
    expect(warnSpy).not.toHaveBeenCalled();
  });
});
