import type { AlertItem } from '../types';

const integerFormat = new Intl.NumberFormat('en-IN');
const volumeFormat = new Intl.NumberFormat('en-IN', { minimumFractionDigits: 1, maximumFractionDigits: 1 });
const currencyFormat = new Intl.NumberFormat('en-IN', { style: 'currency', currency: 'INR', maximumFractionDigits: 0 });

export const count = (value?: number | null) => value == null ? '—' : integerFormat.format(value);
export const volume = (value?: number | null) => value == null ? '—' : volumeFormat.format(value);
export const currency = (value?: number | null) => value == null ? '—' : currencyFormat.format(value);
export const passRate = (stats: { total_crates: number; pass_rate_pct: number } | null) =>
  stats?.total_crates ? `${volume(stats.pass_rate_pct)}%` : '—';

export function alertKey(alert: AlertItem) {
  return alert.id ?? JSON.stringify([alert.timestamp, alert.level, alert.crate_id, alert.message]);
}
