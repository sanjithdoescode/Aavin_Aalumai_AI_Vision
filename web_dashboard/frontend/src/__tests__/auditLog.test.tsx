import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, act, cleanup, screen, fireEvent } from '@testing-library/react';
import { AuditLog } from '../views/AuditLog';
import type { CrateRecord, LogsHierarchy } from '../types';

const liveCrate: CrateRecord = {
  crate_id: 'LIVE-001',
  timestamp: '10:00:00',
  dominant_name: 'Aavin Delite 500ml',
  dominant_id: 'blue_500',
  raw_optical_packets: 24,
  verified_packets: 24,
  total_packets: 24,
  expected_packets: 24,
  total_liters: 12.0,
  total_value_rs: 528,
  verdict: 'PASSED (12.0L / 24 Pkts)',
  verdict_level: 'pass',
  breakdown: { blue_500: 24 },
  snapshot_url: '/snapshots/crate_LIVE-001.jpg',
};

function makeHierarchy(crateCountA = 5, crateCountB = 3): LogsHierarchy {
  return {
    current_shift: {
      key: 'morning',
      folder: 'Morning_Shift',
      label: 'Morning Shift',
      window: '09:00 - 14:00',
      shift_date: '2026-12-28',
      month: '2026-12',
      week: 'Week-53',
      day: '2026-12-28',
    },
    months: [
      {
        id: '2026-12',
        label: 'December 2026',
        crate_count: crateCountA + crateCountB,
        passed_count: crateCountA + crateCountB,
        defect_count: 0,
        total_packets: (crateCountA + crateCountB) * 24,
        total_liters: (crateCountA + crateCountB) * 12,
        total_value_rs: 1000,
        weeks: [
          {
            id: 'Week-53',
            label: 'Week 53',
            crate_count: crateCountA + crateCountB,
            passed_count: crateCountA + crateCountB,
            defect_count: 0,
            total_packets: (crateCountA + crateCountB) * 24,
            total_liters: (crateCountA + crateCountB) * 12,
            total_value_rs: 1000,
            days: [
              {
                id: '2026-12-28',
                label: '28 Dec 2026',
                crate_count: crateCountA + crateCountB,
                passed_count: crateCountA + crateCountB,
                defect_count: 0,
                total_packets: (crateCountA + crateCountB) * 24,
                total_liters: (crateCountA + crateCountB) * 12,
                total_value_rs: 1000,
                shifts: [
                  {
                    id: 'Morning_Shift',
                    key: 'morning',
                    label: 'Morning Shift',
                    window: '09:00 - 14:00',
                    is_current: true,
                    path: '2026-12/Week-53/2026-12-28/Morning_Shift',
                    crate_count: crateCountA,
                    passed_count: crateCountA,
                    defect_count: 0,
                    total_packets: crateCountA * 24,
                    total_liters: crateCountA * 12,
                    total_value_rs: 500,
                  },
                  {
                    id: 'Evening_Shift',
                    key: 'evening',
                    label: 'Evening Shift',
                    window: '14:00 - 21:00',
                    is_current: false,
                    path: '2026-12/Week-53/2026-12-28/Evening_Shift',
                    crate_count: crateCountB,
                    passed_count: crateCountB,
                    defect_count: 0,
                    total_packets: crateCountB * 24,
                    total_liters: crateCountB * 12,
                    total_value_rs: 500,
                  },
                ],
              },
            ],
          },
        ],
      },
    ],
  };
}

