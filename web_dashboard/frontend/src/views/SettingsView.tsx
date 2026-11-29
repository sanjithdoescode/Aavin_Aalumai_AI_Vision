import { useEffect, useState, type FormEvent } from 'react';
import { Camera, RefreshCw, Save, Terminal, Upload } from 'lucide-react';
import { toast } from '@/components/ui/toast';
import { getJson, postForm, type MutationResult } from '../lib/api';
import { count, volume } from '../lib/format';
import type { CameraOption, DiagnosticsData, ProductionStats } from '../types';

type Settings = { confidence_threshold?: number; auto_log_enabled?: boolean; camera_index?: string | number };

export function SettingsView({ stats, live, onUpdateSettings }: {
  stats: ProductionStats | null;
  live: boolean;
  onUpdateSettings: (settings: Settings) => Promise<MutationResult>;
}) {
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
  const activeCamera = cameras.find((camera) => camera.active)?.id ?? stats?.camera_index;
  const confidenceValue = confidence ?? stats?.confidence_threshold;
  const autoLogValue = autoLog ?? stats?.auto_log_enabled;
  const frame = live ? stats?.current_frame : undefined;

  async function fetchCameras(signal?: AbortSignal) {
    setLoadingCameras(true);
    setCameraListError('');
    try {
      const list = await getJson<CameraOption[]>('/api/cameras', { signal });
      if (!signal?.aborted) setCameras(list);
    } catch {
      if (!signal?.aborted) setCameraListError('Unable to refresh camera sources.');
    } finally {
      if (!signal?.aborted) setLoadingCameras(false);
    }
  }

  async function fetchDiagnostics(signal?: AbortSignal) {
    setLoadingDiagnostics(true);
    setDiagnosticsError('');
    try {
      const data = await getJson<DiagnosticsData>('/api/v1/diagnostics', { signal });
      if (!signal?.aborted) setDiagnostics(data);
    } catch {
      if (!signal?.aborted) setDiagnosticsError('Unable to refresh diagnostics.');
    } finally {
      if (!signal?.aborted) setLoadingDiagnostics(false);
    }
  }

  useEffect(() => {
    const controller = new AbortController();
    void fetchCameras(controller.signal);
    void fetchDiagnostics(controller.signal);
    return () => controller.abort();
  }, []);

  useEffect(() => {
    if (confidence !== undefined && confidence === stats?.confidence_threshold) setConfidence(undefined);
    if (autoLog !== undefined && autoLog === stats?.auto_log_enabled) setAutoLog(undefined);
  }, [confidence, autoLog, stats?.confidence_threshold, stats?.auto_log_enabled]);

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
    const result = await onUpdateSettings({ confidence_threshold: confidence, auto_log_enabled: autoLog });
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

  const status = [
    ['Active source', diagnostics?.active_source_label],
    ['Pipeline', diagnostics?.pipeline_status],
    ['Decoder', diagnostics?.decode_mode],
    ['NVDEC H.265', diagnostics && (diagnostics.gstreamer_caps.nvh265dec ? 'Available' : 'Unavailable')],
    ['CPU H.265 fallback', diagnostics && (diagnostics.gstreamer_caps.avdec_h265 ? 'Available' : 'Unavailable')],
    ['Model mode', diagnostics?.model_mode ?? stats?.model_mode],
    ['GPU', diagnostics?.gpu_name],
    ['GPU memory', diagnostics && `${count(diagnostics.gpu_vram_mb)} / ${count(diagnostics.gpu_total_mb)} MB`],
    ['Capture', frame && `${volume(frame.capture_fps)} fps`],
    ['Inference', frame && `${volume(frame.inference_fps ?? frame.fps)} fps`],
    ['Stream', frame && `${volume(frame.stream_fps)} fps`],
    ['Frame age', frame && `${volume(frame.frame_age_ms)} ms`],
    ['Inference latency', frame && `${volume(frame.latency_ms)} ms`],
    ['Stream subscribers', count(diagnostics?.stream_subscribers)],
    ['App version', diagnostics?.app_version ?? stats?.app_version],
  ];

  return (
    <div className="space-y-5">
      <div className="grid gap-4 lg:grid-cols-2">
        <section aria-labelledby="camera-settings" className="console-panel min-w-0 p-4 sm:p-5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h2 id="camera-settings" className="flex items-center gap-2 text-lg font-bold"><Camera aria-hidden="true" className="size-5 text-blue-700" />Camera source</h2>
            <button type="button" className="console-button" disabled={loadingCameras || Boolean(pending)} onClick={() => void fetchCameras()}>
              <RefreshCw aria-hidden="true" className="size-4" />{loadingCameras ? 'Refreshing…' : 'Refresh sources'}
            </button>
          </div>
          <form onSubmit={changeSource} className="mt-4 space-y-3">
            <label className="block space-y-1 text-sm font-semibold">
              <span>Video input</span>
              <select className="console-input" value={selectedCamera ?? activeCamera ?? ''} disabled={Boolean(pending) || !cameras.length} onChange={(event) => setSelectedCamera(event.target.value)}>
                <option value="" disabled>Choose a source</option>
                {cameras.map((camera) => <option key={camera.id} value={camera.id}>{camera.name}</option>)}
              </select>
            </label>
            {cameraListError && <p role="alert" className="text-sm text-rose-800">{cameraListError}</p>}
            {!cameras.length && !loadingCameras && !cameraListError && <p className="text-sm text-slate-600">No camera sources found.</p>}
            <button className="console-button console-primary" disabled={Boolean(pending) || selectedCamera === undefined || String(activeCamera) === selectedCamera}>
              {pending === 'camera' ? 'Switching…' : 'Apply camera source'}
            </button>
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
              <span className="flex justify-between gap-2">Confidence threshold <span>{confidenceValue == null ? '—' : `${Math.round(confidenceValue * 100)}%`}</span></span>
              <input className="block w-full accent-blue-700" type="range" min={0.1} max={0.9} step={0.05} value={confidenceValue ?? 0.4} onChange={(event) => setConfidence(Number(event.target.value))} />
            </label>
            <label className="flex items-start gap-3 rounded-lg border border-slate-200 bg-slate-50 p-3 text-sm">
              <input className="mt-1 size-4 accent-blue-700" type="checkbox" checked={autoLogValue ?? false} onChange={(event) => setAutoLog(event.target.checked)} />
              <span><span className="block font-bold">Automatically log inspected crates</span>Record each crate as it passes the inspection boundary.</span>
            </label>
            {settingsError && <p role="alert" className="text-sm font-medium text-rose-800">{settingsError}</p>}
            <button className="console-button console-primary" disabled={confidenceValue === stats?.confidence_threshold && autoLogValue === stats?.auto_log_enabled && !settingsError}>
              <Save aria-hidden="true" className="size-4" />{pending === 'inspection' ? 'Saving…' : 'Save inspection settings'}
            </button>
          </fieldset>
        </form>
      </div>
      <section aria-labelledby="diagnostics" className="console-panel p-4 sm:p-5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 id="diagnostics" className="flex items-center gap-2 text-lg font-bold"><Terminal aria-hidden="true" className="size-5 text-blue-700" />Pipeline diagnostics</h2>
          <button type="button" className="console-button" disabled={loadingDiagnostics} onClick={() => void fetchDiagnostics()}>
            <RefreshCw aria-hidden="true" className="size-4" />{loadingDiagnostics ? 'Refreshing…' : 'Refresh diagnostics'}
          </button>
        </div>
        {diagnosticsError && <p role="alert" className="mt-2 text-sm text-rose-800">{diagnosticsError}</p>}
        <dl className="mt-4 grid grid-cols-2 gap-2 sm:grid-cols-3 xl:grid-cols-5">
          {status.map(([label, value]) => (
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
}
