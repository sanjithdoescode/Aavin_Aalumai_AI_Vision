import '../styles/kiosk.css';
import { OperatorForm } from '@/components/ui/OperatorForm';
import { memo, useEffect, useState, type FormEvent } from 'react';
import {
  Activity, AlertOctagon, AlertTriangle, Camera, CameraOff, CheckCircle2, Droplets,
  Gauge, LockKeyhole, Maximize, Minimize, Package, ScanLine, Wifi, WifiOff,
} from 'lucide-react';
import logo from '../assets/aavin-mark.jpg';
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
import { useKioskHeartbeat } from '../hooks/useKioskHeartbeat';
import type { ProductionStats } from '../types';

const verdictIcons = { normal: ScanLine, pass: CheckCircle2, warn: AlertTriangle, defect: AlertOctagon };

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
    <span role="status" className="kiosk-connection" data-live={countingActive}>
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
    <span className="kiosk-belt">
      <Activity aria-hidden="true" size={18} />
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
  const VerdictIcon = verdictIcons[verdictLevel];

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
    <section aria-labelledby="inspection-title" className="kiosk-inspection console-panel">
      <div className="kiosk-heading">
        <h2 id="inspection-title"><ScanLine aria-hidden="true" size={20} />Crate inspection</h2>
        <span>
          {data.strict_counting
            ? 'Strict Pure Vision'
            : (data.effective_error_correction === false || data.error_correction_enabled === false)
              ? 'Pure Vision'
              : '±1 Precision'}
        </span>
      </div>
      <div className="kiosk-verdict" data-level={verdictLevel}>
        <VerdictIcon aria-hidden="true" />
        <p role="status">{verdict.replace(' (', '\n(')}</p>
        {hasCrate && data.active_is_passed_locked && (
          <p className="pass-secured"><LockKeyhole size={17} aria-hidden="true" />Pass Locked</p>
        )}
        {hasCrate && data.overlap_note && (
          <p className="mt-3 text-base leading-snug font-medium wrap-break-word xl:text-xl">{data.overlap_note}</p>
        )}
      </div>

      <dl className="kiosk-readings">
        <div>
          <dt>
            <Package aria-hidden="true" size={18} />
            Milk pouches
          </dt>
          <dd className="kiosk-number">
            {hasCrate && (data.verified_packets ?? data.total_packets) != null
              ? <AnimatedCounter value={data.verified_packets ?? data.total_packets ?? 0} grouping="indian" />
              : '—'}
            {hasCrate && data.expected_packets != null && (
              <span className="kiosk-unit">
                / <AnimatedCounter value={data.expected_packets} grouping="indian" />
              </span>
            )}
          </dd>
          {hasCrate && data.raw_optical_packets != null && data.raw_optical_packets !== data.verified_packets && (
            <dd className="mt-1 text-sm font-semibold text-blue-800 xl:text-base">Optical count: {data.raw_optical_packets}</dd>
          )}
          {hasCrate && data.dominant_name && <dd className="mt-2 text-sm font-medium wrap-break-word text-slate-600 xl:text-base">{data.dominant_name}</dd>}
        </div>
        <div>
          <dt>
            <Droplets aria-hidden="true" size={18} />
            Crate volume
          </dt>
          <dd className="kiosk-number">
            {hasCrate && data.total_liters != null
              ? <AnimatedCounter value={data.total_liters} decimals={1} grouping="indian" />
              : '—'}
            <span className="kiosk-unit">L</span>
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
    { label: 'Shift crates', value: stats ? <AnimatedCounter value={stats.total_crates} grouping="indian" /> : '—', icon: Package },
    { label: 'Passed', value: stats ? <AnimatedCounter value={stats.passed_crates} grouping="indian" /> : '—', icon: CheckCircle2 },
    { label: 'Defects', value: stats ? <AnimatedCounter value={stats.defect_crates} grouping="indian" /> : '—', icon: AlertOctagon },
    { label: 'Pass rate', value: stats?.total_crates ? <AnimatedCounter value={stats.pass_rate_pct} decimals={1} grouping="indian" suffix="%" /> : '—', icon: Gauge },
  ];

  return (
    <section className="min-w-0">
      {!live && stats && <p className="mb-2 text-sm font-semibold text-slate-700">Last reported shift totals</p>}
      <dl aria-label={live ? 'Shift totals' : 'Last reported shift totals'} className="console-panel kiosk-shift">
        {shiftMetrics.map(({ label, value, icon: Icon }) => (
          <div key={label}>
            <dt><Icon aria-hidden="true" size={20} />{label}</dt>
            <dd>{value}</dd>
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
      <div className="flex gap-2"><dt>Decode</dt><dd className="font-mono">{footer.decode_mode ?? '—'}</dd></div>
      <div className="flex gap-2"><dt>Inference</dt><dd className="font-mono">{footer.inference_fps == null ? '—' : `${telemetryTenthsFormat.format(footer.inference_fps)} fps`}</dd></div>
      <div className="flex gap-2"><dt>Latency</dt><dd className="font-mono">{footer.latency_ms == null ? '—' : `${telemetryTenthsFormat.format(footer.latency_ms)} ms`}</dd></div>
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
  useKioskHeartbeat({
    live,
    cameraOk: !cameraUnavailable && !kioskLocked,
    kioskLocked,
    fullscreen,
  });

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
    <div className="kiosk">
      <header>
        <div>
          <div className="flex min-w-0 items-center gap-3 sm:gap-4">
            <img src={logo} width="56" height="56" alt="Aavin Aalumai" className="size-11 shrink-0 rounded-full bg-white object-contain sm:size-12" />
            <div>
              <p className="text-sm font-medium text-blue-200">Aavin Madurai</p>
              <h1 className="text-lg leading-tight font-semibold tracking-tight sm:text-2xl xl:text-[1.7rem]">Overhead Conveyor Kiosk</h1>
            </div>
          </div>
          <div className="flex flex-wrap items-center gap-2 sm:gap-3">
            <KioskConnectionBadge statsStore={statsStore} live={live} streamError={streamError} receivedTick={receivedTick} />
            {!kioskPublicReads && authenticated && (
              <button
                type="button"
                onClick={() => void handleKioskLogout()}
                className="control control-secondary"
              >
                <LockKeyhole aria-hidden="true" className="size-4" />
                Lock
              </button>
            )}
            {document.fullscreenEnabled && (
              <button
                type="button"
                onClick={toggleFullscreen}
                className="control control-secondary"
              >
                {fullscreen ? <Minimize aria-hidden="true" className="size-4" /> : <Maximize aria-hidden="true" className="size-4" />}
                {fullscreen ? 'Exit fullscreen' : 'Fullscreen'}
              </button>
            )}
          </div>
        </div>
      </header>

      <main>
        {kioskLocked ? (
          <section aria-labelledby="kiosk-auth-title" className="flex items-center justify-center py-8">
            <OperatorForm kiosk token={tokenInput} onToken={setTokenInput} error={authError}
              pending={authPending} onSubmit={submitKioskToken} />
          </section>
        ) : (
        <>
        <div className="kiosk-live">
          <section aria-labelledby="camera-title" className="kiosk-camera">
            <div className="kiosk-heading">
              <h2 id="camera-title">
                <Camera aria-hidden="true" size={20} />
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

      <footer>
        <div>
          <KioskFooterMetrics statsStore={statsStore} live={live} />
          <p>Aavin Madurai · Aavin Aalumai</p>
        </div>
      </footer>
    </div>
  );
}
