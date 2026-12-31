import { memo, useMemo } from 'react';
import { ChartPie, Clock, Droplets, Gauge, Timer } from 'lucide-react';
import '../styles/reports.css';
import { EmptyState } from '@/components/ui/operations';
import { count, volume } from '@/lib/format';
import { KpiStrip } from '../components/KpiStrip';
import { selectAnalyticsShift, useStatsSelector, type StatsStore } from '../hooks/useSSE';
import { milkVariantColors, milkVariantName } from '../lib/variants';

function parsePlantTime(value: string) {
  return Date.parse(value.replace(' ', 'T') + '+05:30');
}

export const AnalyticsView = memo(function AnalyticsView({ statsStore, live }: { statsStore: StatsStore; live: boolean }) {
  const stats = useStatsSelector(statsStore, selectAnalyticsShift);
  const variantCounts = stats?.variant_counts;

  const { variants, variantTotal, chart } = useMemo(() => {
    if (!variantCounts) return { variants: [] as [string, number][], variantTotal: 0, chart: null };
    const entries = Object.entries(variantCounts).filter(([, packets]) => packets > 0).sort((a, b) => b[1] - a[1]);
    const total = entries.reduce((sum, [, packets]) => sum + packets, 0);
    let offset = 0;
    const chart = entries.map(([sku, packets]) => {
      const share = 100 * packets / total;
      const start = offset;
      offset += share;
      return (
        <circle key={sku} cx="60" cy="60" r="50" pathLength="100" strokeWidth="17" fill="none"
          strokeDasharray={`${share} 100`} strokeDashoffset={-start} className={milkVariantColors(sku).ring} />
      );
    });
    return { variants: entries, variantTotal: total, chart };
  }, [variantCounts]);

  if (!stats) return <EmptyState error>Shift metrics are unavailable.</EmptyState>;

  const started = parsePlantTime(stats.shift_start);
  const observed = parsePlantTime(stats.server_time);
  const elapsedHours = (observed - started) / 3_600_000;
  const hasDuration = Number.isFinite(elapsedHours) && elapsedHours > 0;

  const elapsedMinutes = Math.floor(elapsedHours * 60);
  return (
    <div className="report-grid analytics">
      <section aria-labelledby="analytics-summary" className="col-span-full">
        <div className="summary-heading">
          <h2 id="analytics-summary">{live ? 'Current shift summary' : 'Last reported shift summary'}</h2>
          <p className="flex items-center gap-2"><Clock aria-hidden="true" size={15} />
            {Number.isFinite(started) ? 'Started ' + stats.shift_start + ' IST' : 'Start time unavailable'}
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
            <dd className="metric-value">{hasDuration ? count(Math.round(stats.total_crates / elapsedHours)) : '—'}</dd>
          </div>
          <div>
            <dt><Droplets aria-hidden="true" size={20} />Litres per hour</dt>
            <dd className="metric-value">{hasDuration ? volume(stats.total_liters / elapsedHours) : '—'}</dd>
          </div>
          <div>
            <dt>Elapsed shift time</dt>
            <dd>{hasDuration ? Math.floor(elapsedMinutes / 60) + 'h ' + elapsedMinutes % 60 + 'm' : '—'}</dd>
          </div>
        </dl>
      </section>
      <section aria-labelledby="sku-mix" className="console-panel">
        <div className="panel-heading">
          <h2 id="sku-mix"><ChartPie aria-hidden="true" />Pouches by milk variant</h2>
        </div>
        {variants.length ? (
          <div className="variant-mix">
            <div className="mix-chart">
              <svg viewBox="0 0 120 120" aria-hidden="true" className="-rotate-90">{chart}</svg>
              <div><strong>{count(variantTotal)}</strong>Pouches</div>
            </div>
            <dl>
              {variants.map(([sku, packets]) => (
                <div key={sku}>
                  <dt>
                    <span className={milkVariantColors(sku).fill} aria-hidden="true" />{milkVariantName(sku)}
                  </dt>
                  <dd>{count(packets)} pouches</dd>
                  <dd>{volume(100 * packets / variantTotal)}%</dd>
                </div>
              ))}
            </dl>
          </div>
        ) : <EmptyState>No pouches recorded this shift.</EmptyState>}
      </section>
    </div>
  );
});
