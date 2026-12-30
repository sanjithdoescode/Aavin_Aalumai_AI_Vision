import { memo, useEffect, useRef, useState, type FormEvent, type ReactNode } from 'react';
import { Camera, ChevronDown, RefreshCw, Save, Terminal, Upload } from 'lucide-react';
import { Button } from '@/components/motion/button/base';
import { AnimatedCounter } from '@/components/ui/animated-counter';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from '@/components/motion/dropdown-menu';
import { toast } from '@/lib/toast';
import { selectSettingsSlice, useStatsSelector, type StatsStore } from '../hooks/useSSE';
import { getJson, postForm, type MutationResult } from '../lib/api';
import type { CameraOption, DiagnosticsData, ProductionStats } from '../types';

type Settings = { confidence_threshold?: number; auto_log_enabled?: boolean; error_correction_enabled?: boolean; camera_index?: string | number };

function selectDiagnosticsFrame(stats: ProductionStats | null) {
  const frame = stats?.current_frame;
  if (!frame) return null;
  return {
    capture_fps: frame.capture_fps,
    inference_fps: frame.inference_fps ?? frame.fps,
    stream_fps: frame.stream_fps,
    frame_age_ms: frame.frame_age_ms,
    latency_ms: frame.latency_ms,
  };
}

const LiveFrameDiagnostics = memo(function LiveFrameDiagnostics({ statsStore, live }: { statsStore: StatsStore; live: boolean }) {
  const frame = useStatsSelector(statsStore, selectDiagnosticsFrame, { enabled: live });
  const rows: [string, ReactNode][] = [
    ['Capture', frame && <AnimatedCounter value={frame.capture_fps} decimals={1} grouping="indian" suffix=" fps" />],
    ['Inference', frame && <AnimatedCounter value={frame.inference_fps} decimals={1} grouping="indian" suffix=" fps" />],
    ['Stream', frame && <AnimatedCounter value={frame.stream_fps} decimals={1} grouping="indian" suffix=" fps" />],
    ['Frame age', frame && <AnimatedCounter value={frame.frame_age_ms} decimals={1} grouping="indian" suffix=" ms" />],
    ['Inference latency', frame && <AnimatedCounter value={frame.latency_ms} decimals={1} grouping="indian" suffix=" ms" />],
  ];

  return (
    <>
      {rows.map(([label, value]) => (
        <div key={label} className="min-w-0 rounded-lg border border-slate-200 bg-slate-50 p-2.5">
          <dt className="text-sm text-slate-700">{label}</dt><dd className="break-words text-sm font-bold">{value ?? '—'}</dd>
        </div>
      ))}
    </>
  );
});

