import { lazy, memo, Suspense, useCallback, useEffect, useRef, useState } from 'react';
import { AlertOctagon, AlertTriangle, Camera, CameraOff, CheckCircle2, Eye, Lock, PlayCircle, RotateCcw, ScanLine, Sparkles } from 'lucide-react';
import { Button } from '@/components/motion/button/base';
import { AnimatedCounter } from '@/components/ui/animated-counter';
import { useCameraFeed } from '../hooks/useCameraFeed';
import {
  isFrameAgeStale,
  isJournalPaused,
  selectHasStats,
  selectPrecisionSettings,
  useStatsSelector,
  type StatsStore,
} from '../hooks/useSSE';
import { milkVariantName } from '../lib/variants';
import type { ProductionStats } from '../types';

const verdictStyles = {
  pass: { icon: CheckCircle2, style: 'border-emerald-200 bg-emerald-50 text-emerald-950', label: 'Inspection passed' },
  warn: { icon: AlertTriangle, style: 'border-amber-200 bg-amber-50 text-amber-950', label: 'Inspection warning' },
  defect: { icon: AlertOctagon, style: 'border-rose-200 bg-rose-50 text-rose-950', label: 'Quality defect' },
  normal: { icon: ScanLine, style: 'border-slate-200 bg-white text-slate-900', label: 'Crate inspection' },
};

function getCameraStatus(
  cameraUnavailable: boolean,
  pipelineStatus: string | undefined,
  isStalled: boolean | undefined,
  frameAgeStale: boolean,
) {
  return cameraUnavailable ? 'Camera unavailable'
    : pipelineStatus === 'ERROR' ? 'Vision pipeline error'
    : pipelineStatus === 'STALE' || isStalled || frameAgeStale ? 'Camera feed paused'
    : pipelineStatus === 'STANDBY' ? 'Camera standby'
    : pipelineStatus === 'INIT' ? 'Starting camera' : null;
}

function selectBeltStatus(stats: ProductionStats | null) {
  const frame = stats?.current_frame;
  return {
    pipeline_status: frame?.pipeline_status,
    decode_mode: frame?.decode_mode,
    is_stalled: frame?.is_stalled,
    frameAgeStale: isFrameAgeStale(frame),
    conveyor_state: frame?.conveyor_state,
  };
}

function selectAutoLogStatus(stats: ProductionStats | null) {
  const frame = stats?.current_frame;
  return {
    hasStats: stats !== null,
    auto_log_enabled: stats?.auto_log_enabled,
    pipeline_status: frame?.pipeline_status,
    decode_mode: frame?.decode_mode,
    logging_eligible: frame?.logging_eligible,
  };
}

function selectInspectButtonState(stats: ProductionStats | null) {
  const frame = stats?.current_frame;
  const persistenceDegraded = Boolean(
    stats && (stats.persistence_ok === false || isJournalPaused(stats)),
  );
  return {
    persistenceDegraded,
    pipeline_status: frame?.pipeline_status,
    decode_mode: frame?.decode_mode,
    is_stalled: frame?.is_stalled,
    frameAgeStale: isFrameAgeStale(frame),
    logging_eligible: frame?.logging_eligible,
    has_crate: frame?.has_crate,
    inspection_ready: frame?.inspection_ready,
    active_is_logged: frame?.active_is_logged,
  };
}

function selectLiveVerdict(stats: ProductionStats | null) {
  const frame = stats?.current_frame;
  const strictCounting = stats?.strict_counting ?? false;
  const errorCorrection = stats?.effective_error_correction ?? ((stats?.error_correction_enabled ?? true) && !strictCounting);
  const persistenceDegraded = Boolean(
    stats && (stats.persistence_ok === false || isJournalPaused(stats)),
  );
  return {
    strictCounting,
    errorCorrection,
    persistenceDegraded,
    pipeline_status: frame?.pipeline_status,
    is_stalled: frame?.is_stalled,
    frameAgeStale: isFrameAgeStale(frame),
    has_crate: frame?.has_crate,
    verdict: frame?.verdict,
    verdict_level: frame?.verdict_level,
    verified_packets: frame?.verified_packets,
    total_packets: frame?.total_packets,
    raw_optical_packets: frame?.raw_optical_packets,
    expected_packets: frame?.expected_packets,
    total_liters: frame?.total_liters,
    dominant_name: frame?.dominant_name,
    overlap_note: frame?.overlap_note,
    breakdown: frame?.breakdown,
    active_is_passed_locked: frame?.active_is_passed_locked,
  };
}

