import { describe, expect, it, vi, beforeEach, afterEach } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { useKioskHeartbeat } from '../hooks/useKioskHeartbeat';
import { createStatsStore } from '../hooks/useSSE';
import { SettingsView } from '../views/SettingsView';

function HeartbeatHarness(props: {
  live: boolean;
  cameraOk: boolean;
  kioskLocked: boolean;
  fullscreen: boolean;
  intervalMs?: number;
  timeoutMs?: number;
}) {
  useKioskHeartbeat(props);
  return null;
}

describe('useKioskHeartbeat', () => {
  beforeEach(() => {
    window.localStorage.clear();
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('sends initial heartbeat and updates when camera state changes', async () => {
    const fetchMock = vi.fn().mockResolvedValue(new Response(JSON.stringify({ success: true }), { status: 200 }));
    vi.stubGlobal('fetch', fetchMock);

    const { rerender, unmount } = render(
      <HeartbeatHarness live cameraOk kioskLocked={false} fullscreen />,
    );

    await waitFor(() => expect(fetchMock).toHaveBeenCalledTimes(1));
    const firstCall = fetchMock.mock.calls[0];
    expect(firstCall[0]).toBe('/api/kiosk/heartbeat');
    const firstPayload = JSON.parse(String((firstCall[1] as RequestInit).body));
    expect(firstPayload).toMatchObject({
      live: true,
      camera_ok: true,
      kiosk_locked: false,
      fullscreen: true,
      visible: true,
    });
    expect(firstPayload.client_id).toMatch(/^kiosk-[a-zA-Z0-9_-]+$/);

    rerender(<HeartbeatHarness live cameraOk={false} kioskLocked={false} fullscreen />);
    await waitFor(() => expect(fetchMock).toHaveBeenCalledTimes(2));
    const secondPayload = JSON.parse(String((fetchMock.mock.calls[1][1] as RequestInit).body));
    expect(secondPayload.camera_ok).toBe(false);
    expect(secondPayload.client_id).toBe(firstPayload.client_id);

    unmount();
  });

  it('aborts a stalled heartbeat request and resumes sending subsequent beats', async () => {
    vi.useFakeTimers();
    try {
      let calls = 0;
      const signals: Array<AbortSignal | null | undefined> = [];
      const fetchMock = vi.fn((_url: string | URL | Request, init?: RequestInit) => {
        calls += 1;
        signals.push(init?.signal);
        if (calls === 1) {
          // Simulate a hung TCP socket that never settles even after abort.
          return new Promise<Response>(() => {});
        }
        return Promise.resolve(new Response(JSON.stringify({ success: true }), { status: 200 }));
      });
      vi.stubGlobal('fetch', fetchMock);

      const { unmount } = render(
        <HeartbeatHarness live cameraOk kioskLocked={false} fullscreen intervalMs={1000} timeoutMs={200} />,
      );

      expect(fetchMock).toHaveBeenCalledTimes(1);
      expect(signals[0]?.aborted).toBe(false);

      await vi.advanceTimersByTimeAsync(250);
      expect(signals[0]?.aborted).toBe(true);

      await vi.advanceTimersByTimeAsync(1000);
      expect(fetchMock).toHaveBeenCalledTimes(2);
      expect(signals[1]?.aborted).toBe(false);

      unmount();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe('SettingsView kiosk display monitor', () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('shows LAN kiosk active status and separates LAN from Tailscale displays', async () => {
    const fetchMock = vi.fn((url: string | URL | Request) => {
      const target = String(url);
      if (target.includes('/api/cameras')) {
        return Promise.resolve(new Response(JSON.stringify([]), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        }));
      }
      if (target.includes('/api/v1/diagnostics')) {
        return Promise.resolve(new Response(JSON.stringify({
          gstreamer_caps: { nvh265dec: true },
          gstreamer_logs: [],
          gpu_vram_mb: 1024,
          gpu_total_mb: 8192,
          gpu_name: 'RTX',
          model_mode: 'TRT',
          camera_source: 'cctv',
          active_source_label: 'CCTV',
          pipeline_status: 'LIVE',
          decode_mode: 'NVDEC',
          stream_subscribers: 2,
          app_version: 'test',
          kiosk_displays: [
            {
              client_id: 'kiosk-lanfloor01',
              client_ip: '192.168.1.10',
              network_scope: 'lan',
              page: '/monitor',
              visible: true,
              focused: true,
              fullscreen: true,
              live: true,
              camera_ok: true,
              kiosk_locked: false,
              user_agent: 'Chrome',
              last_seen: '2026-12-31T12:00:00Z',
              last_seen_age_ms: 4000,
              online: true,
              active: true,
            },
            {
              client_id: 'kiosk-tailscale01',
              client_ip: '100.89.161.55',
              network_scope: 'tailscale',
              page: '/monitor',
              visible: true,
              focused: false,
              fullscreen: false,
              live: true,
              camera_ok: true,
              kiosk_locked: false,
              user_agent: 'Chrome',
              last_seen: '2026-12-31T12:00:00Z',
              last_seen_age_ms: 6000,
              online: true,
              active: true,
            },
          ],
        }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        }));
      }
      return Promise.reject(new Error(`Unexpected URL: ${target}`));
    });
    vi.stubGlobal('fetch', fetchMock);

    const store = createStatsStore();
    render(<SettingsView statsStore={store} live onUpdateSettings={async () => ({ ok: true })} />);

    expect(await screen.findByText('LAN kiosk active')).toBeTruthy();
    expect(screen.getByText('192.168.1.10')).toBeTruthy();
    expect(screen.getByText('LAN')).toBeTruthy();
    expect(screen.getByText('100.89.161.55')).toBeTruthy();
    expect(screen.getByText('Tailscale')).toBeTruthy();
  });

  it('runs remote kiosk probe when configured and displays status chips', async () => {
    const fetchMock = vi.fn((url: string | URL | Request) => {
      const target = String(url);
      if (target.includes('/api/cameras')) {
        return Promise.resolve(new Response(JSON.stringify([]), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        }));
      }
      if (target.includes('/api/v1/diagnostics')) {
        return Promise.resolve(new Response(JSON.stringify({
          gstreamer_caps: { nvh265dec: true },
          gstreamer_logs: [],
          gpu_vram_mb: 1024,
          gpu_total_mb: 8192,
          gpu_name: 'RTX',
          model_mode: 'TRT',
          camera_source: 'cctv',
          active_source_label: 'CCTV',
          pipeline_status: 'LIVE',
          decode_mode: 'NVDEC',
          stream_subscribers: 1,
          app_version: 'test',
          kiosk_displays: [],
          kiosk_control_configured: true,
          kiosk_target_host: '192.168.1.10',
        }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        }));
      }
      if (target.includes('/api/kiosk/probe')) {
        return Promise.resolve(new Response(JSON.stringify({
          configured: true,
          target_host: '192.168.1.10',
          host_reachable: true,
          ssh_ok: true,
          chromium_running: true,
          tab_count: 1,
          display_open: true,
          server_reachable_from_kiosk: true,
          message: 'Kiosk laptop is reachable and Chromium is running.',
        }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        }));
      }
      return Promise.reject(new Error(`Unexpected URL: ${target}`));
    });
    vi.stubGlobal('fetch', fetchMock);

    const store = createStatsStore();
    render(<SettingsView statsStore={store} live onUpdateSettings={async () => ({ ok: true })} />);

    const checkBtn = await screen.findByRole('button', { name: 'Check LAN kiosk' });
    await waitFor(() => expect((checkBtn as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(checkBtn);

    expect(await screen.findByText('Kiosk laptop is reachable and Chromium is running.')).toBeTruthy();
    expect(screen.getByText('Host reachable')).toBeTruthy();
    expect(screen.getByText('SSH OK')).toBeTruthy();
    expect(screen.getByText('Chromium running (1 tab)')).toBeTruthy();
    expect(screen.getByText('Server reachable')).toBeTruthy();
  });
});
