import { memo, useEffect, useRef, useState, type FormEvent, type ReactNode } from 'react';
import '../styles/settings.css';
import { Camera, ChevronRight, Monitor, RotateCw, SlidersHorizontal, RefreshCw, Save, Terminal, Upload } from 'lucide-react';
import { Button } from '@/components/motion/button/base';
import { AnimatedCounter } from '@/components/ui/animated-counter';
import { toast } from '@/lib/toast';
import { selectSettingsSlice, useStatsSelector, type StatsStore } from '../hooks/useSSE';
import { getJson, postForm, postJson, type MutationResult } from '../lib/api';
import type {
  CameraOption,
  DiagnosticsData,
  KioskDisplayStatus,
  KioskProbeResult,
  KioskRestartResult,
  ProductionStats,
} from '../types';

const KIOSK_REFRESH_INTERVAL_MS = 15_000;

function formatRelativeAge(ageMs: number): string {
  const secs = Math.max(0, Math.round(ageMs / 1000));
  if (secs < 5) return 'just now';
  if (secs < 60) return `${secs}s ago`;
  const mins = Math.round(secs / 60);
  if (mins < 60) return `${mins}m ago`;
  const hours = Math.round(mins / 60);
  return `${hours}h ago`;
}

function scopeLabel(scope: string): string {
  if (scope === 'lan') return 'LAN';
  if (scope === 'tailscale') return 'Tailscale';
  if (scope === 'loopback') return 'Local';
  return 'Remote';
}

function getLanKioskSummary(displays: KioskDisplayStatus[]) {
  const lan = displays.filter((d) => d.network_scope === 'lan');
  if (lan.some((d) => d.active)) {
    const activeCount = lan.filter((d) => d.active).length;
    return {
      tone: 'ok' as const,
      label: activeCount > 1 ? `LAN kiosk active (${activeCount})` : 'LAN kiosk active',
    };
  }
  if (lan.some((d) => d.online)) {
    return {
      tone: 'warn' as const,
      label: 'LAN kiosk online · Needs attention',
    };
  }
  if (lan.length > 0) {
    return {
      tone: 'offline' as const,
      label: 'LAN kiosk offline',
    };
  }
  return {
    tone: 'idle' as const,
    label: 'No LAN kiosk reporting',
  };
}

