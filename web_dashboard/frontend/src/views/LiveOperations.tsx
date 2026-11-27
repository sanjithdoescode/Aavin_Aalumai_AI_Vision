import React, { useState } from 'react';
import {
  Camera,
  AlertOctagon,
  CheckCircle,
  AlertTriangle,
  PlayCircle,
  RotateCcw,
  Cpu,
  Layers,
  Flame,
  Zap,
} from 'lucide-react';
import type { ProductionStats, AlertItem } from '../types';

interface LiveOperationsProps {
  stats: ProductionStats | null;
  alerts: AlertItem[];
  onTriggerInspection: () => Promise<void>;
  onResetShift: () => Promise<void>;
}

export const LiveOperations: React.FC<LiveOperationsProps> = ({
  stats,
  alerts,
  onTriggerInspection,
  onResetShift,
}) => {
  const [triggering, setTriggering] = useState(false);
  const [resetting, setResetting] = useState(false);

  const frame = stats?.current_frame;
  const hasCrate = frame?.has_crate ?? false;
  const verdict = frame?.verdict || 'AWAITING CRATE';
  const verdictLevel = frame?.verdict_level || 'normal';
  const dominantName = frame?.dominant_name || 'Standard Crate';
  const dominantId = frame?.dominant_id || '';
  const totalPkts = frame?.total_packets ?? 0;
  const expectedPkts = frame?.expected_packets ?? 24;
  const liters = frame?.total_liters ?? 0.0;
  const compensationType = frame?.compensation_type || 'DIRECT';
  const overlapNote = frame?.overlap_note || '';

  // Telemetry metrics
  const captureFps = frame?.capture_fps ?? 0.0;
  const inferenceFps = frame?.inference_fps ?? (frame?.fps ?? 0.0);
  const streamFps = frame?.stream_fps ?? 0.0;
  const latencyMs = frame?.latency_ms ?? 0.0;
  const frameAgeMs = frame?.frame_age_ms ?? 0.0;
  const decodeMode = frame?.decode_mode || 'SIM';
  const vramMb = stats?.gpu_vram_mb ?? 0;
  const isNvdec = decodeMode === 'NVDEC';

  const handleTrigger = async () => {
    try {
      setTriggering(true);
      await onTriggerInspection();
    } finally {
      setTriggering(false);
    }
  };

  const handleReset = async () => {
    if (window.confirm('Are you sure you want to reset current shift statistics?')) {
      try {
        setResetting(true);
        await onResetShift();
      } finally {
        setResetting(false);
      }
    }
  };

  // Verdict style mapping (High-contrast enterprise white theme with light blue accents)
  const getVerdictStyle = () => {
    if (verdictLevel === 'pass') {
      return {
        bg: 'bg-emerald-50 border-emerald-300 text-emerald-950 shadow-xs',
        badge: 'bg-emerald-600 text-white',
        title: 'text-emerald-950',
        subtext: 'text-emerald-800',
        cardBg: 'bg-white/80 border-emerald-200',
        icon: CheckCircle,
      };
    }
    if (verdictLevel === 'warn') {
      return {
        bg: 'bg-amber-50 border-amber-300 text-amber-950 shadow-xs',
        badge: 'bg-amber-500 text-slate-950 font-bold',
        title: 'text-amber-950',
        subtext: 'text-amber-800',
        cardBg: 'bg-white/80 border-amber-200',
        icon: AlertTriangle,
      };
    }
    if (verdictLevel === 'defect') {
      return {
        bg: 'bg-rose-50 border-rose-300 text-rose-950 shadow-xs',
        badge: 'bg-rose-600 text-white',
        title: 'text-rose-950',
        subtext: 'text-rose-800',
        cardBg: 'bg-white/80 border-rose-200',
        icon: AlertOctagon,
      };
    }
    return {
      bg: 'bg-white border-sky-200 text-slate-700 shadow-xs',
      badge: 'bg-sky-500 text-white',
      title: 'text-slate-900',
      subtext: 'text-slate-600',
      cardBg: 'bg-slate-50 border-sky-100',
      icon: Camera,
    };
  };

  const verdictStyle = getVerdictStyle();
  const VerdictIcon = verdictStyle.icon;

  return (
    <div className="space-y-4">
      {/* Real-time Hardware Telemetry Strip */}
      <div className="bg-white border border-sky-100 rounded-xl p-3 shadow-xs flex flex-wrap items-center justify-between gap-3 text-xs font-mono">
        <div className="flex flex-wrap items-center gap-4">
          {/* Hardware Decode */}
          <div className="flex items-center gap-1.5">
            <span className="text-slate-500">DECODE:</span>
            <span
              className={`px-2 py-0.5 rounded font-bold ${
                isNvdec
                  ? 'bg-emerald-50 text-emerald-700 border border-emerald-300'
                  : 'bg-amber-50 text-amber-700 border border-amber-300'
              }`}
            >
              {isNvdec ? 'NVDEC (nvh265dec)' : decodeMode}
            </span>
          </div>

          {/* Model Backend */}
          <div className="flex items-center gap-1.5">
            <span className="text-slate-500">INFERENCE:</span>
            <span className="text-slate-800 font-semibold flex items-center gap-1">
              <Zap className="w-3.5 h-3.5 text-amber-500" />
              <span>RTX 3050 (FP16 Tensor Core)</span>
            </span>
          </div>

          {/* Measured FPS breakdown */}
          <div className="flex items-center gap-3 text-slate-600">
            <div>
              <span className="text-slate-400">CAPTURE:</span>{' '}
              <span className="font-bold text-slate-900">{captureFps}</span> fps
            </div>
            <div>
              <span className="text-slate-400">INFERENCE:</span>{' '}
              <span className="font-bold text-sky-600">{inferenceFps}</span> fps
            </div>
            <div>
              <span className="text-slate-400">STREAM:</span>{' '}
              <span className="font-bold text-emerald-600">{streamFps}</span> fps
            </div>
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-4 text-slate-500">
          <div>
            <span className="text-slate-400">FRAME AGE:</span>{' '}
            <span
              className={`font-bold ${
                frameAgeMs < 100 ? 'text-emerald-600' : 'text-amber-600'
              }`}
            >
              {frameAgeMs.toFixed(0)} ms
            </span>
          </div>
          <div>
            <span className="text-slate-400">LATENCY:</span>{' '}
            <span className="font-bold text-sky-700">{latencyMs.toFixed(1)} ms</span>
          </div>
          <div>
            <span className="text-slate-400">VRAM:</span>{' '}
            <span className="font-bold text-slate-800">{vramMb} / 8192 MB</span>
          </div>
        </div>
      </div>

      {/* Main Grid: Video Stream on Left, Machine Verdict HUD on Right */}
      <div className="grid grid-cols-1 lg:grid-cols-12 gap-5">
        {/* Left Column: Live Video Feed (7 Cols) */}
        <div className="lg:col-span-7 space-y-3">
          <div className="relative bg-black rounded-xl overflow-hidden border border-sky-100 shadow-md aspect-video flex items-center justify-center">
            {/* Direct MJPEG Stream */}
            <img
              src="/video_feed"
              alt="Live Conveyor Stream"
              className="w-full h-full object-contain"
              loading="eager"
            />

            {/* Live Feed Overlay Badge */}
            <div className="absolute top-3 left-3 flex items-center gap-2">
              <span className="flex items-center gap-1.5 px-2.5 py-1 rounded-md text-xs font-mono font-bold bg-white/95 text-slate-900 backdrop-blur border border-sky-200 shadow-sm">
                <span className="w-2 h-2 rounded-full bg-rose-500 animate-pulse" />
                <span>LIVE FEED</span>
              </span>
              <span className="px-2 py-1 rounded-md text-xs font-mono bg-white/95 text-slate-700 backdrop-blur border border-sky-200 shadow-sm font-semibold">
                {frame?.conveyor_state || 'MOVING'}
              </span>
            </div>

            {/* Action Bar on Video Bottom */}
            <div className="absolute bottom-3 right-3 flex items-center gap-2">
              <button
                onClick={handleTrigger}
                disabled={triggering || !hasCrate}
                className="flex items-center gap-1.5 px-3 py-1.5 rounded-md text-xs font-semibold bg-sky-500 hover:bg-sky-600 disabled:opacity-50 text-white shadow-sm transition"
              >
                <PlayCircle className="w-3.5 h-3.5" />
                <span>{triggering ? 'Logging...' : 'Manual Inspect'}</span>
              </button>
            </div>
          </div>

          {/* Quick Actions Bar */}
          <div className="flex items-center justify-between p-3.5 bg-white border border-sky-100 rounded-xl shadow-xs">
            <div className="flex items-center gap-2 text-xs text-slate-500">
              <span className="w-2 h-2 rounded-full bg-sky-400"></span>
              <span>Auto-inspection active on conveyor tracking boundary.</span>
            </div>
            <div className="flex items-center gap-2">
              <button
                onClick={handleReset}
                disabled={resetting}
                className="flex items-center gap-1.5 px-3 py-1.5 rounded-md text-xs font-semibold bg-white text-slate-600 hover:text-rose-600 hover:bg-rose-50 border border-slate-200 transition"
              >
                <RotateCcw className="w-3.5 h-3.5" />
                <span>Reset Shift Counts</span>
              </button>
            </div>
          </div>
        </div>

        {/* Right Column: Active Machine Vision Verdict & Breakdown (5 Cols) */}
        <div className="lg:col-span-5 space-y-4">
          {/* Machine Vision Verdict Banner */}
          <div
            className={`border rounded-xl p-5 transition-all duration-300 ${verdictStyle.bg}`}
          >
            <div className="flex items-start justify-between">
              <div>
                <span
                  className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded text-xs tracking-wider uppercase font-bold mb-2 ${verdictStyle.badge}`}
                >
                  <VerdictIcon className="w-3.5 h-3.5" />
                  <span>
                    {hasCrate ? (verdictLevel === 'pass' ? 'INSPECTION PASSED' : 'QUALITY DEFECT') : 'INSPECTION IDLE'}
                  </span>
                </span>
                <h2 className={`text-2xl font-black tracking-tight ${verdictStyle.title}`}>
                  {verdict}
                </h2>
              </div>
            </div>

            {/* Overlap & Regulation Notice */}
            {overlapNote && (
              <div className="mt-3 p-2.5 rounded-lg bg-white/70 border border-current/20 text-xs font-medium text-slate-800">
                {overlapNote}
              </div>
            )}

            {/* Crate Metric Summary Cards */}
            <div className="grid grid-cols-2 gap-3 mt-4 pt-4 border-t border-current/20">
              <div className={`p-2.5 rounded-lg ${verdictStyle.cardBg} border`}>
                <div className="text-[11px] uppercase tracking-wide font-semibold text-slate-500">
                  Identified SKU
                </div>
                <div className="text-base font-bold text-slate-900 mt-0.5">
                  {dominantName}
                </div>
                <div className="text-xs font-mono text-slate-500">
                  {dominantId || 'standard'}
                </div>
              </div>

              <div className={`p-2.5 rounded-lg ${verdictStyle.cardBg} border`}>
                <div className="text-[11px] uppercase tracking-wide font-semibold text-slate-500">
                  Count vs Capacity
                </div>
                <div className="text-xl font-bold font-mono text-slate-900 mt-0.5">
                  {totalPkts}{' '}
                  <span className="text-xs text-slate-500 font-normal">
                    / {expectedPkts} pkts
                  </span>
                </div>
                <div className="text-xs text-sky-700 font-medium">
                  {liters.toFixed(1)} Liters (12L standard)
                </div>
              </div>
            </div>
          </div>

          {/* Current Crate Packet Breakdown */}
          <div className="bg-white border border-sky-100 rounded-xl p-4 shadow-xs">
            <div className="flex items-center justify-between text-xs font-bold text-slate-800 mb-3">
              <span className="flex items-center gap-1.5">
                <Layers className="w-4 h-4 text-sky-500" />
                <span>Detected Packet Breakdown</span>
              </span>
              <span className="text-slate-400 font-mono text-[11px]">
                {compensationType}
              </span>
            </div>

            {frame?.breakdown && Object.keys(frame.breakdown).length > 0 ? (
              <div className="space-y-2">
                {Object.entries(frame.breakdown).map(([sku, count]) => {
                  const pct = Math.round((count / Math.max(1, totalPkts)) * 100);
                  return (
                    <div key={sku} className="space-y-1">
                      <div className="flex items-center justify-between text-xs">
                        <span className="text-slate-700 font-semibold capitalize">
                          {sku.replace('_', ' ')}
                        </span>
                        <span className="font-mono text-slate-900 font-bold">
                          {count} pkts ({pct}%)
                        </span>
                      </div>
                      <div className="w-full bg-sky-50 h-2 rounded-full overflow-hidden border border-sky-100">
                        <div
                          className="bg-sky-500 h-full rounded-full transition-all duration-300"
                          style={{ width: `${pct}%` }}
                        />
                      </div>
                    </div>
                  );
                })}
              </div>
            ) : (
              <div className="text-center py-6 text-xs text-slate-400">
                Awaiting crate in camera vision inspection zone...
              </div>
            )}
          </div>

          {/* Recent Quality Defect Alerts */}
          <div className="bg-white border border-sky-100 rounded-xl p-4 shadow-xs">
            <div className="flex items-center justify-between text-xs font-bold text-slate-800 mb-2">
              <span className="flex items-center gap-1.5">
                <Flame className="w-4 h-4 text-rose-500" />
                <span>Recent Exception Alarms</span>
              </span>
              <span className="text-slate-500 font-mono text-[11px] bg-slate-100 px-2 py-0.5 rounded-full">
                {alerts.length} active
              </span>
            </div>

            <div className="max-h-48 overflow-y-auto space-y-2 pr-1">
              {alerts.length > 0 ? (
                alerts.slice(0, 5).map((alt) => (
                  <div
                    key={alt.id}
                    className="p-2.5 rounded-lg bg-rose-50/50 border border-rose-200 text-xs flex items-start gap-2.5"
                  >
                    <span className="text-slate-400 font-mono text-[10px] mt-0.5">
                      {alt.timestamp}
                    </span>
                    <div className="flex-1">
                      <p className="text-rose-900 font-semibold">{alt.message}</p>
                      {alt.crate_id !== 'N/A' && (
                        <span className="text-[10px] text-sky-700 font-mono font-medium">
                          ID: {alt.crate_id}
                        </span>
                      )}
                    </div>
                  </div>
                ))
              ) : (
                <div className="text-center py-4 text-xs text-slate-400">
                  Zero defect alerts recorded this shift.
                </div>
              )}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
};
