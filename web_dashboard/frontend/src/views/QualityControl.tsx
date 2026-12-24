import { memo, useMemo } from 'react';
import { AlertTriangle, CheckCircle2, ShieldCheck } from 'lucide-react';
import { AnimatedCounter } from '@/components/ui/animated-counter';
import { selectQualityShift, useStatsSelector, type StatsStore } from '../hooks/useSSE';
import { milkVariants } from '../lib/variants';
import type { CrateRecord } from '../types';

function reasonFor(crate: CrateRecord) {
  const verdict = crate.verdict.toUpperCase();
  if (verdict.startsWith('UNDERFILLED')) return 'Underfilled';
  if (verdict.startsWith('OVERFILLED')) return 'Overfilled';
  if (verdict.startsWith('MIXED')) return 'Mixed variants';
  return 'Other';
}

export interface CrateSummary {
  defectCount: number;
  sortedReasons: [string, number][];
  byVariant: Record<string, { total: number; passed: number; issues: number }>;
}

export function summarizeCrates(crates: CrateRecord[]): CrateSummary {
  const reasonTotals: Record<string, number> = {};
  const byVariant: Record<string, { total: number; passed: number; issues: number }> = {};
  let defectCount = 0;

  for (let i = 0; i < crates.length; i++) {
    const crate = crates[i];
    const isIssue = crate.verdict_level === 'warn' || crate.verdict_level === 'defect';
    const isPass = crate.verdict_level === 'pass';

    if (isIssue) {
      defectCount++;
      const reason = reasonFor(crate);
      reasonTotals[reason] = (reasonTotals[reason] ?? 0) + 1;
    }

    const bucket = byVariant[crate.dominant_id] ?? (byVariant[crate.dominant_id] = { total: 0, passed: 0, issues: 0 });
    bucket.total++;
    if (isPass) bucket.passed++;
    if (isIssue) bucket.issues++;
  }

  const sortedReasons = Object.entries(reasonTotals).sort((a, b) => b[1] - a[1]);
  return { defectCount, sortedReasons, byVariant };
}

export const QualityControl = memo(function QualityControl({ statsStore, crates, live, recordsState }: {
  statsStore: StatsStore;
  crates: CrateRecord[];
  live: boolean;
  recordsState: 'loading' | 'loaded' | 'unavailable';
}) {
  const stats = useStatsSelector(statsStore, selectQualityShift);
  const recordsMessage = recordsState === 'unavailable' ? 'Recent inspections unavailable.' : 'Loading recent inspections…';
  const { defectCount, sortedReasons, byVariant } = useMemo(() => summarizeCrates(crates), [crates]);

  return (
    <div className="space-y-5">
      <section aria-labelledby="quality-shift" className="console-panel p-4 sm:p-5">
        <h2 id="quality-shift" className="flex items-center gap-2 text-lg font-bold">
          <ShieldCheck aria-hidden="true" className="size-5 text-blue-700" />{live ? 'Shift compliance' : 'Last reported shift compliance'}
        </h2>
        <dl className="mt-4 grid grid-cols-3 gap-2 sm:gap-3">
          {[
            ['Pass rate', stats?.total_crates ? <AnimatedCounter value={stats.pass_rate_pct} decimals={1} grouping="indian" suffix="%" /> : '—'],
            ['Passed', stats ? <AnimatedCounter value={stats.passed_crates} grouping="indian" /> : '—'],
            ['Defects', stats ? <AnimatedCounter value={stats.defect_crates} grouping="indian" /> : '—'],
          ].map(([label, value]) => (
            <div key={String(label)} className="rounded-lg border border-slate-200 bg-slate-50 p-2.5 sm:p-3">
              <dt className="text-sm font-semibold text-slate-700">{label}</dt>
              <dd className="text-xl font-bold sm:text-2xl">{value}</dd>
            </div>
          ))}
        </dl>
      </section>
      <section aria-labelledby="variant-compliance">
        <h2 id="variant-compliance" className="mb-3 text-lg font-bold">12 L crate targets by variant</h2>
        <div className="grid gap-3 md:grid-cols-2 xl:grid-cols-3">
          {milkVariants.map((sku) => {
            const pouches = stats ? stats.variant_counts[sku.id] ?? 0 : undefined;
            const totalCrates = stats ? stats.crate_variant_counts[sku.id] ?? 0 : undefined;
            const variantStats = byVariant[sku.id];
            const recentCount = variantStats?.total ?? 0;
            const passed = variantStats?.passed ?? 0;
            const issues = variantStats?.issues ?? 0;
            return (
              <article key={sku.id} className={`rounded-xl border p-4 ${sku.color}`}>
                <h3 className="text-base font-bold text-slate-900">{sku.name}</h3>
                <p className={`mt-2 inline-flex rounded-md border px-2 py-1 text-sm font-semibold ${sku.tagColor}`}>{sku.targetPkts} pouches / 12 L</p>
                <dl className="mt-3 grid grid-cols-3 gap-2 border-t border-slate-200 pt-3 text-sm text-slate-700">
                  <div><dt>Crates</dt><dd className="font-bold">{totalCrates != null ? <AnimatedCounter value={totalCrates} grouping="indian" /> : '—'}</dd></div>
                  <div><dt>Pouches</dt><dd className="font-bold">{pouches != null ? <AnimatedCounter value={pouches} grouping="indian" /> : '—'}</dd></div>
                  <div><dt>Recent issues</dt><dd className="font-bold">{(recordsState === 'loaded' || recentCount) ? <AnimatedCounter value={issues} grouping="indian" /> : '—'}</dd></div>
                </dl>
                <p className="mt-3 flex items-center gap-2 border-t border-slate-200 pt-3 text-sm text-slate-700">
                  <CheckCircle2 aria-hidden="true" className="size-4 shrink-0 text-emerald-800" />
                  {recentCount ? (
                    <>
                      <AnimatedCounter value={passed} grouping="indian" /> of <AnimatedCounter value={recentCount} grouping="indian" /> recent inspections passed
                    </>
                  ) : recordsState === 'loaded' ? 'No recent inspections for this variant' : recordsMessage}
                </p>
              </article>
            );
          })}
        </div>
      </section>
      <section aria-labelledby="quality-defects" className="console-panel p-4 sm:p-5">
        <h2 id="quality-defects" className="flex items-center gap-2 text-lg font-bold">
          <AlertTriangle aria-hidden="true" className="size-5 text-amber-800" />Warnings and defects in recent inspections
        </h2>
        {defectCount ? (
          <dl className="mt-2 divide-y divide-slate-200">
            {sortedReasons.map(([reason, total]) => (
              <div key={reason} className="flex justify-between gap-3 py-2 text-sm"><dt>{reason}</dt><dd className="font-bold"><AnimatedCounter value={total} grouping="indian" /></dd></div>
            ))}
          </dl>
        ) : <p className="mt-2 text-sm text-slate-600">{recordsState === 'loaded' ? 'No warnings or defects in the recent records shown.' : recordsMessage}</p>}
      </section>
    </div>
  );
});
