import { lazy, memo, Suspense, useCallback, useEffect, useMemo, useState, type FormEvent } from 'react';
import { KeyRound, LogOut } from 'lucide-react';
import { Navbar, navigateTo, useDashboardPath } from './components/Navbar';
import { KpiStrip } from './components/KpiStrip';
import { LiveOperations } from './views/LiveOperations';
import { Button } from '@/components/motion/button/base';
import type { NotificationStackItem } from '@/components/motion/notification-stack';
import { LazyToaster, toast } from '@/lib/toast';
import {
  deriveConnectionInfo,
  selectConnectionSlice,
  selectHealthBannerState,
  useSSE,
  useStatsSelector,
  type StatsStore,
} from './hooks/useSSE';
import { getAuthGeneration, getAuthStatus, loginOperator, logoutOperator, postJson, tryAutoLoginOperator } from './lib/api';
import { alertKey } from './lib/format';
import type { CrateRecord } from './types';

const loadMotionProvider = () =>
  import('@/components/motion/motion-provider').then(async (mod) => {
    await mod.loadMotionFeatures();
    return mod;
  });

const QualityControl = lazy(() =>
  Promise.all([import('./views/QualityControl'), loadMotionProvider()]).then(
    ([module, { withMotion }]) => ({ default: withMotion(module.QualityControl) }),
  ),
);
const AuditLog = lazy(() =>
  Promise.all([import('./views/AuditLog'), loadMotionProvider()]).then(
    ([module, { withMotion }]) => ({ default: withMotion(module.AuditLog) }),
  ),
);
const AnalyticsView = lazy(() =>
  Promise.all([import('./views/AnalyticsView'), loadMotionProvider()]).then(
    ([module, { withMotion }]) => ({ default: withMotion(module.AnalyticsView) }),
  ),
);
const SettingsView = lazy(() =>
  Promise.all([import('./views/SettingsView'), loadMotionProvider()]).then(
    ([module, { withMotion }]) => ({ default: withMotion(module.SettingsView) }),
  ),
);
const NotificationStack = lazy(() =>
  Promise.all([import('@/components/motion/notification-stack'), loadMotionProvider()]).then(
    ([module, { withMotion }]) => ({ default: withMotion(module.NotificationStack) }),
  ),
);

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

const HealthBanners = memo(function HealthBanners({
  statsStore,
  showTelemetry,
}: {
  statsStore: StatsStore;
  showTelemetry: boolean;
}) {
  const {
    persistenceDegraded,
    pipelineError,
    quarantinedOutboxCount,
    unresolvedExits,
    pendingInspections,
  } = useStatsSelector(statsStore, selectHealthBannerState, { enabled: showTelemetry });

  return (
    <>
      {persistenceDegraded && (
        <div role="alert" className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-rose-300 bg-rose-50 p-3 text-sm font-semibold text-rose-950">
          <span>
            Persistence degraded: automated crate logging is paused until storage/outbox health recovers
            {quarantinedOutboxCount > 0 ? ` · ${quarantinedOutboxCount} quarantined` : ''}
            {unresolvedExits > 0 ? ` · ${unresolvedExits} unresolved exits` : ''}
            {pendingInspections > 0 ? ` · ${pendingInspections} pending` : ''}.
          </span>
        </div>
      )}
      {pipelineError && (
        <div role="alert" className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-rose-300 bg-rose-50 p-3 text-sm font-semibold text-rose-950">
          <span>Vision pipeline error: automated inspection is paused while recovery runs.</span>
        </div>
      )}
    </>
  );
});