const ConveyorBeltBadge = memo(function ConveyorBeltBadge({
  statsStore,
  live,
  cameraUnavailable,
}: {
  statsStore: StatsStore;
  live: boolean;
  cameraUnavailable: boolean;
}) {
  const belt = useStatsSelector(statsStore, selectBeltStatus, { enabled: live });
  const cameraStatus = getCameraStatus(cameraUnavailable, belt.pipeline_status, belt.is_stalled, belt.frameAgeStale);
  const isSimulation = belt.pipeline_status === 'SIM' || belt.decode_mode === 'SIM';
  const isReplay = belt.pipeline_status === 'REPLAY';

  return (
    <span className="rounded-md bg-slate-100 px-2.5 py-1 text-sm font-semibold text-slate-700">
      {isSimulation ? 'Simulation · ' : isReplay ? 'Replay · ' : ''}{!cameraStatus && belt.conveyor_state ? `Belt ${belt.conveyor_state.toLowerCase()}` : 'Belt status unavailable'}
    </span>
  );
});

const PrecisionModeToggle = memo(function PrecisionModeToggle({
  statsStore,
  onTogglePrecision,
}: {
  statsStore: StatsStore;
  onTogglePrecision?: (enabled: boolean) => Promise<unknown>;
}) {
  const [togglingPrecision, setTogglingPrecision] = useState(false);
  const { hasStats, strictCounting, errorCorrection } = useStatsSelector(statsStore, selectPrecisionSettings);

  async function setPrecisionMode(enabled: boolean) {
    if (!onTogglePrecision || togglingPrecision || strictCounting || enabled === errorCorrection) return;
    setTogglingPrecision(true);
    try { await onTogglePrecision(enabled); }
    finally { setTogglingPrecision(false); }
  }

  return (
    <div role="group" aria-label="Counting precision mode" className="inline-flex rounded-lg border border-slate-200 bg-slate-100 p-0.5 text-xs font-semibold">
      <button
        type="button"
        aria-pressed={!errorCorrection}
        disabled={!hasStats || togglingPrecision || !onTogglePrecision}
        onClick={() => void setPrecisionMode(false)}
        className={`inline-flex items-center gap-1.5 rounded-md px-2.5 py-1.5 transition ${!errorCorrection ? 'bg-white text-slate-900 shadow-xs' : 'text-slate-600 hover:text-slate-900'} disabled:opacity-60`}
      >
        <Eye aria-hidden="true" className="size-3.5" />Pure Vision
      </button>
      <button
        type="button"
        aria-pressed={errorCorrection}
        disabled={!hasStats || togglingPrecision || strictCounting || !onTogglePrecision}
        onClick={() => void setPrecisionMode(true)}
        title={strictCounting ? 'Locked off while strict counting policy is active' : undefined}
        className={`inline-flex items-center gap-1.5 rounded-md px-2.5 py-1.5 transition ${errorCorrection ? 'bg-blue-700 text-white shadow-xs' : 'text-slate-600 hover:text-slate-900'} disabled:opacity-60`}
      >
        <Sparkles aria-hidden="true" className="size-3.5" />±1 Precision
      </button>
    </div>
  );
});

const AutoLogStatusLabel = memo(function AutoLogStatusLabel({
  statsStore,
  live,
}: {
  statsStore: StatsStore;
  live: boolean;
}) {
  const info = useStatsSelector(statsStore, selectAutoLogStatus);
  const isSimulation = live && (info.pipeline_status === 'SIM' || info.decode_mode === 'SIM');
  const isReplay = live && info.pipeline_status === 'REPLAY';
  const nonProductionSource = (isSimulation || isReplay) && info.logging_eligible === false;

  return (
    <span className="text-xs font-medium text-slate-600">
      {nonProductionSource ? (isReplay ? 'Replay (read-only)' : 'Simulation (read-only)') : info.hasStats ? (info.auto_log_enabled ? 'Auto-log ON' : 'Auto-log OFF') : 'Settings unavailable'}
    </span>
  );
});