function getDisplayStateBadge(display: KioskDisplayStatus): { tone: 'ok' | 'warn' | 'offline'; label: string } {
  if (!display.online) return { tone: 'offline', label: 'Offline' };
  if (display.active) return { tone: 'ok', label: 'Active' };
  if (display.kiosk_locked) return { tone: 'warn', label: 'Locked' };
  if (!display.visible) return { tone: 'warn', label: 'Hidden tab' };
  if (!display.live) return { tone: 'warn', label: 'Stream delayed' };
  if (!display.camera_ok) return { tone: 'warn', label: 'Camera down' };
  return { tone: 'warn', label: 'Degraded' };
}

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
        <div key={label}>
          <dt>{label}</dt><dd>{value ?? '—'}</dd>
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
  const [kioskAction, setKioskAction] = useState<'probe' | 'restart' | null>(null);
  const [kioskProbe, setKioskProbe] = useState<KioskProbeResult | null>(null);
  const [kioskActionError, setKioskActionError] = useState('');
  const [selectedCamera, setSelectedCamera] = useState<string>();
  const [confidence, setConfidence] = useState<number>();
  const [autoLog, setAutoLog] = useState<boolean>();
  const [errorCorrection, setErrorCorrection] = useState<boolean>();
  const camerasSeqRef = useRef(0);
  const diagnosticsSeqRef = useRef(0);
  const authBlockedRef = useRef(false);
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
      if (!signal?.aborted && seq === diagnosticsSeqRef.current) {
        authBlockedRef.current = false;
        setDiagnostics(data);
      }
    } catch (error) {
      if (!signal?.aborted && seq === diagnosticsSeqRef.current) {
        const status = (error as { status?: number } | undefined)?.status;
        if (status === 401) {
          authBlockedRef.current = true;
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
        authBlockedRef.current = true;
        camerasSeqRef.current++;
        diagnosticsSeqRef.current++;
        setCameras([]);
        setLoadingCameras(false);
        setCameraListError('Operator authentication required to view camera sources.');
        setDiagnostics(null);
        setLoadingDiagnostics(false);
        setDiagnosticsError('Operator authentication required to view pipeline diagnostics.');
        setKioskProbe(null);
        setKioskActionError('');
        return;
      }
      authBlockedRef.current = false;
      void fetchCameras(controller.signal, { promptAuth: false });
      void fetchDiagnostics(controller.signal, { promptAuth: false });
    };
    window.addEventListener('aavin-auth-changed', onAuthChanged);
    const pollId = window.setInterval(() => {
      if (!authBlockedRef.current && document.visibilityState === 'visible') {
        void fetchDiagnostics(controller.signal, { promptAuth: false });
      }
    }, KIOSK_REFRESH_INTERVAL_MS);
    return () => {
      window.clearInterval(pollId);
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

  const kioskDisplays = diagnostics?.kiosk_displays ?? [];
  const lanSummary = getLanKioskSummary(kioskDisplays);
  const kioskControlConfigured = Boolean(diagnostics?.kiosk_control_configured);
  const kioskTargetHost = diagnostics?.kiosk_target_host;
  const dirty = confidenceValue !== stats.confidence_threshold
    || autoLogValue !== stats.auto_log_enabled
    || errorCorrectionValue !== (stats.error_correction_enabled ?? true);

  async function handleProbeKiosk() {
    if (kioskAction) return;
    setKioskAction('probe');
    setKioskActionError('');
    try {
      const res = await getJson<KioskProbeResult>('/api/kiosk/probe', {
        method: 'POST',
        cache: 'no-store',
        promptAuthOn401: true,
      });
      setKioskProbe(res);
    } catch (error) {
      setKioskProbe(null);
      setKioskActionError(error instanceof Error ? error.message : 'Unable to check LAN kiosk.');
    } finally {
      setKioskAction(null);
    }
  }

  async function handleRestartKiosk() {
    if (kioskAction) return;
    setKioskAction('restart');
    setKioskActionError('');
    const toastId = toast.loading(kioskTargetHost ? `Reopening kiosk on ${kioskTargetHost}…` : 'Reopening LAN kiosk…');
    try {
      const res = await postJson<KioskRestartResult>('/api/kiosk/restart');
      toast.success(res.message || 'Kiosk reopened.', { id: toastId, duration: 4500 });
      setKioskProbe(null);
      window.setTimeout(() => {
        void fetchDiagnostics(undefined, { promptAuth: false });
      }, 3500);
    } catch (error) {
      const message = error instanceof Error ? error.message : 'Unable to reopen LAN kiosk.';
      toast.error(message, { id: toastId, duration: 6000 });
      setKioskActionError(message);
    } finally {
      setKioskAction(null);
    }
  }
  const cameraChanged = selectedCamera !== undefined && String(activeCamera) !== selectedCamera;
  const inspectionUnavailable = confidenceValue == null || autoLogValue == null;

  function discardChanges() {
    setConfidence(undefined);
    setAutoLog(undefined);
    setErrorCorrection(undefined);
    setSettingsError('');
  }

  return (
    <div className="settings-grid">
      <section aria-labelledby="camera-settings" className="console-panel">
        <div className="panel-heading">
          <h2 id="camera-settings"><Camera aria-hidden="true" />Camera source</h2>
          <Button variant="ghost" size="sm" disabled={loadingCameras || Boolean(pending)} onClick={() => void fetchCameras(undefined, { promptAuth: true })}>
            <RefreshCw aria-hidden="true" size={15} className={loadingCameras ? 'animate-spin' : ''} />
            <span>{loadingCameras ? 'Refreshing…' : 'Refresh sources'}</span>
          </Button>
        </div>
        <form onSubmit={changeSource} className="settings-body">
          <label htmlFor="video-input-trigger">Video input</label>
          <select id="video-input-trigger" className="console-input" value={currentCamera ? currentCameraId : ''}
            disabled={Boolean(pending) || !cameras.length} onChange={event => setSelectedCamera(event.target.value)}>
            <option value="" disabled>Choose a source</option>
            {cameras.map(camera => <option key={camera.id} value={camera.id}>{camera.name}{camera.active ? ' (active)' : ''}</option>)}
          </select>
          {cameraListError && <p role="alert" className="field-error">{cameraListError}</p>}
          {!cameras.length && !loadingCameras && !cameraListError && <p>No camera sources found.</p>}
          <Button type="submit" variant="primary" disabled={Boolean(pending) || !currentCamera || !cameraChanged}>
            {pending === 'camera' ? 'Switching…' : 'Apply camera source'}
          </Button>
        </form>
        <div className="video-upload">
          <Upload size={20} aria-hidden="true" />
          <strong>Upload a conveyor test video</strong>
          <p id="upload-help">The video replaces the active camera feed as soon as the upload finishes.</p>
          <label className="control control-secondary control-sm">
            {pending === 'upload' ? 'Uploading and activating video…' : 'Choose video'}
            <input type="file" accept="video/*,.mkv" aria-label="Upload a conveyor test video" aria-describedby="upload-help" disabled={Boolean(pending)} onChange={upload} />
          </label>
        </div>
        {cameraError && <p role="alert" className="field-error mx-5 mb-4">{cameraError}</p>}
      </section>
      <form onSubmit={saveInspection} aria-labelledby="inspection-settings" className="console-panel flex flex-col">
        <div className="panel-heading">
          <h2 id="inspection-settings"><SlidersHorizontal aria-hidden="true" />Inspection settings</h2>
          <span role="status" className="draft-status">{dirty && 'Unsaved changes'}</span>
        </div>
        <fieldset className="settings-body grow" disabled={Boolean(pending) || inspectionUnavailable}>
          <div>
            <div className="flex items-center justify-between gap-3">
              <label htmlFor="confidence">Confidence threshold</label>
              <span className="threshold-value">{confidenceValue == null ? '—' : Math.round(confidenceValue * 100) + '%'}</span>
            </div>
            <input id="confidence" type="range" min={0.1} max={0.9} step={0.05} value={confidenceValue ?? 0.4}
              aria-valuetext={confidenceValue == null ? 'Unavailable' : Math.round(confidenceValue * 100) + '%'}
              style={{ backgroundSize: (confidenceValue == null ? 0 : (confidenceValue - .1) * 125) + '% 5px, 100% 5px' }}
              onChange={event => setConfidence(Number(event.target.value))} />
            <p aria-hidden="true" className="flex justify-between"><span>10%</span><span>90%</span></p>
          </div>
          <label className="setting-option">
            <span>Automatically log inspected crates<small>Record each crate as it crosses the inspection boundary.</small></span>
            <input type="checkbox" checked={autoLogValue ?? false} onChange={event => setAutoLog(event.target.checked)} />
          </label>
          <label className="setting-option">
            <span>±1 Precision error correction<small>Pass and lock crates within one pouch of the target. Turn off for strict Pure Vision counting.</small></span>
            <input type="checkbox" checked={errorCorrectionValue} onChange={event => setErrorCorrection(event.target.checked)} />
          </label>
          {inspectionUnavailable && <p role="status">Waiting for inspection settings…</p>}
          {settingsError && <p role="alert" className="field-error">{settingsError}</p>}
        </fieldset>
        <div className="dialog-actions">
          {(dirty || settingsError) && <Button type="button" disabled={Boolean(pending)} variant="ghost" onClick={discardChanges}>Discard changes</Button>}
          <Button type="submit" variant="primary" disabled={Boolean(pending) || inspectionUnavailable || (!dirty && !settingsError)}>
            <Save aria-hidden="true" size={16} />{pending === 'inspection' ? 'Saving…' : 'Save inspection settings'}
          </Button>
        </div>
      </form>
      <section aria-labelledby="kiosk-monitor" className="console-panel col-span-full">
        <div className="panel-heading">
          <h2 id="kiosk-monitor"><Monitor aria-hidden="true" />Kiosk display monitor</h2>
          <div className="flex flex-wrap items-center gap-2">
            {diagnostics && (
              <span role="status" className="kiosk-monitor-badge" data-tone={lanSummary.tone}>
                {lanSummary.label}
              </span>
            )}
            <Button
              type="button"
              variant="secondary"
              size="sm"
              disabled={!kioskControlConfigured || Boolean(kioskAction)}
              onClick={() => void handleProbeKiosk()}
            >
              <Monitor aria-hidden="true" size={15} />
              <span>{kioskAction === 'probe' ? 'Checking…' : 'Check LAN kiosk'}</span>
            </Button>
            <Button
              type="button"
              variant="primary"
              size="sm"
              disabled={!kioskControlConfigured || Boolean(kioskAction)}
              onClick={() => void handleRestartKiosk()}
            >
              <RotateCw aria-hidden="true" size={15} className={kioskAction === 'restart' ? 'animate-spin' : ''} />
              <span>{kioskAction === 'restart' ? 'Reopening…' : 'Reopen kiosk'}</span>
            </Button>
            <Button type="button" variant="ghost" size="sm" disabled={loadingDiagnostics} onClick={() => void fetchDiagnostics(undefined, { promptAuth: true })}>
              <RefreshCw aria-hidden="true" size={15} className={loadingDiagnostics ? 'animate-spin' : ''} />
              <span>{loadingDiagnostics ? 'Refreshing…' : 'Refresh'}</span>
            </Button>
          </div>
        </div>
        <div className="kiosk-monitor-body">
          {diagnostics && !kioskControlConfigured && (
            <p className="kiosk-monitor-empty">
              Remote kiosk control is disabled until <code>AAVIN_KIOSK_SSH_HOST</code>, <code>AAVIN_KIOSK_SSH_USER</code>, and <code>AAVIN_KIOSK_URL</code> are configured on the server.
            </p>
          )}
          {kioskActionError && <p role="alert" className="field-error">{kioskActionError}</p>}
          {kioskProbe && (
            <div className="kiosk-probe-result" role="status">
              <div className="kiosk-probe-main">
                <strong>Remote check{kioskProbe.target_host ? ` (${kioskProbe.target_host})` : ''}:</strong>{' '}
                <span>{kioskProbe.message}</span>
              </div>
              {kioskProbe.configured && (
                <div className="kiosk-display-chips" aria-label="Remote kiosk checks">
                  <span data-ok={kioskProbe.host_reachable}>{kioskProbe.host_reachable ? 'Host reachable' : 'Host unreachable'}</span>
                  <span data-ok={kioskProbe.ssh_ok}>{kioskProbe.ssh_ok ? 'SSH OK' : 'SSH failed'}</span>
                  {kioskProbe.ssh_ok && (
                    <>
                      <span data-ok={kioskProbe.display_open}>{kioskProbe.display_open ? 'Display :0 open' : 'Display :0 closed'}</span>
                      <span data-ok={kioskProbe.chromium_running}>{kioskProbe.chromium_running ? `Chromium running (${kioskProbe.tab_count} tab${kioskProbe.tab_count === 1 ? '' : 's'})` : 'Chromium stopped'}</span>
                      <span data-ok={kioskProbe.server_reachable_from_kiosk}>{kioskProbe.server_reachable_from_kiosk ? 'Server reachable' : 'Server unreachable'}</span>
                    </>
                  )}
                </div>
              )}
            </div>
          )}
          {!diagnostics && diagnosticsError ? (
            <p className="kiosk-monitor-empty">Kiosk display status unavailable while diagnostics cannot be loaded.</p>
          ) : !diagnostics && loadingDiagnostics ? (
            <p className="kiosk-monitor-empty">Checking kiosk display heartbeats…</p>
          ) : kioskDisplays.length === 0 ? (
            <p className="kiosk-monitor-empty">
              No kiosk browser has sent a heartbeat since the server started. Open <code>/monitor</code> on the plant-floor computer to begin monitoring.
            </p>
          ) : (
            <ul className="kiosk-display-list" aria-label="Reporting kiosk displays">
              {kioskDisplays.map((display) => {
                const stateBadge = getDisplayStateBadge(display);
                return (
                  <li key={display.client_id} className="kiosk-display-row">
                    <div className="kiosk-display-main">
                      <span className="kiosk-monitor-badge" data-tone={stateBadge.tone}>{stateBadge.label}</span>
                      <span className="kiosk-scope-pill" data-scope={display.network_scope}>{scopeLabel(display.network_scope)}</span>
                      <span className="kiosk-display-ip">{display.client_ip}</span>
                      <span className="kiosk-display-id">{display.client_id.slice(0, 14)}</span>
                      <span className="kiosk-display-age">Last seen {formatRelativeAge(display.last_seen_age_ms)}</span>
                    </div>
                    <div className="kiosk-display-chips" aria-label="Display checks">
                      <span data-ok={display.visible}>{display.visible ? 'Visible' : 'Hidden'}</span>
                      <span data-ok={display.fullscreen}>{display.fullscreen ? 'Fullscreen' : 'Windowed'}</span>
                      <span data-ok={display.live}>{display.live ? 'Live data' : 'Data delayed'}</span>
                      <span data-ok={display.camera_ok}>{display.camera_ok ? 'Camera OK' : 'Camera down'}</span>
                      <span data-ok={!display.kiosk_locked}>{display.kiosk_locked ? 'Auth locked' : 'Showing kiosk'}</span>
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      </section>
      <section aria-labelledby="diagnostics" className="console-panel col-span-full">
        <div className="panel-heading">
          <h2 id="diagnostics"><Terminal aria-hidden="true" />Pipeline diagnostics</h2>
          <Button type="button" variant="ghost" size="sm" disabled={loadingDiagnostics} onClick={() => void fetchDiagnostics(undefined, { promptAuth: true })}>
            <RefreshCw aria-hidden="true" size={15} className={loadingDiagnostics ? 'animate-spin' : ''} />
            <span>{loadingDiagnostics ? 'Refreshing…' : 'Refresh diagnostics'}</span>
          </Button>
        </div>
        {diagnosticsError && <p role="alert" className="field-error mx-5 mt-4">{diagnosticsError}</p>}
        <dl className="diagnostic-metrics"><LiveFrameDiagnostics statsStore={statsStore} live={live} /></dl>
        <dl className="diagnostic-list">
          {[...leadingStatus, ...trailingStatus].map(([label, value]) => (
            <div key={label}><dt>{label}</dt><dd>{value ?? '—'}</dd></div>
          ))}
        </dl>
        <details className="pipeline-logs">
          <summary><ChevronRight aria-hidden="true" size={16} />GStreamer logs</summary>
          <pre>{diagnostics?.gstreamer_logs.join('\n') || (diagnostics ? 'No log entries.' : 'Logs unavailable.')}</pre>
        </details>
      </section>
    </div>
  );
});
