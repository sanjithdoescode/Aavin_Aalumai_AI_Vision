import { memo, useEffect, useState, type FormEvent } from 'react';
import {
  AlertOctagon, AlertTriangle, Camera, CameraOff, CheckCircle2, Droplets,
  Gauge, KeyRound, LogOut, Maximize, Minimize, Package, ScanLine, Wifi, WifiOff,
} from 'lucide-react';
import logo from '../assets/aavin_aalumai_logo.jpg';
import { AnimatedCounter } from '@/components/ui/animated-counter';
import { getAuthGeneration, getAuthStatus, loginOperator, logoutOperator, tryAutoLoginOperator } from '../lib/api';
import {
  deriveConnectionInfo,
  isFrameAgeStale,
  isJournalPaused,
  selectConnectionSlice,
  useSSE,
  useStatsSelector,
  type StatsStore,
} from '../hooks/useSSE';
import { useCameraFeed } from '../hooks/useCameraFeed';
import { useKioskAutoReload } from '../hooks/useKioskAutoReload';
import type { ProductionStats } from '../types';

const verdictStyles = {
  normal: { icon: ScanLine, classes: 'border-sky-200 bg-sky-50 text-sky-950' },
  pass: { icon: CheckCircle2, classes: 'border-emerald-300 bg-emerald-50 text-emerald-950' },
  warn: { icon: AlertTriangle, classes: 'border-amber-300 bg-amber-50 text-amber-950' },
  defect: { icon: AlertOctagon, classes: 'border-rose-300 bg-rose-50 text-rose-950' },
};

function selectKioskBelt(stats: ProductionStats | null) {
  const frame = stats?.current_frame;
  const persistenceOk = stats?.persistence_ok ?? true;
  const journalPaused = isJournalPaused(stats);
  return {
    persistenceDegraded: !persistenceOk || journalPaused,
    pipeline_status: frame?.pipeline_status,
    decode_mode: frame?.decode_mode,
    is_stalled: frame?.is_stalled,
    frameAgeStale: isFrameAgeStale(frame),
    conveyor_state: frame?.conveyor_state,
  };
}

function selectKioskInspection(stats: ProductionStats | null) {
  const frame = stats?.current_frame;
  const persistenceOk = stats?.persistence_ok ?? true;
  const journalPaused = isJournalPaused(stats);
  return {
    persistenceDegraded: !persistenceOk || journalPaused,
    strict_counting: stats?.strict_counting,
    effective_error_correction: stats?.effective_error_correction,
    error_correction_enabled: stats?.error_correction_enabled,
    pipeline_status: frame?.pipeline_status,
    is_stalled: frame?.is_stalled,
    frameAgeStale: isFrameAgeStale(frame),
    has_crate: frame?.has_crate,
    verdict: frame?.verdict,
    verdict_level: frame?.verdict_level,
    active_is_passed_locked: frame?.active_is_passed_locked,
    overlap_note: frame?.overlap_note,
    verified_packets: frame?.verified_packets,
    total_packets: frame?.total_packets,
    expected_packets: frame?.expected_packets,
    raw_optical_packets: frame?.raw_optical_packets,
    dominant_name: frame?.dominant_name,
    total_liters: frame?.total_liters,
  };
}

function selectKioskShiftTotals(stats: ProductionStats | null) {
  if (!stats) return null;
  return {
    total_crates: stats.total_crates,
    passed_crates: stats.passed_crates,
    defect_crates: stats.defect_crates,
    pass_rate_pct: stats.pass_rate_pct,
  };
}

const telemetryTenthsFormat = new Intl.NumberFormat('en-IN', {
  minimumFractionDigits: 1,
  maximumFractionDigits: 1,
});

function roundTenth(value: number | undefined): number | undefined {
  return typeof value === 'number' && Number.isFinite(value)
    ? Math.round(value * 10) / 10
    : value;
}

function selectKioskFooter(stats: ProductionStats | null) {
  const frame = stats?.current_frame;
  return {
    decode_mode: frame?.decode_mode,
    inference_fps: roundTenth(frame?.inference_fps ?? frame?.fps),
    latency_ms: roundTenth(frame?.latency_ms),
  };
}