const InspectCrateButton = memo(function InspectCrateButton({
  statsStore,
  live,
  cameraUnavailable,
  onTriggerInspection,
}: {
  statsStore: StatsStore;
  live: boolean;
  cameraUnavailable: boolean;
  onTriggerInspection: () => Promise<void>;
}) {
  const [triggering, setTriggering] = useState(false);
  const state = useStatsSelector(statsStore, selectInspectButtonState, { enabled: live });
  const cameraStatus = getCameraStatus(cameraUnavailable, state.pipeline_status, state.is_stalled, state.frameAgeStale);
  const countingPaused = !live || Boolean(cameraStatus) || state.persistenceDegraded;
  const inspectionReady = !countingPaused && Boolean(state.has_crate) && Boolean(state.inspection_ready);
  const activeIsLogged = !countingPaused && Boolean(state.has_crate) && Boolean(state.active_is_logged);
  const isSimulation = state.pipeline_status === 'SIM' || state.decode_mode === 'SIM';
  const isReplay = state.pipeline_status === 'REPLAY';
  const nonProductionSource = (isSimulation || isReplay) && state.logging_eligible === false;

  async function inspect() {
    setTriggering(true);
    try { await onTriggerInspection(); }
    finally { setTriggering(false); }
  }

  return (
    <Button variant="primary" size="md" onClick={inspect} disabled={triggering || countingPaused || nonProductionSource || !inspectionReady || activeIsLogged}>
      <PlayCircle aria-hidden="true" className="size-4" />{triggering ? 'Inspecting…' : activeIsLogged ? 'Already logged' : nonProductionSource ? (isReplay ? 'Replay mode' : 'Sim mode') : 'Inspect crate'}
    </Button>
  );
});