export function App() {
  const path = useDashboardPath();
  const showTelemetry = path !== '/audit';
  const { statsStore, crates, cratesLoaded, alerts, errors, live, streamError, receivedTick, reconnectCount, authRequired, refreshCrates, retry } = useSSE({ showTelemetry });
  const connectionSlice = useStatsSelector(statsStore, selectConnectionSlice, { enabled: showTelemetry });
  const { countingActive, connectionLabel } = deriveConnectionInfo(connectionSlice, live, streamError, receivedTick);

  const [authenticated, setAuthenticated] = useState(false);
  const [showAuthModal, setShowAuthModal] = useState(false);
  const [tokenInput, setTokenInput] = useState('');
  const [authError, setAuthError] = useState('');
  const [authPending, setAuthPending] = useState(false);

  useEffect(() => {
    if (authRequired) {
      setAuthenticated(false);
    }
  }, [authRequired]);

  useEffect(() => {
    const initialAuthGen = getAuthGeneration();
    void getAuthStatus()
      .then(async (res) => {
        if (getAuthGeneration() !== initialAuthGen) return;
        if (res.authenticated) {
          setAuthenticated(true);
          return;
        }
        const unlocked = await tryAutoLoginOperator();
        if (getAuthGeneration() === initialAuthGen && unlocked) {
          setAuthenticated(true);
        }
      })
      .catch(() => {});
    const onRequired = (e: Event) => {
      const detail = (e as CustomEvent<{ generation?: number }>).detail;
      if (detail?.generation !== undefined && detail.generation !== getAuthGeneration()) {
        return;
      }
      setAuthenticated(false);
      setShowAuthModal(true);
    };
    const onChanged = (e: Event) => {
      const detail = (e as CustomEvent<{ authenticated?: boolean }>).detail;
      if (typeof detail?.authenticated === 'boolean') {
        setAuthenticated(detail.authenticated);
        if (detail.authenticated) {
          setShowAuthModal(false);
        }
      }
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

  const handleLogout = useCallback(async () => {
    try {
      const res = await logoutOperator();
      const stillAuthed = Boolean(res?.authenticated);
      setAuthenticated(stillAuthed);
      if (stillAuthed) {
        toast.error('Server did not confirm logout. Operator session remains unlocked.');
      } else {
        toast.success('Operator session locked.');
      }
    } catch (error) {
      const message = error instanceof Error ? error.message : 'Unable to reach server.';
      toast.error(`Server logout failed (${message}). Operator session may still be active — retry.`);
    }
  }, []);

  const openAuthModal = useCallback(() => setShowAuthModal(true), []);

  const inspect = useCallback(async () => {
    const result = await mutate(postJson<{ crate: CrateRecord }>('/api/trigger_crate'), 'Inspecting crate…', (data) => `Crate ${data.crate.crate_id} inspected.`);
    if (result.ok) refreshCrates();
  }, [refreshCrates]);

  const resetShift = useCallback(async () => {
    const result = await mutate(postJson('/api/reset_shift'), 'Resetting shift…', 'Shift counters reset.');
    if (result.ok) retry();
  }, [retry]);

  const updateSettings = useCallback(async (settings: { confidence_threshold?: number; auto_log_enabled?: boolean; error_correction_enabled?: boolean; camera_index?: string | number }) => {
    const result = await mutate(postJson('/api/settings', settings), 'Saving settings…', 'Settings saved.');
    if (result.ok) retry();
    return result;
  }, [retry]);

  const handleTogglePrecision = useCallback(
    (enabled: boolean) => updateSettings({ error_correction_enabled: enabled }),
    [updateSettings],
  );

  const handleViewAudit = useCallback(() => navigateTo('/audit'), []);

  const dataFailed = !authRequired && (
    (path === '/audit' && errors.crates)
    || (['/', '/quality', '/analytics', '/settings'].includes(path) && !live && errors.stats)
  );

  const alertItems: NotificationStackItem[] = useMemo(() => alerts.map((alert) => ({
    id: alertKey(alert),
    title: alert.message,
    description: alert.crate_id && alert.crate_id !== 'N/A' ? `Crate ${alert.crate_id}` : undefined,
    trailing: alert.timestamp,
  })), [alerts]);

  const authControls = useMemo(() => (authenticated ? (
    <Button variant="secondary" size="sm" onClick={() => void handleLogout()} aria-label="Lock operator session">
      <LogOut aria-hidden="true" className="size-4" />
      <span className="hidden sm:inline">Lock</span>
    </Button>
  ) : (
    <Button variant="secondary" size="sm" onClick={openAuthModal} aria-label="Unlock operator controls">
      <KeyRound aria-hidden="true" className="size-4" />
      <span className="hidden sm:inline">Unlock</span>
    </Button>
  )), [authenticated, handleLogout, openAuthModal]);

  return (
    <Navbar path={path} live={live} degraded={!countingActive} connectionLabel={connectionLabel} authControls={authControls}>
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
      {authRequired && !authenticated ? (
        <section aria-labelledby="dashboard-locked-title" className="console-panel mx-auto my-8 max-w-lg space-y-4 p-6 text-center">
          <div className="mx-auto grid size-12 place-items-center rounded-full bg-blue-50 text-blue-700">
            <KeyRound aria-hidden="true" className="size-6" />
          </div>
          <h2 id="dashboard-locked-title" className="text-lg font-bold text-slate-900">Dashboard Locked</h2>
          <p className="text-sm text-slate-600">
            Operator authentication is required to stream live production telemetry, camera feeds, and shift logs.
          </p>
          <Button variant="primary" size="sm" onClick={openAuthModal}>Unlock</Button>
        </section>
      ) : (
        <>
          <HealthBanners statsStore={statsStore} showTelemetry={showTelemetry} />
          <Suspense fallback={<p role="status" className="rounded-xl border border-slate-200 bg-white p-5">Loading view…</p>}>
            {path === '/' && <>
              <LiveOperations
                statsStore={statsStore}
                live={live}
                cameraReconnectKey={reconnectCount}
                cameraEnabled={!authRequired || authenticated}
                onTriggerInspection={inspect}
                onResetShift={resetShift}
                onTogglePrecision={handleTogglePrecision}
              />
              <section aria-labelledby="shift-summary">
                <h2 id="shift-summary" className="mb-3 text-lg font-bold">{live ? 'Shift summary' : 'Last reported shift summary'}</h2>
                <KpiStrip statsStore={statsStore} />
              </section>
            </>}
            {path === '/quality' && <QualityControl statsStore={statsStore} crates={crates} live={live} recordsState={errors.crates ? 'unavailable' : cratesLoaded ? 'loaded' : 'loading'} />}
            {path === '/audit' && <AuditLog crates={crates} loaded={cratesLoaded} unavailable={Boolean(errors.crates)} />}
            {path === '/analytics' && <AnalyticsView statsStore={statsStore} live={live} />}
            {path === '/settings' && <SettingsView statsStore={statsStore} live={live} onUpdateSettings={updateSettings} />}
          </Suspense>
          <div className="fixed bottom-4 right-4 z-40 w-[min(22rem,calc(100vw-2rem))]">
            <Suspense fallback={null}>
              <NotificationStack
                items={alertItems}
                maxVisible={3}
                collapsedLabel="Recent alerts"
                expandedLabel="View audit log"
                emptyLabel={errors.alerts ? 'Alerts unavailable' : 'All caught up'}
                onViewAll={handleViewAudit}
                className="shadow-lg"
              />
            </Suspense>
          </div>
        </>
      )}
      <LazyToaster position="bottom-center" />
    </Navbar>
  );
}
