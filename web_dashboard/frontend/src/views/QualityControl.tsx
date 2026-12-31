import '../styles/reports.css';
import { EmptyState, Meter, VariantMark } from '@/components/ui/operations';
import { memo, useMemo } from 'react';
import { AlertTriangle, Layers, ShieldCheck } from 'lucide-react';
import { count, passRate } from '@/lib/format';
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
  const { defectCount, sortedReasons, byVariant } = useMemo(
    () => summarizeCrates(recordsState === 'loaded' ? crates : []),
    [crates, recordsState],
  );

  return (
    <div className="report-grid">
      <section aria-labelledby="quality-shift" className="console-panel">
        <div className="panel-heading">
          <h2 id="quality-shift"><ShieldCheck aria-hidden="true" />{live ? 'Shift compliance' : 'Last reported shift compliance'}</h2>
        </div>
        <div className="compliance">
          <dl>
            <div><dt>Pass rate</dt><dd className="metric-value">{passRate(stats)}</dd></div>
            <div><dt>Passed</dt><dd className="metric-value">{count(stats?.passed_crates)}</dd></div>
            <div><dt>Defects</dt><dd className="metric-value">{count(stats?.defect_crates)}</dd></div>
          </dl>
          <Meter tone="pass" percent={stats?.total_crates ? stats.pass_rate_pct : 0} />
          <p>{stats ? count(stats.total_crates) + ' crates inspected this shift' : 'No shift data available'}</p>
        </div>
      </section>
      <section aria-labelledby="quality-defects" className="console-panel">
        <div className="panel-heading">
          <h2 id="quality-defects"><AlertTriangle aria-hidden="true" />Recent warnings and defects</h2>
          {recordsState === 'loaded' && <p>{count(defectCount)} of {count(crates.length)} inspections</p>}
        </div>
        {defectCount ? (
          <dl className="reason-list">
            {sortedReasons.map(([reason, total]) => (
              <div key={reason}>
                <dt>{reason}</dt>
                <dd><Meter tone="warn" percent={100 * total / crates.length} />{count(total)}</dd>
              </div>
            ))}
          </dl>
        ) : (
          <EmptyState busy={recordsState === 'loading'} error={recordsState === 'unavailable'}>
            {recordsState !== 'loaded' ? recordsMessage : crates.length ? 'No warnings or defects in recent inspections.' : 'No recent inspections.'}
          </EmptyState>
        )}
      </section>
      <section aria-labelledby="variant-compliance" className="console-panel col-span-full">
        <div className="panel-heading">
          <h2 id="variant-compliance"><Layers aria-hidden="true" />12 L crate targets by variant</h2>
          <p>{recordsState === 'loaded' ? 'Recent results cover ' + count(crates.length) + ' inspections' : recordsMessage}</p>
        </div>
        <div className="variant-columns" aria-hidden="true">
          <span>Milk variant</span><span>Shift crates</span><span>Shift pouches</span><span>Recent issues</span><span>Recent passes</span>
        </div>
        {milkVariants.map(sku => {
          const { total = 0, passed = 0, issues = 0 } = byVariant[sku.id] ?? {};
          return (
            <article key={sku.id} className="variant-columns">
              <div className="flex items-center gap-3">
                <VariantMark sku={sku.id} />
                <div>
                  <h3>{sku.name}</h3>
                  <p>{sku.targetPkts} pouches / 12 L</p>
                </div>
              </div>
              <dl>
                <div><dt>Shift crates</dt><dd>{stats ? count(stats.crate_variant_counts[sku.id] ?? 0) : '—'}</dd></div>
                <div><dt>Shift pouches</dt><dd>{stats ? count(stats.variant_counts[sku.id] ?? 0) : '—'}</dd></div>
                <div><dt>Recent issues</dt><dd className={issues ? 'with-issues' : ''}>{recordsState === 'loaded' ? count(issues) : '—'}</dd></div>
                <div>
                  <dt>Recent passes</dt>
                  <dd>
                    {total ? (
                      <>
                        <span>{count(passed)} / {count(total)}</span>
                        <Meter tone="pass" percent={100 * passed / total} />
                      </>
                    ) : <p>{recordsState === 'loaded' ? 'No recent inspections' : '—'}</p>}
                  </dd>
                </div>
              </dl>
            </article>
          );
        })}
      </section>
    </div>
  );
});