describe('BUG-21 AuditLog historical selection safety', () => {
  beforeEach(() => {
    vi.restoreAllMocks();
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('never displays live crates when a selected shift fails with 503 and exposes retry', async () => {
    let fail = true;
    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/api/logs/hierarchy')) {
        return new Response(JSON.stringify(makeHierarchy()), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.includes('/api/logs/records')) {
        if (fail) {
          return new Response(JSON.stringify({ success: false, message: 'Disk error' }), {
            status: 503,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response(JSON.stringify([{ ...liveCrate, crate_id: 'HIST-MORN-001' }]), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      return new Response('', { status: 404 });
    }));

    render(<AuditLog crates={[liveCrate]} unavailable={false} loaded={true} />);
    await act(async () => {
      for (let i = 0; i < 6; i++) await Promise.resolve();
    });

    // Click into Morning Shift
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Open Morning Shift/i }));
      for (let i = 0; i < 8; i++) await Promise.resolve();
    });

    // CRITICAL: Must NOT render liveCrate under Morning Shift on 503!
    expect(screen.queryByText('LIVE-001')).toBeNull();
    const retryBtn = screen.getByRole('button', { name: /Retry/i });
    expect(retryBtn).toBeTruthy();

    fail = false;
    await act(async () => {
      fireEvent.click(retryBtn);
      for (let i = 0; i < 8; i++) await Promise.resolve();
    });
    expect(screen.getByText('HIST-MORN-001')).toBeTruthy();
  });

  it('ignores stale A response after selecting B and clears loading spinner on deselect', async () => {
    let resolveA!: (r: Response) => void;
    vi.stubGlobal('fetch', vi.fn((input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/api/logs/hierarchy')) {
        return Promise.resolve(
          new Response(JSON.stringify(makeHierarchy(501, 2)), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          }),
        );
      }
      if (url.includes('shift=Morning_Shift')) {
        return new Promise<Response>((resolve) => {
          resolveA = resolve;
        });
      }
      if (url.includes('shift=Evening_Shift')) {
        return Promise.resolve(
          new Response(JSON.stringify([{ ...liveCrate, crate_id: 'HIST-EVE-99' }]), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          }),
        );
      }
      return Promise.resolve(new Response('', { status: 404 }));
    }));

    render(<AuditLog crates={[liveCrate]} unavailable={false} loaded={true} />);
    await act(async () => {
      for (let i = 0; i < 6; i++) await Promise.resolve();
    });

    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Open Morning Shift/i }));
    });
    expect(screen.getByText(/Loading shift records/i)).toBeTruthy();

    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Open Evening Shift/i }));
      for (let i = 0; i < 8; i++) await Promise.resolve();
    });
    expect(screen.getByText('HIST-EVE-99')).toBeTruthy();

    // Delayed Morning_Shift resolves after Evening_Shift -> MUST NOT overwrite Evening_Shift
    await act(async () => {
      resolveA(
        new Response(JSON.stringify([{ ...liveCrate, crate_id: 'STALE-A-001' }]), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        }),
      );
      for (let i = 0; i < 8; i++) await Promise.resolve();
    });
    expect(screen.queryByText('STALE-A-001')).toBeNull();
    expect(screen.getByText('HIST-EVE-99')).toBeTruthy();
  });

  it('clears folderLoading on deselect and shows truncation warning when shift has >500 records', async () => {
    let pending = true;
    const rows500 = Array.from({ length: 500 }, (_, i) => ({ ...liveCrate, crate_id: `HIST-${i}` }));
    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/api/logs/hierarchy')) {
        return new Response(JSON.stringify(makeHierarchy(501, 2)), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.includes('/api/logs/records')) {
        if (pending) {
          return await new Promise<Response>(() => {});
        }
        return new Response(JSON.stringify(rows500), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      return new Response('', { status: 404 });
    }));

    render(<AuditLog crates={[liveCrate]} unavailable={false} loaded={true} />);
    await act(async () => {
      for (let i = 0; i < 6; i++) await Promise.resolve();
    });

    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Open Morning Shift/i }));
    });
    expect(screen.getByText(/Loading shift records/i)).toBeTruthy();

    // Navigate Back while request is pending -> must clear spinner cleanly without stalling
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Go up one folder level/i }));
      for (let i = 0; i < 4; i++) await Promise.resolve();
    });
    expect(screen.queryByText(/Loading shift records/i)).toBeNull();

    // Now test 501 total vs 500 loaded truncation banner
    pending = false;
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Open/i }));
      for (let i = 0; i < 4; i++) await Promise.resolve();
    });
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Open Morning Shift/i }));
      for (let i = 0; i < 8; i++) await Promise.resolve();
    });
    expect(screen.getByText(/truncated|latest 500 of 501/i)).toBeTruthy();
  });

  it('shows Unlock CTA on /api/logs/hierarchy 401 and reloads after aavin-auth-changed', async () => {
    let authed = false;
    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/api/logs/hierarchy')) {
        if (!authed) {
          return new Response(JSON.stringify({ success: false, message: 'Operator authentication required' }), {
            status: 401,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response(JSON.stringify(makeHierarchy()), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      return new Response('', { status: 404 });
    }));

    const authEvents: Event[] = [];
    const onAuthReq = (e: Event) => authEvents.push(e);
    window.addEventListener('aavin-auth-required', onAuthReq);
    try {
      render(<AuditLog crates={[liveCrate]} unavailable={false} loaded={true} />);
      await act(async () => {
        for (let i = 0; i < 8; i++) await Promise.resolve();
      });

      expect(screen.getByText(/Operator authentication required to view shift logs/i)).toBeTruthy();
      expect(authEvents).toHaveLength(0);

      fireEvent.click(screen.getByRole('button', { name: /^Unlock$/i }));
      expect(authEvents).toHaveLength(1);

      authed = true;
      await act(async () => {
        window.dispatchEvent(new CustomEvent('aavin-auth-changed', { detail: { authenticated: true } }));
        for (let i = 0; i < 8; i++) await Promise.resolve();
      });

      expect(screen.queryByText(/Operator authentication required to view shift logs/i)).toBeNull();
      expect(screen.getByText(/December 2026/i)).toBeTruthy();
    } finally {
      window.removeEventListener('aavin-auth-required', onAuthReq);
    }
  });

  it('distinguishes 404 empty shift CSV from 503 database unavailability during export', async () => {
    let exportStatus = 404;
    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/api/logs/hierarchy')) {
        return new Response(JSON.stringify(makeHierarchy()), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.includes('/api/export_csv')) {
        return new Response(
          exportStatus === 503 ? 'Audit database unavailable for CSV export.' : 'No audit logs available yet.',
          { status: exportStatus },
        );
      }
      return new Response('', { status: 404 });
    }));

    render(<AuditLog crates={[liveCrate]} unavailable={false} loaded={true} />);
    await act(async () => {
      for (let i = 0; i < 6; i++) await Promise.resolve();
    });

    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Recent crate inspections/i }));
      for (let i = 0; i < 4; i++) await Promise.resolve();
    });

    exportStatus = 404;
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Export shift CSV/i }));
      for (let i = 0; i < 4; i++) await Promise.resolve();
    });
    expect(screen.getByRole('alert').textContent).toContain('No audit records are available to export.');

    exportStatus = 503;
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Export shift CSV/i }));
      for (let i = 0; i < 4; i++) await Promise.resolve();
    });
    expect(screen.getByRole('alert').textContent).toContain('Audit database is temporarily unavailable. Try again.');
  });
});
