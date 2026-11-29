import { lazy, Suspense } from 'react';
import { Navbar, useDashboardPath } from './components/Navbar';
import { KpiStrip } from './components/KpiStrip';
import { LiveOperations } from './views/LiveOperations';
import { Toaster, toast } from '@/components/ui/toast';
import { useSSE } from './hooks/useSSE';
import { postJson } from './lib/api';
import type { CrateRecord } from './types';

const QualityControl = lazy(() => import('./views/QualityControl').then((module) => ({ default: module.QualityControl })));
const AuditLog = lazy(() => import('./views/AuditLog').then((module) => ({ default: module.AuditLog })));
const AnalyticsView = lazy(() => import('./views/AnalyticsView').then((module) => ({ default: module.AnalyticsView })));
const SettingsView = lazy(() => import('./views/SettingsView').then((module) => ({ default: module.SettingsView })));

async function mutate<T>(request: Promise<T>, pending: string, success: string | ((data: T) => string)) {
  const id = toast.loading(pending);
  try {
    const result = await request;
    toast.success(typeof success === 'function' ? success(result) : success, { id, duration: 4000 });
    return { ok: true as const };
  } catch (error) {
    const message = error instanceof Error ? error.message : 'Request failed.';
    toast.error(message, { id, duration: 6500 });
    return { ok: false as const, message };
  }
}

export function App() {
  const path = useDashboardPath();
  const showTelemetry = path !== '/audit';
  const { stats, crates, cratesLoaded, alerts, errors, live, connectionLabel, refreshCrates, retry } = useSSE({ showTelemetry });

  async function inspect() {
    const result = await mutate(postJson<{ crate: CrateRecord }>('/api/trigger_crate'), 'Inspecting crate…', (data) => `Crate ${data.crate.crate_id} inspected.`);
    if (result.ok) refreshCrates();
  }

  async function resetShift() {
    const result = await mutate(postJson('/api/reset_shift'), 'Resetting shift…', 'Shift counters reset.');
    if (result.ok) retry();
  }

  async function updateSettings(settings: { confidence_threshold?: number; auto_log_enabled?: boolean; camera_index?: string | number }) {
    const result = await mutate(postJson('/api/settings', settings), 'Saving settings…', 'Settings saved.');
    if (result.ok) retry();
    return result;
  }

  const dataFailed = (path === '/audit' && errors.crates)
    || (['/', '/quality', '/analytics', '/settings'].includes(path) && !live && errors.stats);

  return (
    <Navbar path={path} live={live} connectionLabel={connectionLabel} alerts={alerts} alertsUnavailable={Boolean(errors.alerts)}>
      {dataFailed && (
        <div role="status" className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-amber-300 bg-amber-50 p-3 text-sm text-amber-950">
          <span>Some dashboard data could not be refreshed.</span>
          <button type="button" className="console-button" onClick={retry}>Retry</button>
        </div>
      )}
      <Suspense fallback={<p role="status" className="rounded-xl border border-slate-200 bg-white p-5">Loading view…</p>}>
        {path === '/' && <>
          <LiveOperations stats={stats} live={live} alerts={alerts} onTriggerInspection={inspect} onResetShift={resetShift} />
          <section aria-labelledby="shift-summary">
            <h2 id="shift-summary" className="mb-3 text-lg font-bold">{live ? 'Shift summary' : 'Last reported shift summary'}</h2>
            <KpiStrip stats={stats} />
          </section>
        </>}
        {path === '/quality' && <QualityControl stats={stats} crates={crates} live={live} recordsState={errors.crates ? 'unavailable' : cratesLoaded ? 'loaded' : 'loading'} />}
        {path === '/audit' && <AuditLog crates={crates} loaded={cratesLoaded} unavailable={Boolean(errors.crates)} />}
        {path === '/analytics' && <AnalyticsView stats={stats} live={live} />}
        {path === '/settings' && <SettingsView stats={stats} live={live} onUpdateSettings={updateSettings} />}
      </Suspense>
      <Toaster position="bottom-right" />
    </Navbar>
  );
}
