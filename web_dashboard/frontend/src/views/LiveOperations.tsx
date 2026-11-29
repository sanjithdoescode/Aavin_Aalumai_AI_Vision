import { useRef, useState } from 'react';
import { AlertOctagon, AlertTriangle, Camera, CameraOff, CheckCircle2, PlayCircle, RotateCcw, ScanLine } from 'lucide-react';
import { DashboardConfirmDialog } from '@/components/block/dashboard-shell';
import { useCameraFeed } from '../hooks/useCameraFeed';
import { alertKey, count, volume } from '../lib/format';
import { milkVariantName } from '../lib/variants';
import type { ProductionStats, AlertItem } from '../types';

const verdictStyles = {
  pass: { icon: CheckCircle2, style: 'border-emerald-200 bg-emerald-50 text-emerald-950', label: 'Inspection passed' },
  warn: { icon: AlertTriangle, style: 'border-amber-200 bg-amber-50 text-amber-950', label: 'Inspection warning' },
  defect: { icon: AlertOctagon, style: 'border-rose-200 bg-rose-50 text-rose-950', label: 'Quality defect' },
  normal: { icon: ScanLine, style: 'border-slate-200 bg-white text-slate-900', label: 'Crate inspection' },
};

export function LiveOperations({ stats, live, alerts, onTriggerInspection, onResetShift }: {
  stats: ProductionStats | null;
  live: boolean;
  alerts: AlertItem[];
  onTriggerInspection: () => Promise<void>;
  onResetShift: () => Promise<void>;
}) {
  const [triggering, setTriggering] = useState(false);
  const [resetting, setResetting] = useState(false);
  const [confirmReset, setConfirmReset] = useState(false);
  const resetButton = useRef<HTMLButtonElement>(null);
  const camera = useCameraFeed();
  const frame = live ? stats?.current_frame : undefined;
  const cameraStatus = camera.unavailable ? 'Camera unavailable'
    : frame?.pipeline_status === 'STALE' || frame?.is_stalled ? 'Camera feed paused'
    : frame?.pipeline_status === 'STANDBY' ? 'Camera standby'
    : frame?.pipeline_status === 'INIT' ? 'Starting camera' : null;
  const inspection = live && !cameraStatus && frame?.has_crate ? frame : undefined;
  const verdict = verdictStyles[inspection?.verdict_level ?? (cameraStatus || !live ? 'warn' : 'normal')] ?? verdictStyles.normal;
  const verdictText = !live ? 'Waiting for live data' : cameraStatus ?? inspection?.verdict ?? 'Awaiting crate';
  const exceptions = alerts.filter((alert) => alert.level !== 'info');
  const isSimulation = frame?.pipeline_status === 'SIM' || frame?.decode_mode === 'SIM';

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
              {isSimulation ? 'Simulation · ' : ''}{!cameraStatus && frame?.conveyor_state ? `Belt ${frame.conveyor_state.toLowerCase()}` : 'Belt status unavailable'}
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
            <span className="text-sm font-medium text-slate-700">{stats ? (stats.auto_log_enabled ? 'Automatic inspection enabled' : 'Automatic inspection disabled') : 'Inspection settings unavailable'}</span>
            <button type="button" onClick={inspect} disabled={triggering || !inspection} className="console-button console-primary">
              <PlayCircle aria-hidden="true" className="size-4" />{triggering ? 'Inspecting…' : 'Inspect crate'}
            </button>
          </div>
        </section>
        <section aria-labelledby="live-verdict" className={`console-panel min-w-0 p-5 sm:p-6 ${verdict.style}`}>
          <h2 id="live-verdict" className="flex items-center gap-2 text-sm font-bold">
            <verdict.icon aria-hidden="true" className="size-5 shrink-0" />{inspection ? verdict.label : 'Crate inspection'}
          </h2>
          <p role="status" className="mt-3 wrap-break-word text-2xl font-bold leading-tight tracking-tight xl:text-3xl">{verdictText}</p>
          <dl className="mt-5 grid grid-cols-2 gap-3">
            <div className="min-w-0 rounded-lg border border-current/15 bg-white/70 p-3">
              <dt className="text-sm font-semibold">Verified pouches</dt>
              <dd className="mt-1 text-2xl font-bold">{count(inspection?.verified_packets ?? inspection?.total_packets)}{inspection && <span className="text-sm font-medium"> / {count(inspection.expected_packets)}</span>}</dd>
            </div>
            <div className="min-w-0 rounded-lg border border-current/15 bg-white/70 p-3">
              <dt className="text-sm font-semibold">Crate volume</dt>
              <dd className="mt-1 text-2xl font-bold">{volume(inspection?.total_liters)} <span className="text-sm font-medium">L</span></dd>
              <dd className="text-sm">12.0 L target</dd>
            </div>
          </dl>
          {inspection && <>
            <p className="mt-4 text-sm font-bold">{inspection.dominant_name}</p>
            {inspection.overlap_note && <p className="mt-1 text-sm">{inspection.overlap_note}</p>}
            {!!Object.keys(inspection.breakdown ?? {}).length && (
              <dl aria-label="Detected pouch breakdown" className="mt-3 divide-y divide-current/15 border-t border-current/15 text-sm">
                {Object.entries(inspection.breakdown).map(([sku, total]) => (
                  <div key={sku} className="flex justify-between gap-3 py-1.5"><dt>{milkVariantName(sku)}</dt><dd className="font-semibold">{count(total)}</dd></div>
                ))}
              </dl>
            )}
          </>}
        </section>
      </div>

      <section aria-labelledby="live-exceptions" className="console-panel p-4 sm:p-5">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h2 id="live-exceptions" className="text-base font-bold">Recent exceptions</h2>
          <button ref={resetButton} type="button" onClick={() => setConfirmReset(true)} disabled={resetting || !stats} className="console-button">
            <RotateCcw aria-hidden="true" className="size-4" />{resetting ? 'Resetting…' : 'Reset shift counters'}
          </button>
        </div>
        {exceptions.length ? (
          <ul className="mt-2 divide-y divide-slate-200">
            {exceptions.slice(0, 5).map((alert) => (
              <li key={alertKey(alert)} className="flex flex-wrap gap-x-4 gap-y-1 py-2 text-sm">
                <span className="font-medium text-slate-600">{alert.timestamp}</span>
                <span className="min-w-0 flex-1 wrap-break-word">{alert.message}</span>
                {alert.crate_id && alert.crate_id !== 'N/A' && <span className="text-slate-600">{alert.crate_id}</span>}
              </li>
            ))}
          </ul>
        ) : <p className="mt-2 text-sm text-slate-600">No exceptions to show.</p>}
      </section>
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
