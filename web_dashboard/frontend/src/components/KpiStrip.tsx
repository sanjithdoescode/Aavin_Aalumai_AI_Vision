import { Package, CheckCircle2, Droplets, IndianRupee, Layers } from 'lucide-react';
import { count, currency, passRate, volume } from '../lib/format';
import type { ProductionStats } from '../types';

export function KpiStrip({ stats }: { stats: ProductionStats | null }) {
  const metrics = [
    { label: 'Crates inspected', value: count(stats?.total_crates), icon: Package, detail: stats ? `${count(stats.passed_crates)} passed · ${count(stats.defect_crates)} defects` : null },
    { label: 'Pass rate', value: passRate(stats), icon: CheckCircle2, tone: 'text-emerald-800' },
    { label: 'Milk pouches', value: count(stats?.total_packets), icon: Layers },
    { label: 'Milk volume', value: stats ? `${volume(stats.total_liters)} L` : '—', icon: Droplets },
    { label: 'Shift valuation', value: currency(stats?.total_value_rs), icon: IndianRupee },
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
}