const KioskConnectionBadge = memo(function KioskConnectionBadge({
  statsStore,
  live,
  streamError,
  receivedTick,
}: {
  statsStore: StatsStore;
  live: boolean;
  streamError: boolean;
  receivedTick: boolean;
}) {
  const slice = useStatsSelector(statsStore, selectConnectionSlice);
  const { countingActive, connectionLabel } = deriveConnectionInfo(slice, live, streamError, receivedTick);
  const ConnectionIcon = live ? Wifi : WifiOff;

  return (
    <span role="status" className={`inline-flex items-center gap-2 rounded-full border px-3 py-1.5 text-sm font-bold sm:text-base ${countingActive ? 'border-emerald-200 bg-emerald-50 text-emerald-800' : 'border-amber-200 bg-amber-50 text-amber-900'}`}>
      <ConnectionIcon aria-hidden="true" className="size-4" />
      {connectionLabel}
    </span>
  );
});

const KioskBeltBadge = memo(function KioskBeltBadge({
  statsStore,
  live,
  cameraUnavailable,
}: {
  statsStore: StatsStore;
  live: boolean;
  cameraUnavailable: boolean;
}) {
  const belt = useStatsSelector(statsStore, selectKioskBelt, { enabled: live });
  const persistenceDegraded = Boolean(live && belt.persistenceDegraded);
  const cameraError = belt.pipeline_status === 'ERROR';
  const cameraPaused = belt.pipeline_status === 'STALE' || belt.is_stalled || belt.frameAgeStale;
  const cameraStandby = belt.pipeline_status === 'STANDBY';
  const cameraStarting = belt.pipeline_status === 'INIT';
  const conveyorState = persistenceDegraded || cameraError || cameraUnavailable || cameraPaused || cameraStandby || cameraStarting
    ? undefined
    : belt.conveyor_state;

  return (
    <span className={`rounded-full border px-3 py-1 text-sm font-bold ${conveyorState === 'MOVING' ? 'border-emerald-200 bg-emerald-50 text-emerald-800' : 'border-slate-200 bg-slate-50 text-slate-700'}`}>
      {(belt.decode_mode === 'SIM' || belt.pipeline_status === 'SIM') ? 'Simulation · ' : belt.pipeline_status === 'REPLAY' ? 'Replay · ' : ''}{conveyorState ? `Belt ${conveyorState.toLowerCase()}` : 'Belt status unavailable'}
    </span>
  );
});