const LiveVerdictPanel = memo(function LiveVerdictPanel({
  statsStore,
  live,
  cameraUnavailable,
}: {
  statsStore: StatsStore;
  live: boolean;
  cameraUnavailable: boolean;
}) {
  const data = useStatsSelector(statsStore, selectLiveVerdict);
  const precisionLabel = data.strictCounting ? 'Strict Pure Vision' : data.errorCorrection ? '±1 Precision' : 'Pure Vision';
  const pipelineStatus = live ? data.pipeline_status : undefined;
  const isStalled = live ? data.is_stalled : undefined;
  const frameAgeStale = live ? data.frameAgeStale : false;
  const cameraStatus = getCameraStatus(cameraUnavailable, pipelineStatus, isStalled, frameAgeStale);
  const countingPaused = !live || Boolean(cameraStatus) || data.persistenceDegraded;
  const hasInspection = !countingPaused && Boolean(data.has_crate);
  const verdict = verdictStyles[
    (hasInspection ? data.verdict_level : undefined) ?? (
      pipelineStatus === 'ERROR' ? 'defect' : (cameraStatus || data.persistenceDegraded || !live ? 'warn' : 'normal')
    )
  ] ?? verdictStyles.normal;
  const verdictText = !live
    ? 'Waiting for live data'
    : cameraStatus ?? (data.persistenceDegraded ? 'Persistence degraded — logging paused' : (hasInspection ? data.verdict : undefined) ?? 'Awaiting crate');

  return (
    <section aria-labelledby="live-verdict" className={`console-panel min-w-0 p-5 sm:p-6 ${verdict.style}`}>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 id="live-verdict" className="flex items-center gap-2 text-sm font-bold">
          <verdict.icon aria-hidden="true" className="size-5 shrink-0" />{hasInspection ? verdict.label : 'Crate inspection'}
        </h2>
        <div className="flex flex-wrap items-center gap-1.5">
          {hasInspection && data.active_is_passed_locked && (
            <span className="inline-flex items-center gap-1 rounded-full bg-emerald-700 px-2.5 py-0.5 text-xs font-bold text-white">
              <Lock aria-hidden="true" className="size-3" />Pass Locked
            </span>
          )}
          <span className={`rounded-full border px-2 py-0.5 text-xs font-semibold ${data.errorCorrection ? 'border-blue-300 bg-blue-100/80 text-blue-900' : 'border-slate-300 bg-white/80 text-slate-700'}`}>
            {precisionLabel}
          </span>
        </div>
      </div>
      <p role="status" className="mt-3 wrap-break-word text-2xl font-bold leading-tight tracking-tight xl:text-3xl">{verdictText}</p>
      <dl className="mt-5 grid grid-cols-2 gap-3">
        <div className="min-w-0 rounded-lg border border-current/15 bg-white/70 p-3">
          <dt className="text-sm font-semibold">{data.errorCorrection ? 'Verified pouches' : 'Optical pouches'}</dt>
          <dd className="mt-1 text-2xl font-bold">
            {hasInspection && (data.verified_packets ?? data.total_packets) != null
              ? <AnimatedCounter value={(data.verified_packets ?? data.total_packets)!} grouping="indian" />
              : '—'}
            {hasInspection && data.expected_packets != null && (
              <span className="text-sm font-medium">
                {' '}/ <AnimatedCounter value={data.expected_packets} grouping="indian" />
              </span>
            )}
          </dd>
          {hasInspection && data.raw_optical_packets !== data.verified_packets && (
            <dd className="mt-1 text-xs font-semibold opacity-80">
              Pure Vision: {data.raw_optical_packets} pkts
            </dd>
          )}
        </div>
        <div className="min-w-0 rounded-lg border border-current/15 bg-white/70 p-3">
          <dt className="text-sm font-semibold">Crate volume</dt>
          <dd className="mt-1 text-2xl font-bold">
            {hasInspection && data.total_liters != null ? <AnimatedCounter value={data.total_liters} decimals={1} grouping="indian" /> : '—'}{' '}
            <span className="text-sm font-medium">L</span>
          </dd>
          <dd className="text-sm">12.0 L target</dd>
        </div>
      </dl>
      {hasInspection && <>
        <p className="mt-4 text-sm font-bold">{data.dominant_name}</p>
        {data.overlap_note && <p className="mt-1 text-sm">{data.overlap_note}</p>}
        {!!Object.keys(data.breakdown ?? {}).length && (
          <dl aria-label="Detected pouch breakdown" className="mt-3 divide-y divide-current/15 border-t border-current/15 text-sm">
            {Object.entries(data.breakdown ?? {}).map(([sku, total]) => (
              <div key={sku} className="flex justify-between gap-3 py-1.5"><dt>{milkVariantName(sku)}</dt><dd className="font-semibold"><AnimatedCounter value={total} grouping="indian" /></dd></div>
            ))}
          </dl>
        )}
      </>}
    </section>
  );
});

const LazyDashboardConfirmDialog = lazy(() =>
  import('@/components/block/dashboard-confirm-dialog').then((mod) => ({
    default: mod.DashboardConfirmDialog,
  })),
);

function DialogReadySignal({ onReady }: { onReady: () => void }) {
  useEffect(() => {
    onReady();
  }, [onReady]);
  return null;
}

const ShiftResetControls = memo(function ShiftResetControls({
  statsStore,
  onResetShift,
}: {
  statsStore: StatsStore;
  onResetShift: () => Promise<void>;
}) {
  const hasStats = useStatsSelector(statsStore, selectHasStats);
  const [resetting, setResetting] = useState(false);
  const [confirmReset, setConfirmReset] = useState(false);
  const [dialogMounted, setDialogMounted] = useState(false);
  const [dialogLoading, setDialogLoading] = useState(false);
  const resetButton = useRef<HTMLButtonElement>(null);

  const handleDialogReady = useCallback(() => {
    setDialogLoading(false);
  }, []);

  function openConfirmReset() {
    if (resetting || !hasStats || confirmReset || dialogLoading) return;
    if (!dialogMounted) {
      setDialogMounted(true);
      setDialogLoading(true);
    }
    setConfirmReset(true);
  }

  async function resetShift() {
    setResetting(true);
    try { await onResetShift(); }
    finally { setResetting(false); }
  }

  return (
    <>
      <div className="flex flex-wrap items-center justify-end gap-3">
        <Button
          ref={resetButton}
          variant="secondary"
          size="md"
          onClick={openConfirmReset}
          disabled={resetting || !hasStats || dialogLoading}
          aria-busy={dialogLoading || undefined}
        >
          <RotateCcw aria-hidden="true" className="size-4" />{resetting ? 'Resetting…' : 'Reset shift counters'}
        </Button>
      </div>
      {dialogMounted && (
        <Suspense fallback={null}>
          <LazyDashboardConfirmDialog
            open={confirmReset}
            onOpenChange={setConfirmReset}
            onCloseAutoFocus={(event) => {
              event.preventDefault();
              if (resetButton.current?.disabled) document.getElementById('dashboard-content')?.focus();
              else resetButton.current?.focus();
            }}
            tone="danger"
            title="Reset shift counters?"
            description="This starts a new shift and clears the current production counters. Export the current shift audit first if you need a copy."
            confirmLabel="Reset shift"
            onConfirm={resetShift}
          />
          <DialogReadySignal onReady={handleDialogReady} />
        </Suspense>
      )}
    </>
  );
});

