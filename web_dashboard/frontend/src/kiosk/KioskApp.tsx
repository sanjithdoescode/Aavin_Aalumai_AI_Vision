import React from 'react';
import { useSSE } from '../hooks/useSSE';
import { CheckCircle2, AlertOctagon, AlertTriangle, Wifi, WifiOff } from 'lucide-react';

export const KioskApp: React.FC = () => {
  const { stats, connected, lastTickTs } = useSSE();

  const isStale = Date.now() - lastTickTs > 3500;
  const frame = stats?.current_frame;
  const hasCrate = frame?.has_crate ?? false;
  const verdict = frame?.verdict || 'AWAITING CRATE';
  const verdictLevel = frame?.verdict_level || 'normal';
  const dominantName = frame?.dominant_name || 'Standard Crate';
  const totalPkts = frame?.total_packets ?? 0;
  const expectedPkts = frame?.expected_packets ?? 24;
  const liters = frame?.total_liters ?? 0.0;
  const overlapNote = frame?.overlap_note || '';

  const totalCrates = stats?.total_crates || 0;
  const passedCrates = stats?.passed_crates || 0;
  const defectCrates = stats?.defect_crates || 0;
  const passRate = stats?.pass_rate_pct ?? 100.0;

  // Huge high-contrast colors for shop-floor visibility at 3-5 meters
  const getBannerStyle = () => {
    if (!hasCrate) {
      return {
        bg: 'bg-slate-900 border-slate-700 text-slate-300',
        badge: 'bg-slate-800 text-slate-400',
        icon: null,
      };
    }
    if (verdictLevel === 'pass') {
      return {
        bg: 'bg-emerald-600 border-emerald-400 text-white shadow-2xl shadow-emerald-500/30',
        badge: 'bg-white/20 text-white',
        icon: CheckCircle2,
      };
    }
    if (verdictLevel === 'warn') {
      return {
        bg: 'bg-amber-500 border-amber-300 text-black shadow-2xl shadow-amber-500/30',
        badge: 'bg-black/20 text-black',
        icon: AlertTriangle,
      };
    }
    return {
      bg: 'bg-rose-600 border-rose-400 text-white shadow-2xl shadow-rose-500/30',
      badge: 'bg-white/20 text-white',
      icon: AlertOctagon,
    };
  };

  const style = getBannerStyle();
  const Icon = style.icon;

  return (
    <div className="h-screen w-screen bg-black text-white flex flex-col justify-between p-4 sm:p-6 overflow-hidden select-none">
      {/* 1. Header Bar: Plant Logo, Status & Real-time Clock */}
      <header className="flex items-center justify-between border-b border-slate-800 pb-3">
        <div className="flex items-center gap-3">
          <img
            src="/static/images/aavin_aalumai_logo.jpg"
            alt="Aavin Aalumai Logo"
            className="w-12 h-12 rounded-xl object-contain bg-white border border-sky-300 p-0.5 shadow-md"
          />
          <div>
            <h1 className="text-xl sm:text-2xl font-black tracking-tight text-white flex items-center gap-2">
              <span>AAVIN AALUMAI CONVEYOR KIOSK</span>
              <span className="text-xs px-2 py-0.5 rounded-full font-mono font-semibold bg-sky-950 text-sky-300 border border-sky-500/50">
                AI v2.0
              </span>
            </h1>
            <p className="text-xs text-sky-300 font-medium">
              Overhead Line Inspection & Volumetric Compliance Monitor
            </p>
          </div>
        </div>

        {/* Live Indicator & Shift Total Pills */}
        <div className="flex items-center gap-4">
          <div className="hidden sm:flex items-center gap-4 text-right">
            <div>
              <div className="text-[11px] text-slate-400 uppercase tracking-wider font-semibold">
                Shift Crates
              </div>
              <div className="text-xl font-bold font-mono text-white">
                {totalCrates}{' '}
                <span className="text-xs text-emerald-400">({passRate.toFixed(1)}%)</span>
              </div>
            </div>
            <div>
              <div className="text-[11px] text-slate-400 uppercase tracking-wider font-semibold">
                Passed / Defects
              </div>
              <div className="text-xl font-bold font-mono text-slate-200">
                <span className="text-emerald-400">{passedCrates}</span> /{' '}
                <span className="text-rose-400">{defectCrates}</span>
              </div>
            </div>
          </div>

          <div
            className={`flex items-center gap-1.5 px-3 py-1.5 rounded-full text-xs font-mono font-bold border ${
              connected && !isStale
                ? 'bg-emerald-950/80 text-emerald-400 border-emerald-500/50'
                : 'bg-rose-950/80 text-rose-400 border-rose-500/50'
            }`}
          >
            {connected && !isStale ? (
              <>
                <span className="w-2.5 h-2.5 rounded-full bg-emerald-400 animate-pulse" />
                <span>ONLINE</span>
                <Wifi className="w-3.5 h-3.5" />
              </>
            ) : (
              <>
                <span className="w-2.5 h-2.5 rounded-full bg-rose-400" />
                <span>CONNECTING</span>
                <WifiOff className="w-3.5 h-3.5" />
              </>
            )}
          </div>
        </div>
      </header>

      {/* 2. Main Middle Display: Video on Left, Giant Numbers on Right */}
      <main className="flex-1 grid grid-cols-1 lg:grid-cols-12 gap-5 my-4 items-center min-h-0">
        {/* Left: Video Feed */}
        <div className="lg:col-span-6 h-full flex items-center justify-center bg-slate-950 rounded-2xl border-2 border-slate-800 overflow-hidden relative shadow-2xl">
          <img
            src="/video_feed"
            alt="Live Stream"
            className="w-full h-full object-contain"
          />
          <div className="absolute top-3 left-3 bg-black/80 px-3 py-1 rounded-md text-xs font-mono font-bold border border-slate-700">
            {frame?.conveyor_state || 'MOVING'}
          </div>
        </div>

        {/* Right: Giant Inspection HUD */}
        <div className="lg:col-span-6 h-full flex flex-col justify-between gap-4">
          {/* Giant Machine Verdict Banner */}
          <div
            className={`flex-1 rounded-2xl border-4 p-6 sm:p-8 flex flex-col justify-center transition-all duration-200 ${style.bg}`}
          >
            <div className="flex items-center gap-2 mb-2">
              {Icon && <Icon className="w-8 h-8" />}
              <span className={`text-sm sm:text-base font-bold uppercase tracking-wider px-3 py-1 rounded-lg ${style.badge}`}>
                {hasCrate ? 'INSPECTION VERDICT' : 'AWAITING CRATE'}
              </span>
            </div>

            <div className="text-3xl sm:text-5xl lg:text-6xl font-black tracking-tight leading-none mt-2">
              {verdict}
            </div>

            {overlapNote && (
              <div className="text-base sm:text-xl font-bold mt-3 opacity-90">
                {overlapNote}
              </div>
            )}
          </div>

          {/* Huge Number Readouts */}
          <div className="grid grid-cols-2 gap-4">
            {/* Packet Count */}
            <div className="bg-slate-900 border-2 border-slate-800 rounded-2xl p-5 flex flex-col justify-center">
              <span className="text-xs sm:text-sm text-slate-400 uppercase tracking-wider font-semibold">
                Milk Pouch Count
              </span>
              <div className="text-4xl sm:text-6xl font-black font-mono text-white mt-1">
                {totalPkts}{' '}
                <span className="text-xl sm:text-2xl text-slate-500 font-normal">
                  / {expectedPkts}
                </span>
              </div>
              <span className="text-xs sm:text-sm text-slate-400 mt-1 font-medium">
                {dominantName}
              </span>
            </div>

            {/* Liters Readout */}
            <div className="bg-slate-900 border-2 border-slate-800 rounded-2xl p-5 flex flex-col justify-center">
              <span className="text-xs sm:text-sm text-slate-400 uppercase tracking-wider font-semibold">
                Crate Total Volume
              </span>
              <div className="text-4xl sm:text-6xl font-black font-mono text-cyan-400 mt-1">
                {liters.toFixed(1)}
                <span className="text-xl sm:text-2xl text-slate-500 font-normal ml-1">L</span>
              </div>
              <span className="text-xs sm:text-sm text-emerald-400 mt-1 font-medium">
                Target: 12.0 Liters
              </span>
            </div>
          </div>
        </div>
      </main>

      {/* 3. Footer Bar: Industrial Telemetry */}
      <footer className="border-t border-slate-800 pt-2 flex items-center justify-between text-xs font-mono text-slate-500">
        <div>
          DECODE: <span className="text-slate-300 font-bold">{frame?.decode_mode || 'SIM'}</span> | INFERENCE: <span className="text-cyan-400 font-bold">{frame?.fps || 0} FPS</span> (~{frame?.latency_ms || 0} ms)
        </div>
        <div>
          TAMIL NADU CO-OPERATIVE MILK PRODUCERS' FEDERATION LTD.
        </div>
      </footer>
    </div>
  );
};