const KioskInspectionPanel = memo(function KioskInspectionPanel({
  statsStore,
  live,
  cameraUnavailable,
}: {
  statsStore: StatsStore;
  live: boolean;
  cameraUnavailable: boolean;
}) {
  const data = useStatsSelector(statsStore, selectKioskInspection);
  const persistenceDegraded = Boolean(live && data.persistenceDegraded);
  const pipelineStatus = live ? data.pipeline_status : undefined;
  const isStalled = live ? data.is_stalled : undefined;
  const frameAgeStale = live ? data.frameAgeStale : false;
  const cameraError = pipelineStatus === 'ERROR';
  const cameraPaused = pipelineStatus === 'STALE' || isStalled || frameAgeStale;
  const cameraStandby = pipelineStatus === 'STANDBY';
  const cameraStarting = pipelineStatus === 'INIT';
  const hasCrate = Boolean(
    live && data.has_crate && !persistenceDegraded && !cameraError && !cameraUnavailable && !cameraPaused && !cameraStandby && !cameraStarting,
  );
  const verdictLevel = !live || cameraUnavailable || cameraPaused || cameraStandby || persistenceDegraded
    ? 'warn'
    : cameraError
      ? 'defect'
      : hasCrate ? data.verdict_level ?? 'normal' : 'normal';
  const verdictStyle = verdictStyles[verdictLevel];
  const VerdictIcon = verdictStyle.icon;

  let verdict = 'Awaiting crate';
  if (!live) verdict = 'Waiting for live data';
  else if (persistenceDegraded) verdict = 'Persistence degraded';
  else if (cameraError) verdict = 'Vision pipeline error';
  else if (cameraUnavailable) verdict = 'Camera feed unavailable';
  else if (cameraPaused) verdict = 'Camera feed paused';
  else if (cameraStandby) verdict = 'Camera standby';
  else if (cameraStarting) verdict = 'Starting camera';
  else if (hasCrate) verdict = data.verdict || 'Inspecting crate';

  return (
    <section aria-labelledby="inspection-title" className="grid min-w-0 gap-4 lg:grid-rows-[1fr_auto] lg:gap-5">
      <div className={`flex min-w-0 flex-col justify-center rounded-xl border p-5 shadow-xs sm:p-6 xl:p-8 ${verdictStyle.classes}`}>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 id="inspection-title" className="flex items-center gap-2 text-sm font-bold tracking-wide uppercase xl:text-lg">
            <VerdictIcon aria-hidden="true" className="size-6 xl:size-8" />
            Crate inspection
          </h2>
          <div className="flex flex-wrap items-center gap-2">
            {hasCrate && data.active_is_passed_locked && (
              <span className="rounded-full bg-emerald-700 px-3 py-0.5 text-xs font-bold tracking-wide text-white uppercase xl:text-sm">Pass Locked</span>
            )}
            <span className="rounded-full border border-current/20 bg-white/75 px-3 py-0.5 text-xs font-bold tracking-wide uppercase xl:text-sm">
              {data.strict_counting
                ? 'Strict Pure Vision'
                : (data.effective_error_correction === false || data.error_correction_enabled === false)
                  ? 'Pure Vision'
                  : '±1 Precision'}
            </span>
          </div>
        </div>
        <p role="status" className="mt-3 text-[clamp(1.75rem,3vw,4.5rem)] leading-[1.08] font-black tracking-tight wrap-break-word">{verdict}</p>
        {hasCrate && data.overlap_note && (
          <p className="mt-3 text-base leading-snug font-medium wrap-break-word xl:text-xl">{data.overlap_note}</p>
        )}
      </div>

      <dl className="grid grid-cols-2 gap-3 sm:gap-4">
        <div className="min-w-0 rounded-xl border border-sky-100 bg-white p-3 shadow-xs sm:p-5">
          <dt className="flex items-start gap-2 text-sm font-semibold text-slate-700 xl:text-lg">
            <Package aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-sky-700 xl:size-5" />
            Milk pouches
          </dt>
          <dd className="mt-2 font-mono text-[clamp(1.75rem,3.2vw,4rem)] leading-none font-bold tracking-tight">
            {hasCrate && (data.verified_packets ?? data.total_packets) != null
              ? <AnimatedCounter value={data.verified_packets ?? data.total_packets ?? 0} grouping="indian" />
              : '—'}
            {hasCrate && data.expected_packets != null && (
              <span className="ml-1 inline-block text-[clamp(0.9rem,1.5vw,1.75rem)] font-medium text-slate-600">
                / <AnimatedCounter value={data.expected_packets} grouping="indian" />
              </span>
            )}
          </dd>
          {hasCrate && data.raw_optical_packets !== data.verified_packets && (
            <dd className="mt-1 text-sm font-semibold text-blue-800 xl:text-base">Optical count: {data.raw_optical_packets}</dd>
          )}
          {hasCrate && data.dominant_name && <dd className="mt-2 text-sm font-medium wrap-break-word text-slate-600 xl:text-base">{data.dominant_name}</dd>}
        </div>
        <div className="min-w-0 rounded-xl border border-sky-100 bg-white p-3 shadow-xs sm:p-5">
          <dt className="flex items-start gap-2 text-sm font-semibold text-slate-700 xl:text-lg">
            <Droplets aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-sky-700 xl:size-5" />
            Crate volume
          </dt>
          <dd className="mt-2 font-mono text-[clamp(1.75rem,3.2vw,4rem)] leading-none font-bold tracking-tight text-sky-800">
            {hasCrate && data.total_liters != null
              ? <AnimatedCounter value={data.total_liters} decimals={1} grouping="indian" />
              : '—'}
            <span className="ml-1 text-[clamp(0.9rem,1.5vw,1.75rem)] font-medium text-slate-600">L</span>
          </dd>
          <dd className="mt-2 text-sm font-medium text-slate-600 xl:text-base">12.0 L target</dd>
        </div>
      </dl>
    </section>
  );
});

