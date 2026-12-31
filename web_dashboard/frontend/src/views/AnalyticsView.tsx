import { memo, useState } from 'react';
import { ChartPie, Clock, Droplets, Gauge, Timer } from 'lucide-react';
import '../styles/reports.css';
import { EmptyState } from '@/components/ui/operations';
import { count, volume } from '@/lib/format';
import { KpiStrip } from '../components/KpiStrip';
import { useStatsSelector, type StatsStore } from '../hooks/useSSE';
import { milkVariantColors, milkVariantName } from '../lib/variants';
import type { ProductionStats } from '../types';

const plantClock = new Intl.DateTimeFormat('en-IN', {
  timeZone: 'Asia/Kolkata', day: 'numeric', month: 'short', year: 'numeric',
  hour: '2-digit', minute: '2-digit', hourCycle: 'h23',
});

function parsePlantTime(value: string) {
  const iso = value.replace(' ', 'T');
  return Date.parse(/(?:Z|[+-]\d{2}:?\d{2})$/i.test(iso) ? iso : iso + '+05:30');
}

// Server seconds advance even when the rounded rates and elapsed minute are unchanged.
function selectAnalyticsShift(stats: ProductionStats | null) {
  if (!stats) return null;
  const started = parsePlantTime(stats.shift_start);
  const elapsed = parsePlantTime(stats.server_time) - started;
  const hours = elapsed / 3_600_000;
  return {
    started,
    elapsedMinutes: hours > 0 ? Math.floor(elapsed / 60_000) : null,
    cratesPerHour: hours > 0 ? Math.round(stats.total_crates / hours) : null,
    litresPerHour: hours > 0 ? volume(stats.total_liters / hours) : '—',
    pouches: stats.variant_counts,
    crates: stats.crate_variant_counts,
  };
}

const VariantMix = memo(function VariantMix({ pouches, crates }: {
  pouches: Record<string, number>;
  crates: Record<string, number>;
}) {
  const [unit, setUnit] = useState<'Pouches' | 'Crates'>('Pouches');
  const counts = unit === 'Pouches' ? pouches : crates;
  const singular = unit === 'Pouches' ? 'pouch' : 'crate';
  const entries = Object.entries(counts ?? {})
    .filter(([, amount]) => amount > 0)
    .sort((a, b) => b[1] - a[1]);
  const total = entries.reduce((sum, [, amount]) => sum + amount, 0);
  let offset = 0;
  const segments = entries.map(([sku, amount]) => {
    const share = 100 * amount / total;
    const segment = { sku, amount, share, start: offset };
    offset += share;
    return segment;
  });

  return (
    <section aria-labelledby="sku-mix" className="console-panel">
      <div className="panel-heading">
        <h2 id="sku-mix"><ChartPie aria-hidden="true" />Milk variant mix</h2>
        <fieldset className="mix-switch">
          <legend className="sr-only">Measure milk variants by</legend>
          {(['Pouches', 'Crates'] as const).map(option => (
            <label key={option}>
              <input className="sr-only" type="radio" name="mix-unit" checked={unit === option}
                onChange={() => setUnit(option)} />
              {option}
            </label>
          ))}
        </fieldset>
      </div>
      {segments.length ? (
        <div className="variant-mix">
          <div className="mix-chart">
            <svg viewBox="0 0 120 120" aria-hidden="true" className="-rotate-90">
              {segments.map(({ sku, share, start }) => (
                <circle key={sku} cx="60" cy="60" r="50" pathLength="100" strokeWidth="15" fill="none"
                  strokeDasharray={`${share} 100`} strokeDashoffset={-start} className={milkVariantColors(sku).ring} />
              ))}
            </svg>
            <div><strong>{count(total)}</strong>{unit}</div>
          </div>
          <dl>
            {segments.map(({ sku, amount, share }) => (
              <div key={sku}>
                <dt><span className={milkVariantColors(sku).fill} aria-hidden="true" />{milkVariantName(sku)}</dt>
                <dd>{count(amount)} {amount === 1 ? singular : unit.toLowerCase()}</dd>
                <dd>{volume(share)}%</dd>
              </div>
            ))}
          </dl>
        </div>
      ) : <EmptyState>No {unit.toLowerCase()} recorded this shift.</EmptyState>}
    </section>
  );
});

export const AnalyticsView = memo(function AnalyticsView({ statsStore, live, unavailable = false }: {
  statsStore: StatsStore;
  live: boolean;
  unavailable?: boolean;
}) {
  const stats = useStatsSelector(statsStore, selectAnalyticsShift);
  if (!stats) return (
    <EmptyState error={unavailable} busy={!unavailable}>
      {unavailable ? 'Shift metrics are unavailable.' : 'Loading shift metrics…'}
    </EmptyState>
  );

  return (
    <div className="report-grid analytics">
      <section aria-labelledby="analytics-summary" className="col-span-full">
        <div className="summary-heading">
          <h2 id="analytics-summary">{live ? 'Current shift summary' : 'Last reported shift summary'}</h2>
          <p className="flex items-center gap-2"><Clock aria-hidden="true" size={15} />
            {Number.isFinite(stats.started) ? 'Started ' + plantClock.format(stats.started) + ' IST' : 'Start time unavailable'}
          </p>
        </div>
        <KpiStrip statsStore={statsStore} />
      </section>
      <section aria-labelledby="throughput" className="console-panel">
        <div className="panel-heading">
          <h2 id="throughput"><Timer aria-hidden="true" />Average shift throughput</h2>
        </div>
        <dl className="throughput">
          <div>
            <dt><Gauge aria-hidden="true" size={20} />Crates per hour</dt>
            <dd className="metric-value">{count(stats.cratesPerHour)}</dd>
          </div>
          <div>
            <dt><Droplets aria-hidden="true" size={20} />Litres per hour</dt>
            <dd className="metric-value">{stats.litresPerHour}</dd>
          </div>
          <div>
            <dt>Elapsed shift time</dt>
            <dd>{stats.elapsedMinutes == null ? '—' : Math.floor(stats.elapsedMinutes / 60) + 'h ' + stats.elapsedMinutes % 60 + 'm'}</dd>
          </div>
        </dl>
      </section>
      <VariantMix pouches={stats.pouches} crates={stats.crates} />
    </div>
  );
});
