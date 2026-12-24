import { useRef, useState } from 'react';
import { AlertOctagon, AlertTriangle, Camera, CameraOff, CheckCircle2, Eye, Lock, PlayCircle, RotateCcw, ScanLine, Sparkles } from 'lucide-react';
import { DashboardConfirmDialog } from '@/components/block/dashboard-shell';
import { Button } from '@/components/motion/button/base';
import { AnimatedCounter } from '@/components/ui/animated-counter';
import { useCameraFeed } from '../hooks/useCameraFeed';
import { milkVariantName } from '../lib/variants';
import type { ProductionStats } from '../types';

const verdictStyles = {
  pass: { icon: CheckCircle2, style: 'border-emerald-200 bg-emerald-50 text-emerald-950', label: 'Inspection passed' },
  warn: { icon: AlertTriangle, style: 'border-amber-200 bg-amber-50 text-amber-950', label: 'Inspection warning' },
  defect: { icon: AlertOctagon, style: 'border-rose-200 bg-rose-50 text-rose-950', label: 'Quality defect' },
  normal: { icon: ScanLine, style: 'border-slate-200 bg-white text-slate-900', label: 'Crate inspection' },
};

export function LiveOperations({ stats, live, onTriggerInspection, onResetShift, onTogglePrecision }: {
  stats: ProductionStats | null;
  live: boolean;
  onTriggerInspection: () => Promise<void>;
  onResetShift: () => Promise<void>;
  onTogglePrecision?: (enabled: boolean) => Promise<unknown>;
}) {
  const [triggering, setTriggering] = useState(false);
  const [resetting, setResetting] = useState(false);
  const [togglingPrecision, setTogglingPrecision] = useState(false);
  const [confirmReset, setConfirmReset] = useState(false);
  const strictCounting = stats?.strict_counting ?? false;
  const errorCorrection = stats?.effective_error_correction ?? ((stats?.error_correction_enabled ?? true) && !strictCounting);
  const precisionLabel = strictCounting ? 'Strict Pure Vision' : errorCorrection ? '±1 Precision' : 'Pure Vision';

  async function setPrecisionMode(enabled: boolean) {
    if (!onTogglePrecision || togglingPrecision || strictCounting || enabled === errorCorrection) return;
    setTogglingPrecision(true);
    try { await onTogglePrecision(enabled); }
    finally { setTogglingPrecision(false); }
  }
  const resetButton = useRef<HTMLButtonElement>(null);
  const camera = useCameraFeed();
  const frame = live ? stats?.current_frame : undefined;
  const frameAgeStale = Boolean(
    frame && (frame.frame_age_ms ?? 0) > 5000 && ['LIVE', 'SIM', 'REPLAY'].includes(frame.pipeline_status),
  );
  const persistenceDegraded = Boolean(
    stats && (
      stats.persistence_ok === false
      || stats.journal_blocked
      || stats.journal_paused
      || (stats.quarantined_outbox_count ?? 0) > 0
      || (stats.unresolved_exits ?? 0) > 0
    ),
  );
  const cameraStatus = camera.unavailable ? 'Camera unavailable'
    : frame?.pipeline_status === 'ERROR' ? 'Vision pipeline error'
    : frame?.pipeline_status === 'STALE' || frame?.is_stalled || frameAgeStale ? 'Camera feed paused'
    : frame?.pipeline_status === 'STANDBY' ? 'Camera standby'
    : frame?.pipeline_status === 'INIT' ? 'Starting camera' : null;
  const countingPaused = !live || Boolean(cameraStatus) || persistenceDegraded;
  const inspection = !countingPaused && frame?.has_crate ? frame : undefined;
  const verdict = verdictStyles[
    inspection?.verdict_level ?? (
      frame?.pipeline_status === 'ERROR' ? 'defect' : (cameraStatus || persistenceDegraded || !live ? 'warn' : 'normal')
    )
  ] ?? verdictStyles.normal;
  const verdictText = !live
    ? 'Waiting for live data'
    : cameraStatus ?? (persistenceDegraded ? 'Persistence degraded — logging paused' : inspection?.verdict ?? 'Awaiting crate');
  const isSimulation = frame?.pipeline_status === 'SIM' || frame?.decode_mode === 'SIM';
  const isReplay = frame?.pipeline_status === 'REPLAY';
  const nonProductionSource = (isSimulation || isReplay) && frame?.logging_eligible === false;

  async function inspect() {
    setTriggering(true);
    try { await onTriggerInspection(); }
    finally { setTriggering(false); }
  }

  async function resetShift() {
    setResetting(true);
    try { await onResetShift(); }
    finally { setResetting(false); }
  }

  return (
    <div className="space-y-4">
      <div className="grid gap-4 lg:grid-cols-[minmax(0,3fr)_minmax(0,2fr)]">
        <section aria-labelledby="live-camera" className="console-panel flex min-w-0 flex-col overflow-hidden">
          <header className="flex flex-wrap items-center justify-between gap-2 px-4 py-3 sm:px-5">
            <h2 id="live-camera" className="flex items-center gap-2 text-base font-bold">
              <Camera aria-hidden="true" className="size-5 text-blue-700" />Conveyor camera
            </h2>
            <span className="rounded-md bg-slate-100 px-2.5 py-1 text-sm font-semibold text-slate-700">
              {isSimulation ? 'Simulation · ' : isReplay ? 'Replay · ' : ''}{!cameraStatus && frame?.conveyor_state ? `Belt ${frame.conveyor_state.toLowerCase()}` : 'Belt status unavailable'}
            </span>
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
              <div role="group" aria-label="Counting precision mode" className="inline-flex rounded-lg border border-slate-200 bg-slate-100 p-0.5 text-xs font-semibold">
                <button
                  type="button"
                  aria-pressed={!errorCorrection}
                  disabled={!stats || togglingPrecision || !onTogglePrecision}
                  onClick={() => void setPrecisionMode(false)}
                  className={`inline-flex items-center gap-1.5 rounded-md px-2.5 py-1.5 transition ${!errorCorrection ? 'bg-white text-slate-900 shadow-xs' : 'text-slate-600 hover:text-slate-900'} disabled:opacity-60`}
                >
                  <Eye aria-hidden="true" className="size-3.5" />Pure Vision
                </button>
                <button
                  type="button"
                  aria-pressed={errorCorrection}
                  disabled={!stats || togglingPrecision || strictCounting || !onTogglePrecision}
                  onClick={() => void setPrecisionMode(true)}
                  title={strictCounting ? 'Locked off while strict counting policy is active' : undefined}
                  className={`inline-flex items-center gap-1.5 rounded-md px-2.5 py-1.5 transition ${errorCorrection ? 'bg-blue-700 text-white shadow-xs' : 'text-slate-600 hover:text-slate-900'} disabled:opacity-60`}
                >
                  <Sparkles aria-hidden="true" className="size-3.5" />±1 Precision
                </button>
              </div>
              <span className="text-xs font-medium text-slate-600">
                {nonProductionSource ? (isReplay ? 'Replay (read-only)' : 'Simulation (read-only)') : stats ? (stats.auto_log_enabled ? 'Auto-log ON' : 'Auto-log OFF') : 'Settings unavailable'}
              </span>
            </div>
            <Button variant="primary" size="md" onClick={inspect} disabled={triggering || countingPaused || nonProductionSource || !inspection?.inspection_ready || Boolean(inspection.active_is_logged)}>
              <PlayCircle aria-hidden="true" className="size-4" />{triggering ? 'Inspecting…' : inspection?.active_is_logged ? 'Already logged' : nonProductionSource ? (isReplay ? 'Replay mode' : 'Sim mode') : 'Inspect crate'}
            </Button>
          </div>
        </section>
        <section aria-labelledby="live-verdict" className={`console-panel min-w-0 p-5 sm:p-6 ${verdict.style}`}>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h2 id="live-verdict" className="flex items-center gap-2 text-sm font-bold">
              <verdict.icon aria-hidden="true" className="size-5 shrink-0" />{inspection ? verdict.label : 'Crate inspection'}
            </h2>
            <div className="flex flex-wrap items-center gap-1.5">
              {inspection?.active_is_passed_locked && (
                <span className="inline-flex items-center gap-1 rounded-full bg-emerald-700 px-2.5 py-0.5 text-xs font-bold text-white">
                  <Lock aria-hidden="true" className="size-3" />Pass Locked
                </span>
              )}
              <span className={`rounded-full border px-2 py-0.5 text-xs font-semibold ${errorCorrection ? 'border-blue-300 bg-blue-100/80 text-blue-900' : 'border-slate-300 bg-white/80 text-slate-700'}`}>
                {precisionLabel}
              </span>
            </div>
          </div>
          <p role="status" className="mt-3 wrap-break-word text-2xl font-bold leading-tight tracking-tight xl:text-3xl">{verdictText}</p>
          <dl className="mt-5 grid grid-cols-2 gap-3">
            <div className="min-w-0 rounded-lg border border-current/15 bg-white/70 p-3">
              <dt className="text-sm font-semibold">{errorCorrection ? 'Verified pouches' : 'Optical pouches'}</dt>
              <dd className="mt-1 text-2xl font-bold">
                {inspection && (inspection.verified_packets ?? inspection.total_packets) != null
                  ? <AnimatedCounter value={inspection.verified_packets ?? inspection.total_packets} grouping="indian" />
                  : '—'}
                {inspection && (
                  <span className="text-sm font-medium">
                    {' '}/ <AnimatedCounter value={inspection.expected_packets} grouping="indian" />
                  </span>
                )}
              </dd>
              {inspection && inspection.raw_optical_packets !== inspection.verified_packets && (
                <dd className="mt-1 text-xs font-semibold opacity-80">
                  Pure Vision: {inspection.raw_optical_packets} pkts
                </dd>
              )}
            </div>
            <div className="min-w-0 rounded-lg border border-current/15 bg-white/70 p-3">
              <dt className="text-sm font-semibold">Crate volume</dt>
              <dd className="mt-1 text-2xl font-bold">
                {inspection?.total_liters != null ? <AnimatedCounter value={inspection.total_liters} decimals={1} grouping="indian" /> : '—'}{' '}
                <span className="text-sm font-medium">L</span>
              </dd>
              <dd className="text-sm">12.0 L target</dd>
            </div>
          </dl>
          {inspection && <>
            <p className="mt-4 text-sm font-bold">{inspection.dominant_name}</p>
            {inspection.overlap_note && <p className="mt-1 text-sm">{inspection.overlap_note}</p>}
            {!!Object.keys(inspection.breakdown ?? {}).length && (
              <dl aria-label="Detected pouch breakdown" className="mt-3 divide-y divide-current/15 border-t border-current/15 text-sm">
                {Object.entries(inspection.breakdown).map(([sku, total]) => (
                  <div key={sku} className="flex justify-between gap-3 py-1.5"><dt>{milkVariantName(sku)}</dt><dd className="font-semibold"><AnimatedCounter value={total} grouping="indian" /></dd></div>
                ))}
              </dl>
            )}
          </>}
        </section>
      </div>

      <div className="flex flex-wrap items-center justify-end gap-3">
        <Button ref={resetButton} variant="secondary" size="md" onClick={() => setConfirmReset(true)} disabled={resetting || !stats}>
          <RotateCcw aria-hidden="true" className="size-4" />{resetting ? 'Resetting…' : 'Reset shift counters'}
        </Button>
      </div>
      <DashboardConfirmDialog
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
    </div>
  );
}
