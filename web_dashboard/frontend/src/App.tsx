import { showDialog } from '@/components/ui/dialog';
import { OperatorForm } from '@/components/ui/OperatorForm';
import { EmptyState } from '@/components/ui/operations';
import { lazy, memo, Suspense, useCallback, useEffect, useMemo, useState, type FormEvent } from 'react';
import { AlertTriangle, KeyRound, LockKeyhole } from 'lucide-react';
import { Alerts, Navbar, useDashboardPath } from './components/Navbar';
import { RecentInspections } from './components/RecentInspections';
import { LiveOperations } from './views/LiveOperations';
import { Button } from '@/components/motion/button/base';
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
import type { CrateRecord } from './types';

const QualityControl = lazy(() => import('./views/QualityControl').then(mod => ({ default: mod.QualityControl })));
const AuditLog = lazy(() => import('./views/AuditLog').then(mod => ({ default: mod.AuditLog })));
const AnalyticsView = lazy(() => import('./views/AnalyticsView').then(mod => ({ default: mod.AnalyticsView })));
const SettingsView = lazy(() => import('./views/SettingsView').then(mod => ({ default: mod.SettingsView })));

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
        <div role="alert" className="notice is-defect">
          <AlertTriangle aria-hidden="true" size={21} />
          <span>
            Persistence degraded: automated crate logging is paused until storage/outbox health recovers
            {quarantinedOutboxCount > 0 ? ` · ${quarantinedOutboxCount} quarantined` : ''}
            {unresolvedExits > 0 ? ` · ${unresolvedExits} unresolved exits` : ''}
            {pendingInspections > 0 ? ` · ${pendingInspections} pending` : ''}.
          </span>
        </div>
      )}
      {pipelineError && (
        <div role="alert" className="notice is-defect">
          <AlertTriangle aria-hidden="true" size={21} />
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

  const dataFailed = !authRequired && (
    (path === '/audit' && errors.crates)
    || (['/', '/quality', '/analytics', '/settings'].includes(path) && !live && errors.stats)
  );

  const authControls = useMemo(() => (authenticated ? (
    <Button variant="secondary" size="sm" onClick={() => void handleLogout()} aria-label="Lock operator session">
      <LockKeyhole aria-hidden="true" className="size-4" />
      <span className="hidden sm:inline">Lock</span>
    </Button>
  ) : (
    <Button variant="secondary" size="sm" onClick={openAuthModal} aria-label="Unlock operator controls">
      <KeyRound aria-hidden="true" className="size-4" />
      <span className="hidden sm:inline">Unlock</span>
    </Button>
  )), [authenticated, handleLogout, openAuthModal]);

  return (
    <Navbar path={path} live={live} degraded={!countingActive} connectionLabel={connectionLabel} authControls={authControls}
      alerts={(!authRequired || authenticated) && <Alerts alerts={alerts} unavailable={Boolean(errors.alerts)} />}>
      {showAuthModal && (
        <dialog ref={showDialog} aria-labelledby="operator-auth-title" onCancel={() => setShowAuthModal(false)}
          className="dialog-card m-auto">
          <OperatorForm token={tokenInput} onToken={setTokenInput} error={authError} pending={authPending}
            onSubmit={submitOperatorToken} onCancel={() => setShowAuthModal(false)} />
        </dialog>
      )}
      {dataFailed && (
        <div role="status" className="notice is-warning">
          <AlertTriangle aria-hidden="true" size={21} />
          <span>Some dashboard data could not be refreshed.</span>
          <Button variant="secondary" size="sm" onClick={retry}>Retry</Button>
        </div>
      )}
      {authRequired && !authenticated ? (
        <section aria-labelledby="dashboard-locked-title" className="dialog-card dialog-body mx-auto my-8">
          <div className="dialog-icon grid place-items-center">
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
          <Suspense fallback={<EmptyState busy>Loading view…</EmptyState>}>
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
              <RecentInspections crates={crates} loaded={cratesLoaded} unavailable={Boolean(errors.crates)} />
            </>}
            {path === '/quality' && <QualityControl statsStore={statsStore} crates={crates} live={live} recordsState={errors.crates ? 'unavailable' : cratesLoaded ? 'loaded' : 'loading'} />}
            {path === '/audit' && <AuditLog crates={crates} loaded={cratesLoaded} unavailable={Boolean(errors.crates)} />}
            {path === '/analytics' && <AnalyticsView statsStore={statsStore} live={live} unavailable={Boolean(errors.stats)} />}
            {path === '/settings' && <SettingsView statsStore={statsStore} live={live} onUpdateSettings={updateSettings} />}
          </Suspense>
        </>
      )}
      <LazyToaster position="bottom-center" />
    </Navbar>
  );
}
