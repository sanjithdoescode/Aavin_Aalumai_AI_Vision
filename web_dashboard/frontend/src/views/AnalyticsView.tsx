import { memo, useMemo } from 'react';
import { Clock, Droplets, Gauge } from 'lucide-react';
import { AnimatedCounter } from '@/components/ui/animated-counter';
import { KpiStrip } from '../components/KpiStrip';
import { selectAnalyticsShift, useStatsSelector, type StatsStore } from '../hooks/useSSE';
import { milkVariantBarColors, milkVariantName } from '../lib/variants';

function parsePlantTime(value: string) {
  return Date.parse(value.replace(' ', 'T') + '+05:30');
}

export const AnalyticsView = memo(function AnalyticsView({ statsStore, live }: { statsStore: StatsStore; live: boolean }) {
  const stats = useStatsSelector(statsStore, selectAnalyticsShift);
  const variantCounts = stats?.variant_counts;

  const { variants, variantTotal } = useMemo(() => {
    if (!variantCounts) return { variants: [] as [string, number][], variantTotal: 0 };
    const entries = Object.entries(variantCounts).filter(([, packets]) => packets > 0).sort((a, b) => b[1] - a[1]);
    const total = entries.reduce((sum, [, packets]) => sum + packets, 0);
    return { variants: entries, variantTotal: total };
  }, [variantCounts]);

  if (!stats) return <p role="status" className="console-panel p-5">Shift metrics are unavailable.</p>;

  const started = parsePlantTime(stats.shift_start);
  const observed = parsePlantTime(stats.server_time);
  const elapsedHours = (observed - started) / 3_600_000;
  const hasDuration = Number.isFinite(elapsedHours) && elapsedHours > 0;

  return (
    <div className="space-y-5">
      <section aria-labelledby="analytics-summary">
        <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
          <h2 id="analytics-summary" className="text-lg font-bold">{live ? 'Current shift summary' : 'Last reported shift summary'}</h2>
          <p className="flex items-center gap-2 text-sm text-slate-700">
            <Clock aria-hidden="true" className="size-4 text-blue-700" />Shift started {Number.isFinite(started) ? stats.shift_start : 'at an unavailable time'}
          </p>
        </div>
        <KpiStrip statsStore={statsStore} />
      </section>
      <div className="grid gap-4 lg:grid-cols-[minmax(0,2fr)_minmax(0,3fr)]">
        <section aria-labelledby="throughput" className="console-panel p-4 sm:p-5">
          <h2 id="throughput" className="text-lg font-bold">Average shift throughput</h2>
          <p className="mt-1 text-sm text-slate-600">Based on elapsed shift time.</p>
          <dl className="mt-4 grid grid-cols-2 gap-3">
            <div className="rounded-lg border border-slate-200 bg-slate-50 p-3">
              <dt className="flex items-center gap-2 text-sm font-semibold"><Gauge aria-hidden="true" className="size-4 text-blue-700" />Crates per hour</dt>
              <dd className="mt-2 text-2xl font-bold">{hasDuration ? <AnimatedCounter value={Math.round(stats.total_crates / elapsedHours)} grouping="indian" /> : '—'}</dd>
            </div>
            <div className="rounded-lg border border-slate-200 bg-slate-50 p-3">
              <dt className="flex items-center gap-2 text-sm font-semibold"><Droplets aria-hidden="true" className="size-4 text-blue-700" />Litres per hour</dt>
              <dd className="mt-2 text-2xl font-bold">{hasDuration ? <AnimatedCounter value={stats.total_liters / elapsedHours} decimals={1} grouping="indian" /> : '—'}</dd>
            </div>
          </dl>
        </section>
        <section aria-labelledby="sku-mix" className="console-panel p-4 sm:p-5">
          <h2 id="sku-mix" className="text-lg font-bold">Pouches by milk variant</h2>
          {variants.length ? (
            <ul className="mt-4 space-y-4">
              {variants.map(([sku, packets]) => {
                const share = 100 * packets / variantTotal;
                const barColors = milkVariantBarColors(sku);
                return (
                  <li key={sku}>
                    <div className="flex flex-wrap justify-between gap-2 text-sm">
                      <span className="font-semibold">{milkVariantName(sku)}</span>
                      <span>
                        <AnimatedCounter value={packets} grouping="indian" /> pouches ·{' '}
                        <AnimatedCounter value={share} decimals={1} grouping="indian" suffix="%" />
                      </span>
                    </div>
                    <div aria-hidden="true" className={`mt-1.5 h-2 overflow-hidden rounded-full ${barColors.track}`}>
                      <div className={`h-full rounded-full ${barColors.fill}`} style={{ width: `${share}%` }} />
                    </div>
                  </li>
                );
              })}
            </ul>
          ) : <p className="mt-3 text-sm text-slate-600">No pouches recorded this shift.</p>}
        </section>
      </div>
    </div>
  );
});
