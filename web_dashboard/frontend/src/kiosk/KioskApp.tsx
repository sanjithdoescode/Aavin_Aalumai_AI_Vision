import { useEffect, useState } from 'react';
import {
  AlertOctagon, AlertTriangle, Camera, CameraOff, CheckCircle2, Droplets,
  Gauge, Maximize, Minimize, Package, ScanLine, Wifi, WifiOff,
} from 'lucide-react';
import logo from '../assets/aavin_aalumai_logo.jpg';
import { Button } from '@/components/motion/button/base';
import { AnimatedCounter } from '@/components/ui/animated-counter';
import { useSSE } from '../hooks/useSSE';
import { useCameraFeed } from '../hooks/useCameraFeed';

const verdictStyles = {
  normal: { icon: ScanLine, classes: 'border-sky-200 bg-sky-50 text-sky-950' },
  pass: { icon: CheckCircle2, classes: 'border-emerald-300 bg-emerald-50 text-emerald-950' },
  warn: { icon: AlertTriangle, classes: 'border-amber-300 bg-amber-50 text-amber-950' },
  defect: { icon: AlertOctagon, classes: 'border-rose-300 bg-rose-50 text-rose-950' },
};

export function KioskApp() {
  const { stats, live, persistenceOk, journalPaused, pipelineError, countingActive, connectionLabel } = useSSE({ monitor: true });
  const { unavailable: cameraUnavailable, imageProps } = useCameraFeed();
  const [fullscreen, setFullscreen] = useState(false);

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

  const frame = live ? stats?.current_frame : undefined;
  const inferenceFps = frame?.inference_fps ?? frame?.fps;
  const persistenceDegraded = Boolean(live && (!persistenceOk || journalPaused));
  const frameAgeStale = Boolean(
    frame && (frame.frame_age_ms ?? 0) > 5000 && ['LIVE', 'SIM', 'REPLAY'].includes(frame.pipeline_status),
  );
  const cameraError = Boolean(pipelineError || frame?.pipeline_status === 'ERROR');
  const cameraPaused = frame?.pipeline_status === 'STALE' || frame?.is_stalled || frameAgeStale;
  const cameraStandby = frame?.pipeline_status === 'STANDBY';
  const cameraStarting = frame?.pipeline_status === 'INIT';
  const hasCrate = Boolean(
    frame?.has_crate && !persistenceDegraded && !cameraError && !cameraUnavailable && !cameraPaused && !cameraStandby && !cameraStarting,
  );
  const verdictLevel = !live || cameraUnavailable || cameraPaused || cameraStandby || persistenceDegraded
    ? 'warn'
    : cameraError
      ? 'defect'
      : hasCrate ? frame?.verdict_level ?? 'normal' : 'normal';
  const verdictStyle = verdictStyles[verdictLevel];
  const VerdictIcon = verdictStyle.icon;
  const ConnectionIcon = live ? Wifi : WifiOff;
  const conveyorState = persistenceDegraded || cameraError || cameraUnavailable || cameraPaused || cameraStandby || cameraStarting
    ? undefined
    : frame?.conveyor_state;

  let verdict = 'Awaiting crate';
  if (!live) verdict = 'Waiting for live data';
  else if (persistenceDegraded) verdict = 'Persistence degraded';
  else if (cameraError) verdict = 'Vision pipeline error';
  else if (cameraUnavailable) verdict = 'Camera feed unavailable';
  else if (cameraPaused) verdict = 'Camera feed paused';
  else if (cameraStandby) verdict = 'Camera standby';
  else if (cameraStarting) verdict = 'Starting camera';
  else if (hasCrate) verdict = frame?.verdict || 'Inspecting crate';

  const shiftMetrics = [
    { label: 'Shift crates', value: stats ? <AnimatedCounter value={stats.total_crates} grouping="indian" /> : '—', icon: Package, color: 'bg-sky-50 text-sky-700' },
    { label: 'Passed', value: stats ? <AnimatedCounter value={stats.passed_crates} grouping="indian" /> : '—', icon: CheckCircle2, color: 'bg-emerald-50 text-emerald-700' },
    { label: 'Defects', value: stats ? <AnimatedCounter value={stats.defect_crates} grouping="indian" /> : '—', icon: AlertOctagon, color: 'bg-rose-50 text-rose-700' },
    { label: 'Pass rate', value: stats?.total_crates ? <AnimatedCounter value={stats.pass_rate_pct} decimals={1} grouping="indian" suffix="%" /> : '—', icon: Gauge, color: 'bg-sky-50 text-sky-700' },
  ];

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
            <span role="status" className={`inline-flex items-center gap-2 rounded-full border px-3 py-1.5 text-sm font-bold sm:text-base ${countingActive ? 'border-emerald-200 bg-emerald-50 text-emerald-800' : 'border-amber-200 bg-amber-50 text-amber-900'}`}>
              <ConnectionIcon aria-hidden="true" className="size-4" />
              {connectionLabel}
            </span>
            {document.fullscreenEnabled && (
              <Button
                variant="outline"
                size="md"
                onClick={toggleFullscreen}
                className="rounded-lg border-sky-200 bg-sky-50 px-3 text-sm font-semibold text-sky-900 hover:bg-sky-100 sm:text-base"
              >
                {fullscreen ? <Minimize aria-hidden="true" className="size-4" /> : <Maximize aria-hidden="true" className="size-4" />}
                {fullscreen ? 'Exit fullscreen' : 'Fullscreen'}
              </Button>
            )}
          </div>
        </div>
      </header>

      <main className="mx-auto grid w-full max-w-[120rem] flex-1 grid-rows-[1fr_auto] gap-4 px-4 py-4 sm:px-6 lg:gap-5 lg:px-8 lg:py-5 lg:[@media(max-height:680px)]:gap-3 lg:[@media(max-height:680px)]:py-3">
        <div className="grid gap-4 lg:grid-cols-[minmax(0,3fr)_minmax(0,2fr)] lg:gap-5">
          <section aria-labelledby="camera-title" className="flex min-w-0 flex-col overflow-hidden rounded-xl border border-sky-100 bg-white shadow-xs">
            <div className="flex flex-wrap items-center justify-between gap-2 px-4 py-3 sm:px-5">
              <h2 id="camera-title" className="flex items-center gap-2 text-base font-bold sm:text-lg xl:text-xl">
                <Camera aria-hidden="true" className="size-5 text-sky-700" />
                Conveyor camera
              </h2>
              <span className={`rounded-full border px-3 py-1 text-sm font-bold ${conveyorState === 'MOVING' ? 'border-emerald-200 bg-emerald-50 text-emerald-800' : 'border-slate-200 bg-slate-50 text-slate-700'}`}>
                {(frame?.decode_mode === 'SIM' || frame?.pipeline_status === 'SIM') ? 'Simulation · ' : frame?.pipeline_status === 'REPLAY' ? 'Replay · ' : ''}{conveyorState ? `Belt ${conveyorState.toLowerCase()}` : 'Belt status unavailable'}
              </span>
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

          <section aria-labelledby="inspection-title" className="grid min-w-0 gap-4 lg:grid-rows-[1fr_auto] lg:gap-5">
            <div className={`flex min-w-0 flex-col justify-center rounded-xl border p-5 shadow-xs sm:p-6 xl:p-8 ${verdictStyle.classes}`}>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <h2 id="inspection-title" className="flex items-center gap-2 text-sm font-bold tracking-wide uppercase xl:text-lg">
                  <VerdictIcon aria-hidden="true" className="size-6 xl:size-8" />
                  Crate inspection
                </h2>
                <div className="flex flex-wrap items-center gap-2">
                  {hasCrate && frame?.active_is_passed_locked && (
                    <span className="rounded-full bg-emerald-700 px-3 py-0.5 text-xs font-bold tracking-wide text-white uppercase xl:text-sm">Pass Locked</span>
                  )}
                  <span className="rounded-full border border-current/20 bg-white/75 px-3 py-0.5 text-xs font-bold tracking-wide uppercase xl:text-sm">
                    {stats?.strict_counting
                      ? 'Strict Pure Vision'
                      : (stats?.effective_error_correction === false || stats?.error_correction_enabled === false)
                        ? 'Pure Vision'
                        : '±1 Precision'}
                  </span>
                </div>
              </div>
              <p role="status" className="mt-3 text-[clamp(1.75rem,3vw,4.5rem)] leading-[1.08] font-black tracking-tight wrap-break-word">{verdict}</p>
              {hasCrate && frame?.overlap_note && (
                <p className="mt-3 text-base leading-snug font-medium wrap-break-word xl:text-xl">{frame.overlap_note}</p>
              )}
            </div>

            <dl className="grid grid-cols-2 gap-3 sm:gap-4">
              <div className="min-w-0 rounded-xl border border-sky-100 bg-white p-3 shadow-xs sm:p-5">
                <dt className="flex items-start gap-2 text-sm font-semibold text-slate-700 xl:text-lg">
                  <Package aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-sky-700 xl:size-5" />
                  Milk pouches
                </dt>
                <dd className="mt-2 font-mono text-[clamp(1.75rem,3.2vw,4rem)] leading-none font-bold tracking-tight">
                  {hasCrate && (frame?.verified_packets ?? frame?.total_packets) != null
                    ? <AnimatedCounter value={frame?.verified_packets ?? frame?.total_packets ?? 0} grouping="indian" />
                    : '—'}
                  {hasCrate && frame?.expected_packets != null && (
                    <span className="ml-1 inline-block text-[clamp(0.9rem,1.5vw,1.75rem)] font-medium text-slate-600">
                      / <AnimatedCounter value={frame.expected_packets} grouping="indian" />
                    </span>
                  )}
                </dd>
                {hasCrate && frame && frame.raw_optical_packets !== frame.verified_packets && (
                  <dd className="mt-1 text-sm font-semibold text-blue-800 xl:text-base">Optical count: {frame.raw_optical_packets}</dd>
                )}
                {hasCrate && frame?.dominant_name && <dd className="mt-2 text-sm font-medium wrap-break-word text-slate-600 xl:text-base">{frame.dominant_name}</dd>}
              </div>
              <div className="min-w-0 rounded-xl border border-sky-100 bg-white p-3 shadow-xs sm:p-5">
                <dt className="flex items-start gap-2 text-sm font-semibold text-slate-700 xl:text-lg">
                  <Droplets aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-sky-700 xl:size-5" />
                  Crate volume
                </dt>
                <dd className="mt-2 font-mono text-[clamp(1.75rem,3.2vw,4rem)] leading-none font-bold tracking-tight text-sky-800">
                  {hasCrate && frame?.total_liters != null
                    ? <AnimatedCounter value={frame.total_liters} decimals={1} grouping="indian" />
                    : '—'}
                  <span className="ml-1 text-[clamp(0.9rem,1.5vw,1.75rem)] font-medium text-slate-600">L</span>
                </dd>
                <dd className="mt-2 text-sm font-medium text-slate-600 xl:text-base">12.0 L target</dd>
              </div>
            </dl>
          </section>
        </div>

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
      </main>

      <footer className="border-t border-sky-100 bg-white">
        <div className="mx-auto flex max-w-[120rem] flex-wrap items-center justify-between gap-x-6 gap-y-2 px-4 py-3 text-sm text-slate-600 sm:px-6 lg:px-8">
          <dl className="flex flex-wrap gap-x-5 gap-y-1">
            <div className="flex gap-2"><dt>Decode</dt><dd className="font-mono font-semibold text-slate-900">{frame?.decode_mode ?? '—'}</dd></div>
            <div className="flex gap-2"><dt>Inference</dt><dd className="font-mono font-semibold text-slate-900">{inferenceFps == null ? '—' : <AnimatedCounter value={inferenceFps} decimals={1} grouping="indian" suffix=" fps" />}</dd></div>
            <div className="flex gap-2"><dt>Latency</dt><dd className="font-mono font-semibold text-slate-900">{frame?.latency_ms == null ? '—' : <AnimatedCounter value={frame.latency_ms} decimals={1} grouping="indian" suffix=" ms" />}</dd></div>
          </dl>
          <p>Aavin Madurai · Aavin Aalumai</p>
        </div>
      </footer>
    </div>
  );
}
