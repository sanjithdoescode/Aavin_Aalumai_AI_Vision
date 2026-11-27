import React from 'react';
import { BarChart3, TrendingUp, Clock, PackageCheck, Droplets, IndianRupee } from 'lucide-react';
import type { ProductionStats } from '../types';

interface AnalyticsViewProps {
  stats: ProductionStats | null;
}

export const AnalyticsView: React.FC<AnalyticsViewProps> = ({ stats }) => {
  const totalCrates = stats?.total_crates || 0;
  const passedCrates = stats?.passed_crates || 0;
  const defectCrates = stats?.defect_crates || 0;
  const passRate = stats?.pass_rate_pct ?? 100.0;
  const totalPkts = stats?.total_packets || 0;
  const totalLiters = stats?.total_liters || 0.0;
  const totalValue = stats?.total_value_rs || 0.0;
  const shiftStart = stats?.shift_start || 'N/A';
  const variants = stats?.variant_counts || {};

  // Estimate crates per hour based on shift duration
  let hoursElapsed = 0.5;
  try {
    if (shiftStart && shiftStart !== 'N/A') {
      const startMs = new Date(shiftStart.replace(' ', 'T')).getTime();
      const nowMs = Date.now();
      hoursElapsed = Math.max(0.1, (nowMs - startMs) / (1000 * 3600));
    }
  } catch (e) {
    hoursElapsed = 1.0;
  }

  const cratesPerHour = Math.round(totalCrates / hoursElapsed);
  const litersPerHour = (totalLiters / hoursElapsed).toFixed(1);

  return (
    <div className="space-y-6">
      {/* Header Banner */}
      <div className="bg-white border border-sky-100 rounded-xl p-5 flex flex-col md:flex-row md:items-center justify-between gap-4 shadow-xs">
        <div>
          <h2 className="text-xl font-bold text-slate-900 flex items-center gap-2">
            <BarChart3 className="w-5 h-5 text-sky-500" />
            <span>Plant Production Throughput & Shift Analytics</span>
          </h2>
          <p className="text-xs text-slate-500 mt-1">
            Real-time telemetry, pouch packaging velocity, and quality control metrics.
          </p>
        </div>
        <div className="flex items-center gap-4 text-xs font-mono text-slate-500">
          <div className="flex items-center gap-1.5 bg-sky-50 px-3 py-1.5 rounded-lg border border-sky-200">
            <Clock className="w-4 h-4 text-sky-600" />
            <span className="font-semibold text-slate-700">Shift Started: {shiftStart}</span>
          </div>
        </div>
      </div>

      {/* Throughput Metrics Cards */}
      <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-4">
        <div className="p-4 rounded-xl bg-white border border-sky-100 shadow-xs hover:border-sky-300 transition">
          <div className="flex items-center justify-between text-xs text-slate-500 font-semibold mb-1">
            <span>Throughput Velocity</span>
            <TrendingUp className="w-4 h-4 text-emerald-500" />
          </div>
          <div className="text-2xl font-bold font-mono text-slate-900">
            {cratesPerHour} <span className="text-xs text-slate-400 font-normal">crates/hr</span>
          </div>
          <div className="text-[11px] text-slate-500 mt-1">
            Based on active conveyor uptime
          </div>
        </div>

        <div className="p-4 rounded-xl bg-white border border-sky-100 shadow-xs hover:border-sky-300 transition">
          <div className="flex items-center justify-between text-xs text-slate-500 font-semibold mb-1">
            <span>Milk Volume Pace</span>
            <Droplets className="w-4 h-4 text-sky-500" />
          </div>
          <div className="text-2xl font-bold font-mono text-sky-600">
            {litersPerHour} <span className="text-xs text-slate-400 font-normal">L/hr</span>
          </div>
          <div className="text-[11px] text-slate-500 mt-1">
            Standardized pouch packing speed
          </div>
        </div>

        <div className="p-4 rounded-xl bg-white border border-sky-100 shadow-xs hover:border-sky-300 transition">
          <div className="flex items-center justify-between text-xs text-slate-500 font-semibold mb-1">
            <span>Quality Compliance</span>
            <PackageCheck className="w-4 h-4 text-sky-600" />
          </div>
          <div className="text-2xl font-bold font-mono text-emerald-600">
            {passRate.toFixed(1)}%
          </div>
          <div className="text-[11px] text-slate-500 mt-1">
            {passedCrates} passed vs {defectCrates} rejected
          </div>
        </div>

        <div className="p-4 rounded-xl bg-white border border-sky-100 shadow-xs hover:border-sky-300 transition">
          <div className="flex items-center justify-between text-xs text-slate-500 font-semibold mb-1">
            <span>Cumulative Value</span>
            <IndianRupee className="w-4 h-4 text-amber-500" />
          </div>
          <div className="text-2xl font-bold font-mono text-amber-600">
            ₹{Math.round(totalValue).toLocaleString()}
          </div>
          <div className="text-[11px] text-slate-500 mt-1">
            Shift gross retail valuation
          </div>
        </div>
      </div>

      {/* Variant Distribution Visual Bars */}
      <div className="bg-white border border-sky-100 rounded-xl p-5 shadow-xs">
        <h3 className="text-sm font-bold text-slate-900 mb-4">
          Production Share by Milk Variant (Pouch Counts)
        </h3>
        <div className="space-y-4">
          {Object.entries(variants).map(([sku, count]) => {
            const pct = totalPkts > 0 ? ((count / totalPkts) * 100).toFixed(1) : '0.0';
            return (
              <div key={sku} className="space-y-1.5">
                <div className="flex items-center justify-between text-xs">
                  <span className="text-slate-700 font-semibold capitalize">
                    {sku.replace('_', ' ')}
                  </span>
                  <span className="font-mono text-slate-900 font-bold">
                    {count.toLocaleString()} pouches ({pct}%)
                  </span>
                </div>
                <div className="w-full bg-sky-50 h-2.5 rounded-full overflow-hidden border border-sky-100">
                  <div
                    className="bg-sky-500 h-full rounded-full transition-all duration-500"
                    style={{ width: `${pct}%` }}
                  />
                </div>
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
};
