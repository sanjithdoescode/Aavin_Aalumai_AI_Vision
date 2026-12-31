import { lazy, memo, Suspense, useCallback, useEffect, useRef, useState } from 'react';
import { AlertOctagon, AlertTriangle, CameraOff, CheckCircle2, Clock, Eye, Maximize, Minimize, Lock, RotateCcw, ScanLine, Focus, Database, Activity, Video } from 'lucide-react';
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
import { toast } from '@/lib/toast';
import { KpiStrip } from '@/components/KpiStrip';
import emptyCrate from '@/assets/empty-crate.svg';
import { PouchGauge } from '@/components/PouchGauge';
import { Meter, VariantMark } from '@/components/ui/operations';
import { milkVariantName } from '../lib/variants';
import type { ProductionStats } from '../types';

const verdictStyles = {
  pass: { icon: CheckCircle2, style: 'is-pass' },
  warn: { icon: AlertTriangle, style: 'is-warning' },
  defect: { icon: AlertOctagon, style: 'is-defect' },
  normal: { icon: ScanLine, style: 'is-waiting' },
};

const ShiftWindow = memo(function ShiftWindow({ statsStore }: { statsStore: StatsStore }) {
  const shift = useStatsSelector(statsStore, stats => stats?.current_shift);
  return shift?.label ? (
    <p className="flex items-center gap-2 text-sm text-slate-600">
      <Clock aria-hidden="true" size={15} />{shift.label} · {shift.window}
    </p>
  ) : null;
});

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
    <span className="belt-state">
      <Activity size={16} aria-hidden="true" />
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
    <div role="group" aria-label="Counting precision mode" className="precision-control">
      <button
        type="button"
        aria-pressed={!errorCorrection}
        disabled={!hasStats || togglingPrecision || !onTogglePrecision}
        onClick={() => void setPrecisionMode(false)}
      >
        <Eye aria-hidden="true" className="size-3.5" />Pure Vision
      </button>
      <button
        type="button"
        aria-pressed={errorCorrection}
        disabled={!hasStats || togglingPrecision || strictCounting || !onTogglePrecision}
        onClick={() => void setPrecisionMode(true)}
        title={strictCounting ? 'Locked off while strict counting policy is active' : undefined}
      >
        <Focus aria-hidden="true" className="size-3.5" />±1 Precision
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
    <span className="log-state">
      <Database size={15} aria-hidden="true" />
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
    <Button variant="primary" size="md" className="inspect-action" onClick={inspect} disabled={triggering || countingPaused || nonProductionSource || !inspectionReady || activeIsLogged}>
      <ScanLine aria-hidden="true" className="size-4" />{triggering ? 'Inspecting…' : activeIsLogged ? 'Already logged' : nonProductionSource ? (isReplay ? 'Replay mode' : 'Sim mode') : 'Inspect crate'}
    </Button>
  );
});

function InspectionReadings({ data }: { data: ReturnType<typeof selectLiveVerdict> }) {
  const actual = data.verified_packets ?? data.total_packets;
  const breakdown = Object.entries(data.breakdown ?? {});

  const showDominant = data.dominant_name &&
    (breakdown.length !== 1 || milkVariantName(breakdown[0][0]) !== data.dominant_name);

  return (
    <>
      <div className="inspection-readings">
        <PouchGauge actual={actual} expected={data.expected_packets} />
        <dl>
          <dt>Crate volume</dt>
          <dd className="volume-reading">
            {data.total_liters != null ? <AnimatedCounter value={data.total_liters} decimals={1} grouping="indian" /> : '—'} <span>L</span>
          </dd>
          <dd className="volume-target">
            <Meter percent={(data.total_liters ?? 0) / 12 * 100} />
            12.0 L target
          </dd>
          {data.raw_optical_packets !== data.verified_packets && (
            <dd className="mt-1 font-semibold">Optical pouches: {data.raw_optical_packets ?? 'Unavailable'}</dd>
          )}
        </dl>
      </div>
      <div className="inspection-variants">
        <h3 className="eyebrow">Milk variant</h3>
        {showDominant && <p className="font-bold">{data.dominant_name}</p>}
        {!showDominant && !breakdown.length && <p>Variant unavailable</p>}
        {breakdown.length > 0 && (
          <dl aria-label="Detected pouch breakdown">
            {breakdown.map(([sku, total]) => (
              <div key={sku} className="variant-reading">
                <dt className="flex items-center gap-2">
                  <VariantMark sku={sku} />
                  {milkVariantName(sku)}
                </dt>
                <dd className="shrink-0"><AnimatedCounter value={total} grouping="indian" /> pouches</dd>
              </div>
            ))}
          </dl>
        )}
        {data.overlap_note && <p className="mt-1 text-sm">{data.overlap_note}</p>}
      </div>
    </>
  );
}

