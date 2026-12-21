import { lazy, Suspense, useEffect, useState, type FormEvent } from 'react';
import { KeyRound, LogOut } from 'lucide-react';
import { Navbar, navigateTo, useDashboardPath } from './components/Navbar';
import { KpiStrip } from './components/KpiStrip';
import { LiveOperations } from './views/LiveOperations';
import { Button } from '@/components/motion/button/base';
import { NotificationStack, type NotificationStackItem } from '@/components/motion/notification-stack';
import { Toaster, toast } from '@/components/ui/toast';
import { useSSE } from './hooks/useSSE';
import { getAuthStatus, loginOperator, logoutOperator, postJson } from './lib/api';
import { alertKey } from './lib/format';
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
  const [authenticated, setAuthenticated] = useState(false);
  const [showAuthModal, setShowAuthModal] = useState(false);
  const [tokenInput, setTokenInput] = useState('');
  const [authError, setAuthError] = useState('');
  const [authPending, setAuthPending] = useState(false);

  useEffect(() => {
    void getAuthStatus()
      .then((res) => setAuthenticated(Boolean(res.authenticated)))
      .catch(() => {});
    const onRequired = () => setShowAuthModal(true);
    const onChanged = (e: Event) => {
      const detail = (e as CustomEvent<{ authenticated?: boolean }>).detail;
      if (typeof detail?.authenticated === 'boolean') setAuthenticated(detail.authenticated);
    };
    window.addEventListener('aavin-auth-required', onRequired);
    window.addEventListener('aavin-auth-changed', onChanged);
    return () => {
      window.removeEventListener('aavin-auth-required', onRequired);
      window.removeEventListener('aavin-auth-changed', onChanged);
    };
  }, []);

  async function submitOperatorToken(event: FormEvent) {
    event.preventDefault();
    if (!tokenInput.trim() || authPending) return;
    setAuthPending(true);
    setAuthError('');
    try {
      await loginOperator(tokenInput.trim());
      setAuthenticated(true);
      setShowAuthModal(false);
      setTokenInput('');
      toast.success('Operator session unlocked.');
    } catch (error) {
      setAuthError(error instanceof Error ? error.message : 'Authentication failed.');
    } finally {
      setAuthPending(false);
    }
  }

  async function handleLogout() {
    await logoutOperator().catch(() => {});
    setAuthenticated(false);
    toast.success('Operator session locked.');
  }

  async function inspect() {
    const result = await mutate(postJson<{ crate: CrateRecord }>('/api/trigger_crate'), 'Inspecting crate…', (data) => `Crate ${data.crate.crate_id} inspected.`);
    if (result.ok) refreshCrates();
  }

  async function resetShift() {
    const result = await mutate(postJson('/api/reset_shift'), 'Resetting shift…', 'Shift counters reset.');
    if (result.ok) retry();
  }

  async function updateSettings(settings: { confidence_threshold?: number; auto_log_enabled?: boolean; error_correction_enabled?: boolean; camera_index?: string | number }) {
    const result = await mutate(postJson('/api/settings', settings), 'Saving settings…', 'Settings saved.');
    if (result.ok) retry();
    return result;
  }

  const dataFailed = (path === '/audit' && errors.crates)
    || (['/', '/quality', '/analytics', '/settings'].includes(path) && !live && errors.stats);

  const alertItems: NotificationStackItem[] = alerts.map((alert) => ({
    id: alertKey(alert),
    title: alert.message,
    description: alert.crate_id && alert.crate_id !== 'N/A' ? `Crate ${alert.crate_id}` : undefined,
    trailing: alert.timestamp,
  }));

  const authControls = authenticated ? (
    <Button variant="secondary" size="sm" onClick={() => void handleLogout()} aria-label="Lock operator session">
      <LogOut aria-hidden="true" className="size-4" />
      <span className="hidden sm:inline">Lock</span>
    </Button>
  ) : (
    <Button variant="secondary" size="sm" onClick={() => setShowAuthModal(true)} aria-label="Unlock operator controls">
      <KeyRound aria-hidden="true" className="size-4" />
      <span className="hidden sm:inline">Unlock</span>
    </Button>
  );

  return (
    <Navbar path={path} live={live} connectionLabel={connectionLabel} authControls={authControls}>
      {showAuthModal && (
        <div role="dialog" aria-modal="true" aria-labelledby="operator-auth-title" className="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/50 p-4">
          <form onSubmit={submitOperatorToken} className="w-full max-w-md space-y-4 rounded-xl border border-slate-200 bg-white p-6 shadow-xl">
            <h2 id="operator-auth-title" className="text-lg font-bold text-slate-900">Operator Sign-In</h2>
            <p className="text-sm text-slate-600">
              Enter the operator token configured in <code className="rounded bg-slate-100 px-1 py-0.5 text-xs">AAVIN_API_TOKEN</code> or{' '}
              <code className="rounded bg-slate-100 px-1 py-0.5 text-xs">.aavin_api_token</code> to unlock control actions.
            </p>
            <div>
              <label htmlFor="operator-token-input" className="mb-1 block text-sm font-medium text-slate-700">Operator Token</label>
              <input
                id="operator-token-input"
                type="password"
                autoComplete="current-password"
                value={tokenInput}
                onChange={(e) => setTokenInput(e.target.value)}
                className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm focus:border-blue-600 focus:outline-none"
                placeholder="Paste operator token"
              />
            </div>
            {authError && <p role="alert" className="text-sm text-red-700">{authError}</p>}
            <div className="flex justify-end gap-2">
              <Button type="button" variant="secondary" size="sm" onClick={() => setShowAuthModal(false)}>Cancel</Button>
              <Button type="submit" size="sm" disabled={authPending || !tokenInput.trim()}>
                {authPending ? 'Verifying…' : 'Unlock'}
              </Button>
            </div>
          </form>
        </div>
      )}
      {dataFailed && (
        <div role="status" className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-amber-300 bg-amber-50 p-3 text-sm text-amber-950">
          <span>Some dashboard data could not be refreshed.</span>
          <Button variant="secondary" size="sm" onClick={retry}>Retry</Button>
        </div>
      )}
      <Suspense fallback={<p role="status" className="rounded-xl border border-slate-200 bg-white p-5">Loading view…</p>}>
        {path === '/' && <>
          <LiveOperations
            stats={stats}
            live={live}
            onTriggerInspection={inspect}
            onResetShift={resetShift}
            onTogglePrecision={(enabled) => updateSettings({ error_correction_enabled: enabled })}
          />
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
      <div className="fixed bottom-4 right-4 z-40 w-[min(22rem,calc(100vw-2rem))]">
        <NotificationStack
          items={alertItems}
          maxVisible={3}
          collapsedLabel="Recent alerts"
          expandedLabel="View audit log"
          emptyLabel={errors.alerts ? 'Alerts unavailable' : 'All caught up'}
          onViewAll={() => navigateTo('/audit')}
          className="shadow-lg"
        />
      </div>
      <Toaster position="bottom-center" />
    </Navbar>
  );
}
