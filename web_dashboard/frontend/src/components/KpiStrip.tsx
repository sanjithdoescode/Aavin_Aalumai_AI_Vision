import { memo } from 'react';
import { Package, CircleCheck, Droplets, IndianRupee, Layers } from 'lucide-react';
import { selectShiftKpis, useStatsSelector, type StatsStore } from '@/hooks/useSSE';
import { count, currency, passRate, volume } from '@/lib/format';
import { Meter } from './ui/operations';

export const KpiStrip = memo(function KpiStrip({ statsStore }: { statsStore: StatsStore }) {
  const stats = useStatsSelector(statsStore, selectShiftKpis);
  const metrics = [
    { label: 'Crates inspected', icon: Package, value: count(stats?.total_crates) },
    { label: 'Pass rate', icon: CircleCheck, value: passRate(stats) },
    { label: 'Milk pouches', icon: Layers, value: count(stats?.total_packets) },
    { label: 'Milk volume', icon: Droplets, value: volume(stats?.total_liters), unit: 'L' },
    { label: 'Shift valuation', icon: IndianRupee, value: currency(stats?.total_value_rs) },
  ];
  return (
    <div className="console-panel shift-totals">
      <dl className="kpi-strip">
        {metrics.map(({ label, value, icon: Icon, unit }) => (
          <div key={label}>
            <dt><Icon aria-hidden="true" size={16} />{label}</dt>
            <dd className="metric-value">{value}{unit && stats && <small> {unit}</small>}</dd>
          </div>
        ))}
      </dl>
      {stats && (
        <div className="shift-ratio">
          <span>{count(stats.passed_crates)} passed</span>
          <Meter tone="pass" percent={stats.total_crates ? stats.pass_rate_pct : 0} />
          <span>{count(stats.defect_crates)} defects</span>
        </div>
      )}
    </div>
  );
});