export const KioskShiftTotals = memo(function KioskShiftTotals({
  statsStore,
  live,
}: {
  statsStore: StatsStore;
  live: boolean;
}) {
  const stats = useStatsSelector(statsStore, selectKioskShiftTotals);
  const shiftMetrics = [
    { label: 'Shift crates', value: stats ? <AnimatedCounter value={stats.total_crates} grouping="indian" /> : '—', icon: Package, color: 'bg-sky-50 text-sky-700' },
    { label: 'Passed', value: stats ? <AnimatedCounter value={stats.passed_crates} grouping="indian" /> : '—', icon: CheckCircle2, color: 'bg-emerald-50 text-emerald-700' },
    { label: 'Defects', value: stats ? <AnimatedCounter value={stats.defect_crates} grouping="indian" /> : '—', icon: AlertOctagon, color: 'bg-rose-50 text-rose-700' },
    { label: 'Pass rate', value: stats?.total_crates ? <AnimatedCounter value={stats.pass_rate_pct} decimals={1} grouping="indian" suffix="%" /> : '—', icon: Gauge, color: 'bg-sky-50 text-sky-700' },
  ];

  return (
    <section className="min-w-0">
      {!live && stats && <p className="mb-2 text-sm font-semibold text-slate-700">Last reported shift totals</p>}
      <dl aria-label={live ? 'Shift totals' : 'Last reported shift totals'} className="grid grid-cols-2 gap-3 lg:grid-cols-4 lg:gap-5">
        {shiftMetrics.map(({ label, value, icon: Icon, color }) => (
          <div key={label} className="relative min-w-0 rounded-xl border border-sky-100 bg-white py-3 pr-3 pl-13 shadow-xs sm:pr-5 sm:pl-20 xl:pl-23">
            <dt className="text-sm font-semibold text-slate-600 xl:text-lg">
              <span className={`absolute top-1/2 left-3 grid size-8 -translate-y-1/2 place-items-center rounded-lg sm:left-5 sm:size-11 xl:size-14 ${color}`}>
                <Icon aria-hidden="true" className="size-4 sm:size-5 xl:size-6" />
              </span>
              {label}
            </dt>
            <dd className="font-mono text-lg leading-tight font-bold tracking-tight wrap-break-word sm:text-2xl xl:text-4xl">{value ?? '—'}</dd>
          </div>
        ))}
      </dl>
    </section>
  );
});

const KioskFooterMetrics = memo(function KioskFooterMetrics({
  statsStore,
  live,
}: {
  statsStore: StatsStore;
  live: boolean;
}) {
  const footer = useStatsSelector(statsStore, selectKioskFooter, { enabled: live });

  return (
    <dl className="flex flex-wrap gap-x-5 gap-y-1">
      <div className="flex gap-2"><dt>Decode</dt><dd className="font-mono font-semibold text-slate-900">{footer.decode_mode ?? '—'}</dd></div>
      <div className="flex gap-2"><dt>Inference</dt><dd className="font-mono font-semibold tabular-nums text-slate-900">{footer.inference_fps == null ? '—' : `${telemetryTenthsFormat.format(footer.inference_fps)} fps`}</dd></div>
      <div className="flex gap-2"><dt>Latency</dt><dd className="font-mono font-semibold tabular-nums text-slate-900">{footer.latency_ms == null ? '—' : `${telemetryTenthsFormat.format(footer.latency_ms)} ms`}</dd></div>
    </dl>
  );
});

function selectKioskCameraTelemetry(stats: ProductionStats | null) {
  const frame = stats?.current_frame;
  return {
    stalled: Boolean(frame?.is_stalled || frame?.pipeline_status === 'STALE' || isFrameAgeStale(frame)),
    pipelineStatus: frame?.pipeline_status,
  };
}