export const SettingsView = memo(function SettingsView({ statsStore, live, onUpdateSettings }: {
  statsStore: StatsStore;
  live: boolean;
  onUpdateSettings: (settings: Settings) => Promise<MutationResult>;
}) {
  const stats = useStatsSelector(statsStore, selectSettingsSlice);
  const [cameras, setCameras] = useState<CameraOption[]>([]);
  const [diagnostics, setDiagnostics] = useState<DiagnosticsData | null>(null);
  const [loadingCameras, setLoadingCameras] = useState(true);
  const [loadingDiagnostics, setLoadingDiagnostics] = useState(true);
  const [cameraListError, setCameraListError] = useState('');
  const [diagnosticsError, setDiagnosticsError] = useState('');
  const [cameraError, setCameraError] = useState('');
  const [settingsError, setSettingsError] = useState('');
  const [pending, setPending] = useState<'camera' | 'inspection' | 'upload' | null>(null);
  const [selectedCamera, setSelectedCamera] = useState<string>();
  const [confidence, setConfidence] = useState<number>();
  const [autoLog, setAutoLog] = useState<boolean>();
  const [errorCorrection, setErrorCorrection] = useState<boolean>();
  const camerasSeqRef = useRef(0);
  const diagnosticsSeqRef = useRef(0);
  const activeCamera = cameras.find((camera) => camera.active)?.id ?? stats.camera_index;
  const currentCameraId = selectedCamera ?? (activeCamera !== undefined ? String(activeCamera) : '');
  const currentCamera = cameras.find((camera) => camera.id === currentCameraId);
  const confidenceValue = confidence ?? stats.confidence_threshold;
  const autoLogValue = autoLog ?? stats.auto_log_enabled;
  const errorCorrectionValue = errorCorrection ?? (stats.error_correction_enabled ?? true);

  async function fetchCameras(signal?: AbortSignal, { promptAuth = false } = {}) {
    const seq = ++camerasSeqRef.current;
    setLoadingCameras(true);
    setCameraListError('');
    try {
      const list = await getJson<CameraOption[]>('/api/cameras', {
        signal,
        cache: 'no-store',
        promptAuthOn401: promptAuth,
      });
      if (!signal?.aborted && seq === camerasSeqRef.current) setCameras(list);
    } catch (error) {
      if (!signal?.aborted && seq === camerasSeqRef.current) {
        const status = (error as { status?: number } | undefined)?.status;
        if (status === 401) {
          setCameras([]);
          setCameraListError('Operator authentication required to view camera sources.');
        } else {
          setCameraListError('Unable to refresh camera sources.');
        }
      }
    } finally {
      if (!signal?.aborted && seq === camerasSeqRef.current) setLoadingCameras(false);
    }
  }

  async function fetchDiagnostics(signal?: AbortSignal, { promptAuth = false } = {}) {
    const seq = ++diagnosticsSeqRef.current;
    setLoadingDiagnostics(true);
    setDiagnosticsError('');
    try {
      const data = await getJson<DiagnosticsData>('/api/v1/diagnostics', {
        signal,
        cache: 'no-store',
        promptAuthOn401: promptAuth,
      });
      if (!signal?.aborted && seq === diagnosticsSeqRef.current) setDiagnostics(data);
    } catch (error) {
      if (!signal?.aborted && seq === diagnosticsSeqRef.current) {
        const status = (error as { status?: number } | undefined)?.status;
        if (status === 401) {
          setDiagnostics(null);
          setDiagnosticsError('Operator authentication required to view pipeline diagnostics.');
        } else {
          setDiagnosticsError('Unable to refresh diagnostics.');
        }
      }
    } finally {
      if (!signal?.aborted && seq === diagnosticsSeqRef.current) setLoadingDiagnostics(false);
    }
  }

  useEffect(() => {
    const controller = new AbortController();
    void fetchCameras(controller.signal, { promptAuth: false });
    void fetchDiagnostics(controller.signal, { promptAuth: false });
    const onAuthChanged = (e: Event) => {
      const detail = (e as CustomEvent<{ authenticated?: boolean }>).detail;
      if (detail?.authenticated === false) {
        camerasSeqRef.current++;
        diagnosticsSeqRef.current++;
        setCameras([]);
        setLoadingCameras(false);
        setCameraListError('Operator authentication required to view camera sources.');
        setDiagnostics(null);
        setLoadingDiagnostics(false);
        setDiagnosticsError('Operator authentication required to view pipeline diagnostics.');
        return;
      }
      void fetchCameras(controller.signal, { promptAuth: false });
      void fetchDiagnostics(controller.signal, { promptAuth: false });
    };
    window.addEventListener('aavin-auth-changed', onAuthChanged);
    return () => {
      window.removeEventListener('aavin-auth-changed', onAuthChanged);
      controller.abort();
    };
  }, []);

  useEffect(() => {
    if (confidence !== undefined && confidence === stats.confidence_threshold) setConfidence(undefined);
    if (autoLog !== undefined && autoLog === stats.auto_log_enabled) setAutoLog(undefined);
    if (errorCorrection !== undefined && errorCorrection === stats.error_correction_enabled) setErrorCorrection(undefined);
  }, [confidence, autoLog, errorCorrection, stats.confidence_threshold, stats.auto_log_enabled, stats.error_correction_enabled]);

  async function changeSource(event: FormEvent) {
    event.preventDefault();
    if (selectedCamera === undefined || pending) return;
    setPending('camera');
    setCameraError('');
    const result = await onUpdateSettings({ camera_index: selectedCamera });
    if (result.ok) {
      setCameras((list) => list.map((camera) => ({ ...camera, active: camera.id === selectedCamera })));
      setSelectedCamera(undefined);
      await fetchCameras();
    } else {
      setCameraError(result.message);
    }
    setPending(null);
  }

  async function saveInspection(event: FormEvent) {
    event.preventDefault();
    if (pending || confidenceValue == null || autoLogValue == null) return;
    setPending('inspection');
    setSettingsError('');
    const result = await onUpdateSettings({
      confidence_threshold: confidence,
      auto_log_enabled: autoLog,
      error_correction_enabled: errorCorrectionValue,
    });
    if (!result.ok) setSettingsError(result.message);
    setPending(null);
  }

  async function upload(event: React.ChangeEvent<HTMLInputElement>) {
    const input = event.currentTarget;
    const file = input.files?.[0];
    if (!file || pending) return;
    setPending('upload');
    setCameraError('');
    const id = toast.loading('Uploading test video…');
    try {
      const body = new FormData();
      body.append('video', file);
      await postForm('/api/upload_video', body);
      toast.success('Test video uploaded and activated.', { id, duration: 4000 });
      setSelectedCamera(undefined);
      await fetchCameras();
    } catch (error) {
      const message = error instanceof Error ? error.message : 'Video upload failed.';
      toast.error(message, { id, duration: 6500 });
      setCameraError(message);
    } finally {
      input.value = '';
      setPending(null);
    }
  }

  const leadingStatus: [string, ReactNode][] = [
    ['Active source', diagnostics?.active_source_label],
    ['Pipeline', diagnostics?.pipeline_status],
    ['Decoder', diagnostics?.decode_mode],
    ['NVDEC H.265', diagnostics && (diagnostics.gstreamer_caps.nvh265dec ? 'Available' : 'Unavailable')],
    ['Model mode', diagnostics?.model_mode ?? stats.model_mode],
    ['GPU', diagnostics?.gpu_name],
    ['GPU memory', !diagnostics?.gpu_total_mb ? 'Unknown' : <>{diagnostics.gpu_stale && 'Last known · '}<AnimatedCounter value={diagnostics.gpu_vram_mb} grouping="indian" /> / <AnimatedCounter value={diagnostics.gpu_total_mb} grouping="indian" suffix=" MB" /></>],
  ];

  const trailingStatus: [string, ReactNode][] = [
    ['Stream subscribers', diagnostics ? <AnimatedCounter value={diagnostics.stream_subscribers} grouping="indian" /> : undefined],
    ['App version', diagnostics?.app_version ?? stats.app_version],
  ];

  return (
    <div className="space-y-5">
      <div className="grid gap-4 lg:grid-cols-2">
        <section aria-labelledby="camera-settings" className="console-panel min-w-0 p-4 sm:p-5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h2 id="camera-settings" className="flex items-center gap-2 text-lg font-bold"><Camera aria-hidden="true" className="size-5 text-blue-700" />Camera source</h2>
            <Button variant="secondary" size="sm" disabled={loadingCameras || Boolean(pending)} onClick={() => void fetchCameras(undefined, { promptAuth: true })}>
              <RefreshCw aria-hidden="true" className="size-4" />{loadingCameras ? 'Refreshing…' : 'Refresh sources'}
            </Button>
          </div>
          <form onSubmit={changeSource} className="mt-4 space-y-3">
            <div className="space-y-1">
              <label htmlFor="video-input-trigger" className="block text-sm font-semibold">
                Video input
              </label>
              <DropdownMenu>
                <DropdownMenuTrigger disabled={Boolean(pending) || !cameras.length}>
                  <Button
                    variant="outline"
                    size="md"
                    id="video-input-trigger"
                    disabled={Boolean(pending) || !cameras.length}
                    className="w-full justify-between rounded-[0.55rem] border-[#a9b9cc] bg-white px-2.5 text-left text-base font-normal hover:bg-white disabled:cursor-not-allowed disabled:opacity-55"
                  >
                    <span className={currentCamera ? 'truncate' : 'truncate text-slate-500'}>
                      {currentCamera ? currentCamera.name : 'Choose a source'}
                    </span>
                    <ChevronDown
                      aria-hidden="true"
                      className="size-4 shrink-0 text-slate-600 transition-transform [[data-state=open]>&]:rotate-180"
                    />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent className="min-w-64 max-w-[min(24rem,calc(100vw-2rem))]">
                  <DropdownMenuRadioGroup value={currentCameraId} onValueChange={setSelectedCamera}>
                    {cameras.map((camera) => (
                      <DropdownMenuRadioItem key={camera.id} value={camera.id} closeOnSelect>
                        <span className="truncate">{camera.name}</span>
                      </DropdownMenuRadioItem>
                    ))}
                  </DropdownMenuRadioGroup>
                </DropdownMenuContent>
              </DropdownMenu>
            </div>
            {cameraListError && <p role="alert" className="text-sm text-rose-800">{cameraListError}</p>}
            {!cameras.length && !loadingCameras && !cameraListError && <p className="text-sm text-slate-600">No camera sources found.</p>}
            <Button type="submit" variant="primary" size="md" disabled={Boolean(pending) || selectedCamera === undefined || String(activeCamera) === selectedCamera}>
              {pending === 'camera' ? 'Switching…' : 'Apply camera source'}
            </Button>
          </form>
          <div className="mt-4 border-t border-slate-200 pt-4">
            <label className="space-y-2 text-sm font-semibold">
              <span className="flex items-center gap-2"><Upload aria-hidden="true" className="size-4 text-blue-700" />Upload a conveyor test video</span>
              <input className="block w-full text-sm file:mr-2 file:rounded-md file:border file:border-slate-300 file:bg-white file:px-3 file:py-2 file:font-semibold" type="file" accept="video/*,.mkv" disabled={Boolean(pending)} onChange={upload} />
            </label>
            {pending === 'upload' && <p role="status" className="mt-2 text-sm">Uploading and activating video…</p>}
          </div>
          {cameraError && <p role="alert" className="mt-3 text-sm font-medium text-rose-800">{cameraError}</p>}
        </section>
        <form onSubmit={saveInspection} aria-labelledby="inspection-settings" className="console-panel min-w-0 p-4 sm:p-5">
          <h2 id="inspection-settings" className="text-lg font-bold">Inspection settings</h2>
          <fieldset className="mt-4 space-y-4" disabled={Boolean(pending) || confidenceValue == null || autoLogValue == null}>
            <label className="block space-y-2 text-sm font-semibold">
              <span className="flex justify-between gap-2">Confidence threshold <span>{confidenceValue == null ? '—' : <AnimatedCounter value={Math.round(confidenceValue * 100)} suffix="%" />}</span></span>
              <input className="block w-full accent-blue-700" type="range" min={0.1} max={0.9} step={0.05} value={confidenceValue ?? 0.4} onChange={(event) => setConfidence(Number(event.target.value))} />
            </label>
            <label className="flex items-start gap-3 rounded-lg border border-slate-200 bg-slate-50 p-3 text-sm">
              <input className="mt-1 size-4 accent-blue-700" type="checkbox" checked={autoLogValue ?? false} onChange={(event) => setAutoLog(event.target.checked)} />
              <span><span className="block font-bold">Automatically log inspected crates</span>Record each crate as it passes the inspection boundary.</span>
            </label>
            <label className="flex items-start gap-3 rounded-lg border border-slate-200 bg-slate-50 p-3 text-sm">
              <input className="mt-1 size-4 accent-blue-700" type="checkbox" checked={errorCorrectionValue} onChange={(event) => setErrorCorrection(event.target.checked)} />
              <span><span className="block font-bold">±1 Precision error correction</span>Pass crates within ±1 packet of target and lock passed crates early; uncheck for strict Pure Vision counting.</span>
            </label>
            {settingsError && <p role="alert" className="text-sm font-medium text-rose-800">{settingsError}</p>}
            <Button
              type="submit"
              variant="primary"
              size="md"
              disabled={
                confidenceValue === stats.confidence_threshold
                && autoLogValue === stats.auto_log_enabled
                && errorCorrectionValue === (stats.error_correction_enabled ?? true)
                && !settingsError
              }
            >
              <Save aria-hidden="true" className="size-4" />{pending === 'inspection' ? 'Saving…' : 'Save inspection settings'}
            </Button>
          </fieldset>
        </form>
      </div>
      <section aria-labelledby="diagnostics" className="console-panel p-4 sm:p-5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 id="diagnostics" className="flex items-center gap-2 text-lg font-bold"><Terminal aria-hidden="true" className="size-5 text-blue-700" />Pipeline diagnostics</h2>
          <Button type="button" variant="secondary" size="sm" disabled={loadingDiagnostics} onClick={() => void fetchDiagnostics(undefined, { promptAuth: true })}>
            <RefreshCw aria-hidden="true" className="size-4" />{loadingDiagnostics ? 'Refreshing…' : 'Refresh diagnostics'}
          </Button>
        </div>
        {diagnosticsError && <p role="alert" className="mt-2 text-sm text-rose-800">{diagnosticsError}</p>}
        <dl className="mt-4 grid grid-cols-2 gap-2 sm:grid-cols-3 xl:grid-cols-5">
          {leadingStatus.map(([label, value]) => (
            <div key={label} className="min-w-0 rounded-lg border border-slate-200 bg-slate-50 p-2.5">
              <dt className="text-sm text-slate-700">{label}</dt><dd className="break-words text-sm font-bold">{value ?? '—'}</dd>
            </div>
          ))}
          <LiveFrameDiagnostics statsStore={statsStore} live={live} />
          {trailingStatus.map(([label, value]) => (
            <div key={label} className="min-w-0 rounded-lg border border-slate-200 bg-slate-50 p-2.5">
              <dt className="text-sm text-slate-700">{label}</dt><dd className="break-words text-sm font-bold">{value ?? '—'}</dd>
            </div>
          ))}
        </dl>
        <details className="mt-4">
          <summary className="cursor-pointer py-2 text-sm font-bold">GStreamer logs</summary>
          <pre className="mt-2 max-h-52 overflow-auto whitespace-pre-wrap break-words rounded-lg bg-slate-950 p-3 text-sm text-slate-100">{diagnostics?.gstreamer_logs.join('\n') || (diagnostics ? 'No log entries.' : 'Logs unavailable.')}</pre>
        </details>
      </section>
    </div>
  );
});