const LiveVerdictPanel = memo(function LiveVerdictPanel({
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
    <section aria-labelledby="live-verdict" className={`console-panel inspection ${verdict.style}`}>
      <header className="panel-heading">
        <h2 id="live-verdict"><ScanLine aria-hidden="true" />Crate inspection</h2>
        {hasInspection && data.active_is_passed_locked ? (
          <span className="pass-lock"><Lock aria-hidden="true" size={13} />{data.strictCounting && 'Strict Pure Vision · '}Pass Locked</span>
        ) : <span className="precision-label">{precisionLabel}</span>}
      </header>
      <p role="status" className="inspection-result">
        <verdict.icon aria-hidden="true" size={26} />
        <span>{verdictText}</span>
      </p>
      <div className="inspection-body">
        {hasInspection ? <InspectionReadings data={data} /> : (
          <div className="inspection-idle">
            <img src={emptyCrate} width="184" height="120" alt="" />
            <p>{countingPaused
              ? 'Live inspection data is needed to show pouch count and volume.'
              : 'Pouch count and volume will appear when a crate enters the inspection zone.'}</p>
          </div>
        )}
        <InspectCrateButton statsStore={statsStore} live={live} cameraUnavailable={cameraUnavailable} onTriggerInspection={onTriggerInspection} />
      </div>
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

  useEffect(() => {
    if (!dialogMounted || confirmReset) return;
    if (resetButton.current?.disabled) document.getElementById('dashboard-content')?.focus();
    else resetButton.current?.focus();
  }, [dialogMounted, confirmReset]);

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
      <div className="reset-control">
        <Button
          ref={resetButton}
          variant="ghost"
          size="sm"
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

  const cameraPanel = useRef<HTMLElement>(null);
  const [expanded, setExpanded] = useState(false);
  useEffect(() => {
    const sync = () => setExpanded(document.fullscreenElement === cameraPanel.current);
    document.addEventListener('fullscreenchange', sync);
    return () => document.removeEventListener('fullscreenchange', sync);
  }, []);

  async function toggleFullscreen() {
    try {
      if (expanded) await document.exitFullscreen();
      else await cameraPanel.current?.requestFullscreen();
    } catch {
      toast.error('Camera fullscreen is unavailable in this browser.');
    }
  }

  return (
    <>
      <div className="live-grid">
        <section ref={cameraPanel} aria-labelledby="live-camera" className="console-panel camera-panel">
          <header className="panel-heading">
            <h2 id="live-camera"><Video aria-hidden="true" />Conveyor camera</h2>
            <div className="camera-status">
              <ConveyorBeltBadge statsStore={statsStore} live={live} cameraUnavailable={camera.unavailable} />
              {document.fullscreenEnabled && (
                <button type="button" className="camera-expand"
                  aria-label={expanded ? 'Exit fullscreen' : 'View camera fullscreen'} onClick={toggleFullscreen}>
                  {expanded ? <Minimize aria-hidden="true" size={17} /> : <Maximize aria-hidden="true" size={17} />}
                </button>
              )}
            </div>
          </header>
          <div className="camera-image">
            <img {...camera.imageProps} alt="Live view of the conveyor inspection zone" className={`absolute inset-0 h-full w-full object-contain ${camera.unavailable ? 'invisible' : ''}`} />
            {camera.unavailable && (
              <div role="status" className="absolute inset-0 grid content-center justify-items-center gap-2 px-4 text-center text-white">
                <CameraOff aria-hidden="true" className="size-7" />
                <p>Reconnecting to camera…</p>
              </div>
            )}
          </div>
          <div className="camera-controls">
            <PrecisionModeToggle statsStore={statsStore} onTogglePrecision={onTogglePrecision} />
            <AutoLogStatusLabel statsStore={statsStore} live={live} />
          </div>
        </section>
        <LiveVerdictPanel statsStore={statsStore} live={live} cameraUnavailable={camera.unavailable} onTriggerInspection={onTriggerInspection} />
      </div>
      <section aria-labelledby="shift-summary">
        <div className="summary-heading">
          <h2 id="shift-summary">{live ? 'Shift summary' : 'Last reported shift summary'}</h2>
          <ShiftWindow statsStore={statsStore} />
          <ShiftResetControls statsStore={statsStore} onResetShift={onResetShift} />
        </div>
        <KpiStrip statsStore={statsStore} />
      </section>
    </>
  );
});