export function KioskApp({ reloadPage }: { reloadPage?: () => void } = {}) {
  const { statsStore, live, connected, streamError, receivedTick, reconnectCount, authRequired, retry } = useSSE({ monitor: true });
  const [authenticated, setAuthenticated] = useState(false);
  const [kioskPublicReads, setKioskPublicReads] = useState(true);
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
        if (typeof res?.kiosk_public_reads === 'boolean') {
          setKioskPublicReads(res.kiosk_public_reads);
        }
        if (res?.authenticated) {
          setAuthenticated(true);
          return;
        }
        const unlocked = await tryAutoLoginOperator();
        if (getAuthGeneration() === initialAuthGen && unlocked) {
          setAuthenticated(true);
          retry();
        }
      })
      .catch(() => {});
    const onAuthChanged = (e: Event) => {
      const detail = (e as CustomEvent<{ authenticated?: boolean }>).detail;
      if (typeof detail?.authenticated === 'boolean') {
        setAuthenticated(detail.authenticated);
      }
    };
    window.addEventListener('aavin-auth-changed', onAuthChanged);
    return () => window.removeEventListener('aavin-auth-changed', onAuthChanged);
  }, [retry]);

  const kioskLocked = (authRequired || !kioskPublicReads) && !authenticated;
  const cameraTelemetry = useStatsSelector(statsStore, selectKioskCameraTelemetry);
  const { unavailable: cameraRawUnavailable, stale: cameraStale, imageProps } = useCameraFeed(reconnectCount, {
    live,
    stalled: cameraTelemetry.stalled,
    pipelineStatus: cameraTelemetry.pipelineStatus,
    enabled: !kioskLocked,
  });
  const cameraUnavailable = cameraRawUnavailable || cameraStale;
  useKioskAutoReload({ live, connected, streamError, reconnectCount, reloadPage });
  const [fullscreen, setFullscreen] = useState(false);

  async function submitKioskToken(event: FormEvent) {
    event.preventDefault();
    if (!tokenInput.trim() || authPending) return;
    setAuthPending(true);
    setAuthError('');
    try {
      await loginOperator(tokenInput.trim());
      setAuthenticated(true);
      setTokenInput('');
      retry();
    } catch (error) {
      setAuthError(error instanceof Error ? error.message : 'Authentication failed.');
    } finally {
      setAuthPending(false);
    }
  }

  async function handleKioskLogout() {
    try {
      const res = await logoutOperator();
      setAuthenticated(Boolean(res?.authenticated));
    } catch {
      // keep existing state if server unreachable
    }
  }

  useEffect(() => {
    const syncFullscreen = () => setFullscreen(Boolean(document.fullscreenElement));
    document.addEventListener('fullscreenchange', syncFullscreen);
    return () => document.removeEventListener('fullscreenchange', syncFullscreen);
  }, []);

  const toggleFullscreen = async () => {
    try {
      if (document.fullscreenElement) {
        await document.exitFullscreen();
      } else {
        await document.documentElement.requestFullscreen();
      }
    } catch (error) {
      console.warn('Unable to change kiosk fullscreen mode', error);
    }
  };

  return (
    <div className="flex min-h-dvh flex-col bg-slate-50 text-slate-900">
      <header className="border-b border-sky-100 bg-white">
        <div className="mx-auto flex max-w-[120rem] flex-wrap items-center justify-between gap-3 px-4 py-3 sm:px-6 lg:px-8 lg:py-4">
          <div className="flex min-w-0 items-center gap-3 sm:gap-4">
            <img src={logo} alt="Aavin Aalumai" className="size-12 shrink-0 rounded-xl border border-sky-200 bg-white object-contain sm:size-14" />
            <div>
              <p className="text-sm font-bold text-blue-800 sm:text-base">Aavin Madurai</p>
              <h1 className="text-xl leading-tight font-bold tracking-tight sm:text-2xl xl:text-3xl">Overhead Conveyor Kiosk</h1>
            </div>
          </div>
          <div className="flex items-center gap-2 sm:gap-3">
            <KioskConnectionBadge statsStore={statsStore} live={live} streamError={streamError} receivedTick={receivedTick} />
            {!kioskPublicReads && authenticated && (
              <button
                type="button"
                onClick={() => void handleKioskLogout()}
                className="inline-flex h-10 select-none items-center justify-center gap-2 rounded-lg border border-slate-200 bg-white px-3 text-sm font-semibold text-slate-700 hover:bg-slate-50 sm:text-base"
              >
                <LogOut aria-hidden="true" className="size-4" />
                Lock
              </button>
            )}
            {document.fullscreenEnabled && (
              <button
                type="button"
                onClick={toggleFullscreen}
                className="inline-flex h-10 select-none items-center justify-center gap-2 rounded-lg border border-sky-200 bg-sky-50 px-3 text-sm font-semibold text-sky-900 transition-[color,background-color,border-color,transform] hover:bg-sky-100 active:scale-[0.97] disabled:pointer-events-none disabled:opacity-50 sm:text-base"
              >
                {fullscreen ? <Minimize aria-hidden="true" className="size-4" /> : <Maximize aria-hidden="true" className="size-4" />}
                {fullscreen ? 'Exit fullscreen' : 'Fullscreen'}
              </button>
            )}
          </div>
        </div>
      </header>

      <main className="mx-auto grid w-full max-w-[120rem] flex-1 grid-rows-[1fr_auto] gap-4 px-4 py-4 sm:px-6 lg:gap-5 lg:px-8 lg:py-5 lg:[@media(max-height:680px)]:gap-3 lg:[@media(max-height:680px)]:py-3">
        {kioskLocked ? (
          <section aria-labelledby="kiosk-auth-title" className="flex items-center justify-center py-8">
            <form onSubmit={submitKioskToken} className="w-full max-w-md space-y-4 rounded-xl border border-sky-200 bg-white p-6 shadow-sm">
              <div className="flex items-center gap-2 text-blue-800">
                <KeyRound aria-hidden="true" className="size-5" />
                <h2 id="kiosk-auth-title" className="text-lg font-bold text-slate-900">Kiosk Operator Sign-In</h2>
              </div>
              <p className="text-sm text-slate-600">
                Telemetry and live conveyor video are protected on non-loopback interfaces. Enter the operator token to unlock this kiosk display.
              </p>
              <div>
                <label htmlFor="kiosk-token-input" className="mb-1 block text-sm font-medium text-slate-700">Operator Token</label>
                <input
                  id="kiosk-token-input"
                  type="password"
                  autoComplete="current-password"
                  value={tokenInput}
                  onChange={(e) => setTokenInput(e.target.value)}
                  className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm focus:border-blue-600 focus:outline-none"
                  placeholder="Paste operator token"
                />
              </div>
              {authError && <p role="alert" className="text-sm font-medium text-rose-700">{authError}</p>}
              <button
                type="submit"
                disabled={authPending || !tokenInput.trim()}
                className="inline-flex h-10 w-full items-center justify-center rounded-lg bg-blue-700 px-4 text-sm font-semibold text-white hover:bg-blue-800 disabled:opacity-55"
              >
                {authPending ? 'Verifying…' : 'Unlock Kiosk'}
              </button>
            </form>
          </section>
        ) : (
        <>
        <div className="grid gap-4 lg:grid-cols-[minmax(0,3fr)_minmax(0,2fr)] lg:gap-5">
          <section aria-labelledby="camera-title" className="flex min-w-0 flex-col overflow-hidden rounded-xl border border-sky-100 bg-white shadow-xs">
            <div className="flex flex-wrap items-center justify-between gap-2 px-4 py-3 sm:px-5">
              <h2 id="camera-title" className="flex items-center gap-2 text-base font-bold sm:text-lg xl:text-xl">
                <Camera aria-hidden="true" className="size-5 text-sky-700" />
                Conveyor camera
              </h2>
              <KioskBeltBadge statsStore={statsStore} live={live} cameraUnavailable={cameraUnavailable} />
            </div>
            <div className="relative aspect-video min-w-0 flex-1 bg-slate-950 lg:aspect-auto lg:min-h-[clamp(12rem,35dvh,20rem)]">
              <img
                {...imageProps}
                alt="Overhead view of the conveyor inspection line"
                className={`absolute inset-0 h-full w-full object-contain ${cameraUnavailable ? 'invisible' : ''}`}
              />
              {cameraUnavailable && (
                <div role="status" className="absolute inset-0 flex flex-col items-center justify-center gap-3 px-4 text-center text-white">
                  <CameraOff aria-hidden="true" className="size-8 text-sky-300 sm:size-10" />
                  <p className="text-lg font-semibold sm:text-xl">Reconnecting to camera</p>
                </div>
              )}
            </div>
          </section>

          <KioskInspectionPanel statsStore={statsStore} live={live} cameraUnavailable={cameraUnavailable} />
        </div>

        <KioskShiftTotals statsStore={statsStore} live={live} />
        </>
        )}
      </main>

      <footer className="border-t border-sky-100 bg-white">
        <div className="mx-auto flex max-w-[120rem] flex-wrap items-center justify-between gap-x-6 gap-y-2 px-4 py-3 text-sm text-slate-600 sm:px-6 lg:px-8">
          <KioskFooterMetrics statsStore={statsStore} live={live} />
          <p>Aavin Madurai · Aavin Aalumai</p>
        </div>
      </footer>
    </div>
  );
}
