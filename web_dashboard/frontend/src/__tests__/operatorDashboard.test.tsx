import { afterEach, expect, it } from 'vitest';
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { PouchGauge } from '../components/PouchGauge';
import { RecentInspections } from '../components/RecentInspections';
import { deriveConnectionInfo, selectConnectionSlice } from '../hooks/useSSE';
import type { CrateRecord } from '../types';

afterEach(cleanup);

it.each([12, 24, 60])('shows overfill beyond a %i pouch target and clears unavailable readings', target => {
  const { rerender } = render(<PouchGauge actual={target + 1} expected={target} />);
  const reading = screen.getByRole('definition');
  expect(reading.textContent).toBe(`${target + 1} / ${target}`);
  rerender(<PouchGauge />);
  expect(reading.textContent).toBe('—');
});

it('keeps the latest five recorded inspections separate from the live verdict and clears unavailable history', () => {
  const crates: CrateRecord[] = Array.from({ length: 6 }, (_, i) => ({
    crate_id: `CR-${6 - i}`, timestamp: '10:00:00', dominant_id: 'blue_500', dominant_name: 'Aavin Delite 500ml',
    verified_packets: 24, expected_packets: 24, total_packets: 24, raw_optical_packets: 23,
    total_liters: 12, total_value_rs: 528, verdict: 'PASSED', verdict_level: 'pass',
    breakdown: { blue_500: 24 }, snapshot_url: '',
  }));
  const { rerender } = render(<RecentInspections crates={crates} loaded unavailable={false} />);
  const table = within(screen.getByRole('table', { name: 'Recent inspections' }));
  expect(table.getAllByRole('rowheader').map(node => node.textContent)).toEqual(['CR-6', 'CR-5', 'CR-4', 'CR-3', 'CR-2']);
  expect(table.getAllByText('24 / 24')).toHaveLength(5);
  expect(screen.getByRole('link', { name: 'View audit log' }).getAttribute('href')).toBe('/audit?recent');
  rerender(<RecentInspections crates={crates} loaded unavailable />);
  expect(screen.queryByRole('table')).toBeNull();
  expect(screen.getByRole('status').textContent).toBe('Recent inspections unavailable.');
});

it('finds warnings and defects beyond the five visible rows and resets after history clears', () => {
  const rows: CrateRecord[] = Array.from({ length: 8 }, (_, i) => ({
    crate_id: `C-${i}`, timestamp: '10:00:00', dominant_id: 'gold_500', dominant_name: 'Aavin Gold 500ml',
    verified_packets: 24, expected_packets: 24, total_packets: 24, raw_optical_packets: 24,
    total_liters: 12, total_value_rs: 528, verdict: 'PASSED', verdict_level: 'pass',
    breakdown: { gold_500: 24 }, snapshot_url: '',
  }));
  const flagged = [...rows];
  flagged[1] = { ...rows[1], verdict: 'MIXED', verdict_level: 'warn' };
  flagged[7] = { ...rows[7], verdict: 'UNDERFILLED', verdict_level: 'defect' };
  const history = (crates: CrateRecord[]) => <RecentInspections crates={crates} loaded unavailable={false} />;
  const { rerender } = render(history(flagged));
  fireEvent.click(screen.getByRole('button', { name: 'Issues only', pressed: false }));
  expect(screen.getAllByRole('rowheader').map(row => row.textContent)).toEqual(['C-1', 'C-7']);
  expect(screen.getByText('2 issues in the last 8 crates')).toBeTruthy();
  rerender(history(rows));
  expect(screen.getByRole('status').textContent).toContain('No warnings or defects');
  rerender(history([]));
  rerender(history(rows));
  expect(screen.getByRole('button', { name: 'Issues only', pressed: false })).toBeTruthy();
  expect(screen.getAllByRole('rowheader')).toHaveLength(5);
});

it('keeps the status indicator consistent when a live stream reports degraded health', () => {
  const live = { ...selectConnectionSlice(null), countingActiveOverride: true };
  const state = (changes: Partial<typeof live>) => deriveConnectionInfo({ ...live, ...changes }, true, false, true);
  expect(state({})).toEqual({ countingActive: true, connectionLabel: 'Live data' });
  expect(state({ cameraStalled: true })).toEqual({ countingActive: false, connectionLabel: 'Camera paused' });
  expect(state({ cameraStandby: true })).toEqual({ countingActive: false, connectionLabel: 'Camera standby' });
  expect(state({ persistenceOk: false })).toEqual({ countingActive: false, connectionLabel: 'Persistence degraded' });
  expect(state({ journalPaused: true })).toEqual({ countingActive: false, connectionLabel: 'Persistence degraded' });
  expect(state({ pipelineError: true })).toEqual({ countingActive: false, connectionLabel: 'Pipeline error' });
  expect(state({ countingActiveOverride: false })).toEqual({ countingActive: false, connectionLabel: 'Counting paused' });
});
