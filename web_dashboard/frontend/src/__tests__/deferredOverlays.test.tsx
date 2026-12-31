import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, act, cleanup, fireEvent, waitFor } from '@testing-library/react';
import { LazyToaster, toast, __resetToastFacadeForTests } from '@/lib/toast';
import { SettingsView } from '@/views/SettingsView';
import { LiveOperations } from '@/views/LiveOperations';
import { createStatsStore } from '@/hooks/useSSE';
import type { ProductionStats } from '@/types';

const sampleStats: ProductionStats = {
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
    verdict: 'Awaiting crate',
    verdict_level: 'normal',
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

describe('deferred toast facade and shift-reset dialog', () => {
  beforeEach(() => {
    __resetToastFacadeForTests();
    vi.stubGlobal(
      'matchMedia',
      vi.fn().mockImplementation((query: string) => ({
        matches: false,
        media: query,
        onchange: null,
        addListener: vi.fn(),
        removeListener: vi.fn(),
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
        dispatchEvent: vi.fn(),
      })),
    );
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe() {}
        unobserve() {}
        disconnect() {}
      },
    );
  });

  afterEach(() => {
    cleanup();
    __resetToastFacadeForTests();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it('keeps stable toast IDs when toast.loading is followed immediately by toast.success before toast.tsx loads', async () => {
    render(<LazyToaster position="bottom-center" />);

    expect(document.querySelector('[data-sonner-toaster]')).toBeNull();

    let id: string | number = '';
    act(() => {
      id = toast.loading('Saving settings…');
      toast.success('Settings saved.', { id, duration: 4000 });
    });

    expect(typeof id).toBe('string');

    await waitFor(() => {
      const titles = [...document.querySelectorAll('[data-slot="toast-title"]')].map((el) => el.textContent);
      expect(titles).toContain('Settings saved.');
    });

    // The loading toast must have updated in place rather than leaking alongside the success toast.
    const toastCards = document.querySelectorAll('[data-slot="toast"]');
    expect(toastCards).toHaveLength(1);
    expect(toastCards[0].getAttribute('data-type')).toBe('success');
  });

  it('lazy-loads DashboardConfirmDialog only after clicking Reset shift counters and restores focus on close', async () => {
    const store = createStatsStore(sampleStats);
    const onResetShift = vi.fn(async () => {});

    const { getByRole, queryByRole } = render(
      <LiveOperations
        statsStore={store}
        live={true}
        onTriggerInspection={async () => {}}
        onResetShift={onResetShift}
      />,
    );

    expect(queryByRole('alertdialog')).toBeNull();

    const resetButton = getByRole('button', { name: /Reset shift counters/i }) as HTMLButtonElement;
    expect(resetButton.disabled).toBe(false);

    await act(async () => {
      fireEvent.click(resetButton);
    });

    await waitFor(() => {
      expect(getByRole('alertdialog')).toBeTruthy();
    });

    const cancelButton = getByRole('button', { name: 'Cancel' });
    await act(async () => {
      fireEvent.click(cancelButton);
    });

    await waitFor(() => {
      expect(queryByRole('alertdialog')).toBeNull();
    });

    expect(document.activeElement).toBe(resetButton);
    expect(onResetShift).not.toHaveBeenCalled();
  });
});


it('keeps inspection drafts local and discards them against the latest settings', async () => {
  const store = createStatsStore(sampleStats);
  const update = vi.fn(async () => ({ ok: true as const }));
  vi.stubGlobal('fetch', vi.fn(async () => Response.json([], { status: 503 })));
  try {
    const { getByRole, queryByText, findByText } = render(
      <SettingsView statsStore={store} live onUpdateSettings={update} />,
    );
    await findByText('Unable to refresh diagnostics.');
    const threshold = getByRole('slider', { name: 'Confidence threshold' }) as HTMLInputElement;
    const autoLog = getByRole('checkbox', { name: /Automatically log/ }) as HTMLInputElement;
    const save = getByRole('button', { name: 'Save inspection settings' }) as HTMLButtonElement;
    expect(save.disabled).toBe(true);
    fireEvent.change(threshold, { target: { value: '0.7' } });
    fireEvent.click(autoLog);
    expect(queryByText('Unsaved changes')).toBeTruthy();
    expect(threshold.getAttribute('aria-valuetext')).toBe('70%');
    expect(save.disabled).toBe(false);
    act(() => store.set({ ...sampleStats, confidence_threshold: 0.5 }));
    expect(threshold.value).toBe('0.7');
    fireEvent.click(getByRole('button', { name: 'Discard changes' }));
    expect(threshold.value).toBe('0.5');
    expect(autoLog.checked).toBe(true);
    expect(queryByText('Unsaved changes')).toBeNull();
    expect(save.disabled).toBe(true);
    expect(update).not.toHaveBeenCalled();
  } finally {
    cleanup();
    vi.unstubAllGlobals();
  }
});
