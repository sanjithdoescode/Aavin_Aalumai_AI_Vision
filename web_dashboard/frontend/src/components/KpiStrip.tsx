import { memo } from 'react';
import { Package, CheckCircle2, Droplets, IndianRupee, Layers } from 'lucide-react';
import { AnimatedCounter } from '@/components/ui/animated-counter';
import { selectShiftKpis, useStatsSelector, type StatsStore } from '../hooks/useSSE';

export const KpiStrip = memo(function KpiStrip({ statsStore }: { statsStore: StatsStore }) {
  const stats = useStatsSelector(statsStore, selectShiftKpis);
  const metrics = [
    {
      label: 'Crates inspected',
      value: stats ? <AnimatedCounter value={stats.total_crates} grouping="indian" /> : '—',
      icon: Package,
      detail: stats ? (
        <>
          <AnimatedCounter value={stats.passed_crates} grouping="indian" /> passed ·{' '}
          <AnimatedCounter value={stats.defect_crates} grouping="indian" /> defects
        </>
      ) : null,
    },
    {
      label: 'Pass rate',
      value: stats?.total_crates ? <AnimatedCounter value={stats.pass_rate_pct} decimals={1} grouping="indian" suffix="%" /> : '—',
      icon: CheckCircle2,
      tone: 'text-emerald-800',
    },
    {
      label: 'Milk pouches',
      value: stats ? <AnimatedCounter value={stats.total_packets} grouping="indian" /> : '—',
      icon: Layers,
    },
    {
      label: 'Milk volume',
      value: stats ? <AnimatedCounter value={stats.total_liters} decimals={1} grouping="indian" suffix=" L" /> : '—',
      icon: Droplets,
    },
    {
      label: 'Shift valuation',
      value: stats ? <AnimatedCounter value={stats.total_value_rs} grouping="indian" prefix="₹" /> : '—',
      icon: IndianRupee,
    },
  ];

  return (
    <dl className="grid grid-cols-2 gap-3 sm:grid-cols-3 xl:grid-cols-5">
      {metrics.map(({ label, value, icon: Icon, detail, tone }) => (
        <div key={label} className="console-panel min-w-0 p-4">
          <dt className="flex items-center gap-2 text-sm font-semibold text-slate-600">
            <Icon aria-hidden="true" className="size-4 shrink-0 text-blue-700" />{label}
          </dt>
          <dd className={`mt-2 break-words text-2xl font-bold tracking-tight ${tone ?? ''}`}>{value}</dd>
          {detail && <dd className="mt-1 text-xs text-slate-600">{detail}</dd>}
        </div>
      ))}
    </dl>
  );
});
