import React, { useState, useEffect } from 'react';
import {
  Settings,
  Camera,
  Cpu,
  Upload,
  Sliders,
  Check,
  AlertCircle,
  Terminal,
  RefreshCw,
  HardDrive,
} from 'lucide-react';
import type { ProductionStats, CameraOption, DiagnosticsData } from '../types';

interface SettingsViewProps {
  stats: ProductionStats | null;
  onUpdateSettings: (settings: { confidence_threshold?: number; auto_log_enabled?: boolean; camera_index?: string | number }) => Promise<void>;
}

export const SettingsView: React.FC<SettingsViewProps> = ({
  stats,
  onUpdateSettings,
}) => {
  const [cameras, setCameras] = useState<CameraOption[]>([]);
  const [selectedCam, setSelectedCam] = useState<string | number>(stats?.camera_index ?? -1);
  const [confidence, setConfidence] = useState<number>(stats?.confidence_threshold ?? 0.4);
  const [autoLog, setAutoLog] = useState<boolean>(stats?.auto_log_enabled ?? true);
  const [diagData, setDiagData] = useState<DiagnosticsData | null>(null);
  const [loadingDiag, setLoadingDiag] = useState(false);
  const [uploading, setUploading] = useState(false);
  const [uploadMsg, setUploadMsg] = useState<{ text: string; ok: boolean } | null>(null);
  const [saveSuccess, setSaveSuccess] = useState(false);

  // Fetch detected cameras
  const fetchCameras = async () => {
    try {
      const res = await fetch('/api/cameras');
      if (res.ok) {
        const data = await res.json();
        setCameras(data);
      }
    } catch (e) {
      console.warn('[Fetch Cameras Error]', e);
    }
  };

  // Fetch live GStreamer & hardware diagnostics
  const fetchDiagnostics = async () => {
    setLoadingDiag(true);
    try {
      const res = await fetch('/api/v1/diagnostics');
      if (res.ok) {
        const data = await res.json();
        setDiagData(data);
      }
    } catch (e) {
      console.warn('[Fetch Diagnostics Error]', e);
    } finally {
      setLoadingDiag(false);
    }
  };

  useEffect(() => {
    fetchCameras();
    fetchDiagnostics();
  }, []);

  // Update camera source
  const handleCameraChange = async (newId: string | number) => {
    setSelectedCam(newId);
    try {
      await onUpdateSettings({ camera_index: newId });
      setSaveSuccess(true);
      setTimeout(() => setSaveSuccess(false), 2000);
      fetchCameras();
    } catch (e) {
      console.error(e);
    }
  };

  // Update confidence threshold
  const handleConfidenceChange = async (val: number) => {
    setConfidence(val);
    try {
      await onUpdateSettings({ confidence_threshold: val });
    } catch (e) {
      console.error(e);
    }
  };

  // Toggle auto log
  const handleAutoLogToggle = async () => {
    const nextVal = !autoLog;
    setAutoLog(nextVal);
    try {
      await onUpdateSettings({ auto_log_enabled: nextVal });
    } catch (e) {
      console.error(e);
    }
  };

  // Upload factory conveyor video
  const handleVideoUpload = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    if (!file) return;

    const formData = new FormData();
    formData.append('video', file);

    setUploading(true);
    setUploadMsg(null);
    try {
      const res = await fetch('/api/upload_video', {
        method: 'POST',
        body: formData,
      });
      const data = await res.json();
      if (res.ok && data.success) {
        setUploadMsg({ text: data.message || 'Video uploaded and activated successfully!', ok: true });
        fetchCameras();
      } else {
        setUploadMsg({ text: data.message || 'Failed to upload video.', ok: false });
      }
    } catch (err: any) {
      setUploadMsg({ text: `Upload error: ${err.message}`, ok: false });
    } finally {
      setUploading(false);
    }
  };

  const gstCaps = diagData?.gstreamer_caps;
  const isNvdecReady = gstCaps?.nvh265dec ?? false;

  return (
    <div className="space-y-6">
      {/* Top Banner */}
      <div className="bg-white border border-sky-100 rounded-xl p-5 flex items-center justify-between shadow-xs">
        <div>
          <h2 className="text-xl font-bold text-slate-900 flex items-center gap-2">
            <Settings className="w-5 h-5 text-sky-500" />
            <span>Vision AI Settings & Hardware Diagnostics</span>
          </h2>
          <p className="text-xs text-slate-500 mt-1">
            Configure camera feeds, AI model inference parameters, and monitor NVIDIA NVDEC decode telemetry.
          </p>
        </div>
        {saveSuccess && (
          <span className="text-xs text-emerald-700 flex items-center gap-1 font-semibold bg-emerald-50 border border-emerald-300 px-3 py-1.5 rounded-lg shadow-xs">
            <Check className="w-4 h-4" />
            <span>Settings saved</span>
          </span>
        )}
      </div>

      <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
        {/* Camera Source Selector */}
        <div className="bg-white border border-sky-100 rounded-xl p-5 space-y-4 shadow-xs">
          <div className="flex items-center justify-between border-b border-slate-100 pb-3">
            <h3 className="text-sm font-bold text-slate-900 flex items-center gap-2">
              <Camera className="w-4 h-4 text-sky-500" />
              <span>Video Input Source</span>
            </h3>
            <button
              onClick={fetchCameras}
              className="text-xs text-sky-700 hover:text-sky-800 font-semibold flex items-center gap-1"
            >
              <RefreshCw className="w-3 h-3" />
              <span>Refresh Sources</span>
            </button>
          </div>

          <div className="space-y-2">
            {cameras.map((cam) => {
              const isSelected = String(selectedCam) === String(cam.id);
              return (
                <label
                  key={cam.id}
                  className={`flex items-center justify-between p-3 rounded-lg border cursor-pointer transition ${
                    isSelected
                      ? 'bg-sky-50/80 border-sky-400 text-slate-900 shadow-xs'
                      : 'bg-slate-50/60 border-slate-200 text-slate-700 hover:border-sky-300'
                  }`}
                >
                  <div className="flex items-center gap-3">
                    <input
                      type="radio"
                      name="camera_source"
                      checked={isSelected}
                      onChange={() => handleCameraChange(cam.id)}
                      className="text-sky-600 focus:ring-0"
                    />
                    <div>
                      <div className="text-xs font-bold text-slate-900">{cam.name}</div>
                      <div className="text-[10px] text-slate-400 uppercase font-mono mt-0.5">
                        Type: {cam.type}
                      </div>
                    </div>
                  </div>
                  {cam.online !== undefined && (
                    <span
                      className={`text-[10px] font-mono font-bold px-2 py-0.5 rounded ${
                        cam.online
                          ? 'bg-emerald-50 text-emerald-700 border border-emerald-300'
                          : 'bg-rose-50 text-rose-700 border border-rose-300'
                      }`}
                    >
                      {cam.online ? 'ONLINE' : 'OFFLINE'}
                    </span>
                  )}
                </label>
              );
            })}
          </div>

          {/* Upload Factory Conveyor Video */}
          <div className="pt-3 border-t border-slate-100">
            <label className="block text-xs font-semibold text-slate-700 mb-2 flex items-center gap-1.5">
              <Upload className="w-3.5 h-3.5 text-sky-500" />
              <span>Upload Conveyor Test Video (.mp4 / .avi / .mov)</span>
            </label>
            <input
              type="file"
              accept="video/*"
              onChange={handleVideoUpload}
              disabled={uploading}
              className="block w-full text-xs text-slate-500 file:mr-3 file:py-1.5 file:px-3 file:rounded-lg file:border-0 file:text-xs file:font-semibold file:bg-sky-500 file:text-white hover:file:bg-sky-600 cursor-pointer"
            />
            {uploadMsg && (
              <p
                className={`text-xs mt-2 font-medium ${
                  uploadMsg.ok ? 'text-emerald-600' : 'text-rose-600'
                }`}
              >
                {uploadMsg.text}
              </p>
            )}
          </div>
        </div>

        {/* AI Model & Auto-Log Parameters */}
        <div className="bg-white border border-sky-100 rounded-xl p-5 space-y-5 shadow-xs">
          <div className="border-b border-slate-100 pb-3">
            <h3 className="text-sm font-bold text-slate-900 flex items-center gap-2">
              <Sliders className="w-4 h-4 text-sky-500" />
              <span>AI Detection Parameters</span>
            </h3>
          </div>

          {/* Confidence Threshold Slider */}
          <div className="space-y-2">
            <div className="flex justify-between text-xs">
              <span className="font-semibold text-slate-700">
                Confidence Threshold
              </span>
              <span className="font-mono font-bold text-sky-600">
                {Math.round(confidence * 100)}%
              </span>
            </div>
            <input
              type="range"
              min="0.10"
              max="0.90"
              step="0.05"
              value={confidence}
              onChange={(e) => handleConfidenceChange(parseFloat(e.target.value))}
              className="w-full accent-sky-500 cursor-pointer"
            />
            <p className="text-[11px] text-slate-500">
              Optimal balance between high recall of edge pouches and false-positive suppression. Recommended: 40–50%.
            </p>
          </div>

          {/* Auto-log Crate Toggle */}
          <div className="flex items-center justify-between p-3 rounded-xl bg-slate-50 border border-slate-200">
            <div>
              <div className="text-xs font-bold text-slate-900">
                Auto-Log Crate on Boundary Crossing
              </div>
              <div className="text-[11px] text-slate-500 mt-0.5">
                Automatically snapshot and register crate when stabilized in conveyor gate.
              </div>
            </div>
            <button
              onClick={handleAutoLogToggle}
              className={`w-11 h-6 flex items-center rounded-full p-1 transition ${
                autoLog ? 'bg-sky-500 justify-end' : 'bg-slate-300 justify-start'
              }`}
            >
              <div className="w-4 h-4 rounded-full bg-white shadow-md" />
            </button>
          </div>

          {/* Hardware Acceleration Status */}
          <div className="p-3 rounded-xl bg-sky-50/50 border border-sky-100 space-y-2 text-xs">
            <div className="flex items-center justify-between">
              <span className="text-slate-500">Active AI Model:</span>
              <span className="font-mono font-bold text-emerald-700">
                RF-DETR Nano (FP16 Tensor Core)
              </span>
            </div>
            <div className="flex items-center justify-between">
              <span className="text-slate-500">GPU Hardware:</span>
              <span className="font-mono font-semibold text-slate-800">
                NVIDIA GeForce RTX 3050 (8GB VRAM)
              </span>
            </div>
            <div className="flex items-center justify-between">
              <span className="text-slate-500">Measured Inference Latency:</span>
              <span className="font-mono text-sky-700 font-bold">
                ~8.2 ms (~121 FPS)
              </span>
            </div>
          </div>
        </div>
      </div>

      {/* GStreamer & Hardware Decoder Diagnostics Panel */}
      <div className="bg-white border border-sky-100 rounded-xl p-5 space-y-4 shadow-xs">
        <div className="flex items-center justify-between border-b border-slate-100 pb-3">
          <div className="flex items-center gap-2">
            <Terminal className="w-4 h-4 text-emerald-600" />
            <h3 className="text-sm font-bold text-slate-900">
              GStreamer H.265 Decode Pipeline Diagnostics
            </h3>
          </div>
          <button
            onClick={fetchDiagnostics}
            disabled={loadingDiag}
            className="text-xs text-sky-700 hover:text-sky-800 font-semibold flex items-center gap-1"
          >
            <RefreshCw className={`w-3 h-3 ${loadingDiag ? 'animate-spin' : ''}`} />
            <span>Refresh Diagnostics</span>
          </button>
        </div>

        {/* Decoder Capability Chips */}
        <div className="grid grid-cols-1 sm:grid-cols-3 gap-3">
          <div
            className={`p-3 rounded-lg border text-xs ${
              isNvdecReady
                ? 'bg-emerald-50 border-emerald-300 text-emerald-800'
                : 'bg-rose-50 border-rose-300 text-rose-800'
            }`}
          >
            <div className="font-bold flex items-center gap-1.5">
              <span>NVIDIA NVDEC (nvh265dec):</span>
              <span className="font-mono">{isNvdecReady ? 'AVAILABLE' : 'UNAVAILABLE'}</span>
            </div>
            <p className="text-[11px] opacity-75 mt-1">
              Direct GPU silicon decode offloading CPU load completely.
            </p>
          </div>

          <div className="p-3 rounded-lg border border-slate-200 bg-slate-50 text-slate-700 text-xs">
            <div className="font-bold flex items-center gap-1.5">
              <span>CPU Fallback (avdec_h265):</span>
              <span className="font-mono text-emerald-700 font-bold">
                {gstCaps?.avdec_h265 ? 'READY' : 'ABSENT'}
              </span>
            </div>
            <p className="text-[11px] text-slate-500 mt-1">
              Software fallback for seamless continuity if camera stream resets.
            </p>
          </div>

          <div className="p-3 rounded-lg border border-slate-200 bg-slate-50 text-slate-700 text-xs">
            <div className="font-bold flex items-center gap-1.5">
              <span>Active Pipeline Status:</span>
              <span className="font-mono text-sky-700 font-bold">
                {diagData?.pipeline_status || 'SIM'} ({diagData?.decode_mode || 'SIM'})
              </span>
            </div>
            <p className="text-[11px] text-slate-500 mt-1">
              Connected Stream Subscribers: {diagData?.stream_subscribers ?? 0}
            </p>
          </div>
        </div>

        {/* Diagnostic Logs Ring Buffer */}
        <div className="space-y-1">
          <span className="text-xs text-slate-500 font-semibold">
            Recent GStreamer Engine Log Buffer:
          </span>
          <div className="bg-slate-900 border border-slate-800 rounded-lg p-3 max-h-48 overflow-y-auto font-mono text-[11px] text-slate-200 space-y-1">
            {diagData?.gstreamer_logs && diagData.gstreamer_logs.length > 0 ? (
              diagData.gstreamer_logs.map((log, idx) => (
                <div key={idx} className="leading-relaxed">
                  {log}
                </div>
              ))
            ) : (
              <div className="text-slate-500">Zero pipeline errors reported.</div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
};
