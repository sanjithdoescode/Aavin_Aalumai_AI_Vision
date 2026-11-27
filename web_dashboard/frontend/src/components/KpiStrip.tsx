import React from 'react';
import { Package, CheckCircle, AlertTriangle, Droplets, IndianRupee, Gauge } from 'lucide-react';
import type { ProductionStats } from '../types';

interface KpiStripProps {
  stats: ProductionStats | null;
}

export const KpiStrip: React.FC<KpiStripProps> = ({ stats }) => {
  const totalCrates = stats?.total_crates || 0;
  const passedCrates = stats?.passed_crates || 0;
  const defectCrates = stats?.defect_crates || 0;
  const passRate = stats?.pass_rate_pct ?? 100.0;
  const totalPackets = stats?.total_packets || 0;
  const totalLiters = stats?.total_liters || 0.0;
  const totalValue = stats?.total_value_rs || 0.0;
  const frame = stats?.current_frame;
  const conveyorState = frame?.conveyor_state || 'STOPPED';
  const conveyorSpeed = frame?.conveyor_speed_px || 0.0;

  const isPassHigh = passRate >= 95.0;

  return (
    <div className="grid grid-cols-2 md:grid-cols-3 lg:grid-cols-6 gap-3 mb-6">
      {/* 1. Total Crates */}
      <div className="bg-white border border-sky-100 rounded-xl p-3.5 shadow-xs hover:border-sky-300 hover:shadow-sm transition">
        <div className="flex items-center justify-between text-xs text-slate-500 font-semibold mb-1">
          <span>Total Crates</span>
          <Package className="w-4 h-4 text-sky-500" />
        </div>
        <div className="text-2xl font-bold font-mono tracking-tight text-slate-900">
          {totalCrates.toLocaleString()}
        </div>
        <div className="text-[11px] text-slate-500 flex items-center gap-1.5 mt-0.5 font-medium">
          <span className="text-emerald-600">{passedCrates} OK</span>
          <span>•</span>
          <span className="text-rose-600">{defectCrates} Def</span>
        </div>
      </div>

      {/* 2. Quality Pass Rate */}
      <div className="bg-white border border-sky-100 rounded-xl p-3.5 shadow-xs hover:border-sky-300 hover:shadow-sm transition">
        <div className="flex items-center justify-between text-xs text-slate-500 font-semibold mb-1">
          <span>Pass Rate</span>
          {isPassHigh ? (
            <CheckCircle className="w-4 h-4 text-emerald-500" />
          ) : (
            <AlertTriangle className="w-4 h-4 text-amber-500" />
          )}
        </div>
        <div
          className={`text-2xl font-bold font-mono tracking-tight ${
            isPassHigh ? 'text-emerald-600' : 'text-amber-600'
          }`}
        >
          {passRate.toFixed(1)}%
        </div>
        <div className="w-full bg-sky-100 h-1.5 rounded-full mt-1.5 overflow-hidden">
          <div
            className={`h-full rounded-full transition-all duration-500 ${
              isPassHigh ? 'bg-emerald-500' : 'bg-amber-500'
            }`}
            style={{ width: `${Math.min(100, Math.max(0, passRate))}%` }}
          />
        </div>
      </div>

      {/* 3. Total Packets */}
      <div className="bg-white border border-sky-100 rounded-xl p-3.5 shadow-xs hover:border-sky-300 hover:shadow-sm transition">
        <div className="flex items-center justify-between text-xs text-slate-500 font-semibold mb-1">
          <span>Milk Packets</span>
          <Package className="w-4 h-4 text-sky-600" />
        </div>
        <div className="text-2xl font-bold font-mono tracking-tight text-slate-900">
          {totalPackets.toLocaleString()}
        </div>
        <div className="text-[11px] text-slate-500 mt-0.5">
          Standardized pouch count
        </div>
      </div>

      {/* 4. Total Liters (12L standard) */}
      <div className="bg-white border border-sky-100 rounded-xl p-3.5 shadow-xs hover:border-sky-300 hover:shadow-sm transition">
        <div className="flex items-center justify-between text-xs text-slate-500 font-semibold mb-1">
          <span>Volume (L)</span>
          <Droplets className="w-4 h-4 text-sky-500" />
        </div>
        <div className="text-2xl font-bold font-mono tracking-tight text-sky-600">
          {totalLiters.toFixed(1)}
          <span className="text-xs text-slate-500 font-normal ml-1">L</span>
        </div>
        <div className="text-[11px] text-slate-500 mt-0.5">
          12.0L crate capacity standard
        </div>
      </div>

      {/* 5. Production Value (₹) */}
      <div className="bg-white border border-sky-100 rounded-xl p-3.5 shadow-xs hover:border-sky-300 hover:shadow-sm transition">
        <div className="flex items-center justify-between text-xs text-slate-500 font-semibold mb-1">
          <span>Shift Valuation</span>
          <IndianRupee className="w-4 h-4 text-amber-500" />
        </div>
        <div className="text-2xl font-bold font-mono tracking-tight text-amber-600">
          ₹{Math.round(totalValue).toLocaleString()}
        </div>
        <div className="text-[11px] text-slate-500 mt-0.5">
          Aavin retail revenue
        </div>
      </div>

      {/* 6. Conveyor Motion & Speed */}
      <div className="bg-white border border-sky-100 rounded-xl p-3.5 shadow-xs hover:border-sky-300 hover:shadow-sm transition">
        <div className="flex items-center justify-between text-xs text-slate-500 font-semibold mb-1">
          <span>Conveyor State</span>
          <Gauge className="w-4 h-4 text-sky-500" />
        </div>
        <div className="flex items-center gap-2">
          <span
            className={`w-2.5 h-2.5 rounded-full ${
              conveyorState === 'MOVING'
                ? 'bg-emerald-500 animate-ping'
                : 'bg-amber-500'
            }`}
          />
          <div className="text-lg font-bold font-mono tracking-tight text-slate-900">
            {conveyorState}
          </div>
        </div>
        <div className="text-[11px] text-slate-500 font-mono mt-0.5">
          {conveyorSpeed > 0 ? `${conveyorSpeed} px/s` : 'Zero belt drift'}
        </div>
      </div>
    </div>
  );
};