function selectLiveCameraTelemetry(stats: ProductionStats | null) {
  const frame = stats?.current_frame;
  return {
    stalled: Boolean(frame?.is_stalled || frame?.pipeline_status === 'STALE' || isFrameAgeStale(frame)),
    pipelineStatus: frame?.pipeline_status,
  };
}

export const LiveOperations = memo(function LiveOperations({ statsStore, live, cameraReconnectKey = 0, cameraEnabled = true, onTriggerInspection, onResetShift, onTogglePrecision }: {
  statsStore: StatsStore;
  live: boolean;
  cameraReconnectKey?: number;
  cameraEnabled?: boolean;
  onTriggerInspection: () => Promise<void>;
  onResetShift: () => Promise<void>;
  onTogglePrecision?: (enabled: boolean) => Promise<unknown>;
}) {
  const cameraTelemetry = useStatsSelector(statsStore, selectLiveCameraTelemetry);
  const cameraRaw = useCameraFeed(cameraReconnectKey, {
    live,
    stalled: cameraTelemetry.stalled,
    pipelineStatus: cameraTelemetry.pipelineStatus,
    enabled: cameraEnabled,
  });
  const camera = {
    ...cameraRaw,
    unavailable: cameraRaw.unavailable || cameraRaw.stale,
  };

  return (
    <div className="space-y-4">
      <div className="grid gap-4 lg:grid-cols-[minmax(0,3fr)_minmax(0,2fr)]">
        <section aria-labelledby="live-camera" className="console-panel flex min-w-0 flex-col overflow-hidden">
          <header className="flex flex-wrap items-center justify-between gap-2 px-4 py-3 sm:px-5">
            <h2 id="live-camera" className="flex items-center gap-2 text-base font-bold">
              <Camera aria-hidden="true" className="size-5 text-blue-700" />Conveyor camera
            </h2>
            <ConveyorBeltBadge statsStore={statsStore} live={live} cameraUnavailable={camera.unavailable} />
          </header>
          <div className="relative aspect-video min-h-52 flex-1 bg-slate-950 lg:max-h-[60dvh]">
            <img {...camera.imageProps} alt="Live view of the conveyor inspection zone" className={`absolute inset-0 h-full w-full object-contain ${camera.unavailable ? 'invisible' : ''}`} />
            {camera.unavailable && (
              <div role="status" className="absolute inset-0 grid content-center justify-items-center gap-2 px-4 text-center text-white">
                <CameraOff aria-hidden="true" className="size-7" />
                <p>Reconnecting to camera…</p>
              </div>
            )}
          </div>
          <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-3 sm:px-5">
            <div className="flex flex-wrap items-center gap-3">
              <PrecisionModeToggle statsStore={statsStore} onTogglePrecision={onTogglePrecision} />
              <AutoLogStatusLabel statsStore={statsStore} live={live} />
            </div>
            <InspectCrateButton
              statsStore={statsStore}
              live={live}
              cameraUnavailable={camera.unavailable}
              onTriggerInspection={onTriggerInspection}
            />
          </div>
        </section>
        <LiveVerdictPanel statsStore={statsStore} live={live} cameraUnavailable={camera.unavailable} />
      </div>

      <ShiftResetControls statsStore={statsStore} onResetShift={onResetShift} />
    </div>
  );
});
