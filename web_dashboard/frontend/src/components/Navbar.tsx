import React from 'react';
import {
  Activity,
  CheckCircle2,
  Truck,
  FileSpreadsheet,
  BarChart3,
  Settings,
  Tv,
  Cpu,
  Wifi,
  WifiOff,
} from 'lucide-react';
import type { ProductionStats } from '../types';

interface NavbarProps {
  currentTab: string;
  setCurrentTab: (tab: string) => void;
  stats: ProductionStats | null;
  connected: boolean;
  lastTickTs: number;
}

export const Navbar: React.FC<NavbarProps> = ({
  currentTab,
  setCurrentTab,
  stats,
  connected,
  lastTickTs,
}) => {
  const isStale = Date.now() - lastTickTs > 3000;
  const frame = stats?.current_frame;
  const decodeMode = frame?.decode_mode || 'SIM';
  const isNvdec = decodeMode === 'NVDEC';

  const navItems = [
    { id: 'live', label: 'Live Operations', icon: Activity },
    { id: 'quality', label: 'Quality & 12L Compliance', icon: CheckCircle2 },
    { id: 'dispatch', label: 'Dispatch Booth', icon: Truck },
    { id: 'audit', label: 'Audit Log', icon: FileSpreadsheet },
    { id: 'analytics', label: 'Analytics', icon: BarChart3 },
    { id: 'settings', label: 'Settings & Diagnostics', icon: Settings },
  ];

  return (
    <header className="sticky top-0 z-40 bg-white/95 backdrop-blur-md border-b border-sky-100 shadow-xs">
      <div className="max-w-7xl mx-auto px-4 sm:px-6 lg:px-8">
        <div className="flex items-center justify-between h-16">
          {/* Brand Identity */}
          <div className="flex items-center gap-3">
            <img
              src="/static/images/aavin_aalumai_logo.jpg"
              alt="Aavin Aalumai Logo"
              className="w-10 h-10 rounded-lg object-contain bg-white border border-sky-200 p-0.5 shadow-xs"
            />
            <div>
              <div className="flex items-center gap-2">
                <span className="text-base font-extrabold tracking-tight text-slate-900">
                  AAVIN AALUMAI
                </span>
                <span className="text-xs px-2 py-0.5 rounded-full font-mono font-semibold bg-sky-50 text-sky-700 border border-sky-200">
                  AI v2.0
                </span>
              </div>
              <p className="text-[11px] text-slate-500 font-medium">
                Tamil Nadu Co-operative Milk Producers' Federation
              </p>
            </div>
          </div>

          {/* Navigation Links */}
          <nav className="hidden md:flex items-center space-x-1">
            {navItems.map((item) => {
              const Icon = item.icon;
              const isActive = currentTab === item.id;
              return (
                <button
                  key={item.id}
                  onClick={() => setCurrentTab(item.id)}
                  className={`flex items-center gap-2 px-3 py-2 rounded-md text-xs font-semibold transition-all ${
                    isActive
                      ? 'bg-sky-500 text-white shadow-xs'
                      : 'text-slate-600 hover:text-sky-700 hover:bg-sky-50'
                  }`}
                >
                  <Icon className="w-3.5 h-3.5" />
                  <span>{item.label}</span>
                </button>
              );
            })}
          </nav>

          {/* Real-time Hardware & Stream Status Indicators */}
          <div className="flex items-center gap-2.5">
            {/* Decode Mode Pill */}
            <div
              className={`hidden sm:flex items-center gap-1.5 px-2.5 py-1 rounded-full text-xs font-mono font-semibold border ${
                isNvdec
                  ? 'bg-emerald-50 text-emerald-700 border-emerald-300'
                  : decodeMode === 'CPU'
                  ? 'bg-amber-50 text-amber-700 border-amber-300'
                  : 'bg-sky-50 text-sky-700 border-sky-200'
              }`}
              title={
                isNvdec
                  ? 'Hardware Accelerated via NVIDIA NVDEC (nvh265dec)'
                  : `Active Decoder: ${decodeMode}`
              }
            >
              <Cpu className="w-3.5 h-3.5" />
              <span>{isNvdec ? 'NVDEC' : decodeMode}</span>
            </div>

            {/* Connection Status Indicator */}
            <div
              className={`flex items-center gap-1.5 px-2.5 py-1 rounded-full text-xs font-mono font-semibold border ${
                connected && !isStale
                  ? 'bg-emerald-50 text-emerald-700 border-emerald-300'
                  : 'bg-rose-50 text-rose-700 border-rose-300'
              }`}
            >
              {connected && !isStale ? (
                <>
                  <span className="w-2 h-2 rounded-full bg-emerald-500 animate-pulse" />
                  <span className="hidden sm:inline">LIVE</span>
                  <Wifi className="w-3 h-3 text-emerald-600" />
                </>
              ) : (
                <>
                  <span className="w-2 h-2 rounded-full bg-rose-500" />
                  <span>RECONNECTING</span>
                  <WifiOff className="w-3 h-3 text-rose-600" />
                </>
              )}
            </div>

            {/* Link to Dedicated Overhead Kiosk Display */}
            <a
              href="/monitor"
              target="_blank"
              rel="noopener noreferrer"
              className="flex items-center gap-1.5 px-3 py-1.5 rounded-md text-xs font-semibold bg-sky-50 text-sky-700 hover:bg-sky-100 hover:text-sky-800 transition border border-sky-200 shadow-xs"
              title="Launch dedicated 10-foot overhead plant kiosk in new window"
            >
              <Tv className="w-3.5 h-3.5 text-sky-500" />
              <span className="hidden sm:inline">Overhead Kiosk</span>
            </a>
          </div>
        </div>

        {/* Mobile Navigation Row */}
        <div className="flex md:hidden overflow-x-auto py-2 border-t border-sky-100 gap-1 scrollbar-none">
          {navItems.map((item) => {
            const Icon = item.icon;
            const isActive = currentTab === item.id;
            return (
              <button
                key={item.id}
                onClick={() => setCurrentTab(item.id)}
                className={`flex items-center gap-1.5 px-3 py-1.5 rounded text-xs font-medium whitespace-nowrap ${
                  isActive
                    ? 'bg-sky-500 text-white font-semibold'
                    : 'text-slate-600 hover:bg-sky-50'
                }`}
              >
                <Icon className="w-3.5 h-3.5" />
                <span>{item.label}</span>
              </button>
            );
          })}
        </div>
      </div>
    </header>
  );
};
