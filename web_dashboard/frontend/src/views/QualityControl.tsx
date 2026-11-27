import React from 'react';
import { CheckCircle2, AlertTriangle, ShieldCheck, PieChart, Layers } from 'lucide-react';
import type { ProductionStats } from '../types';

interface QualityControlProps {
  stats: ProductionStats | null;
}

export const QualityControl: React.FC<QualityControlProps> = ({ stats }) => {
  const totalCrates = stats?.total_crates || 0;
  const passedCrates = stats?.passed_crates || 0;
  const defectCrates = stats?.defect_crates || 0;
  const passRate = stats?.pass_rate_pct ?? 100.0;
  const totalLiters = stats?.total_liters || 0.0;
  const variants = stats?.variant_counts || {};
  const crateVariants = stats?.crate_variant_counts || {};

  const skuDefs = [
    {
      id: 'red_1000',
      name: 'Red (Full Cream 1L)',
      fatSnf: '6.0% Fat / 9.0% SNF',
      targetPkts: 12,
      litersPerCrate: 12.0,
      pricePerUnit: 68,
      color: 'border-rose-200 bg-white text-rose-950 shadow-xs hover:border-rose-400',
      tagColor: 'bg-rose-50 text-rose-700 border-rose-200',
      barColor: 'bg-rose-500',
    },
    {
      id: 'red_500',
      name: 'Red (Full Cream 500ml)',
      fatSnf: '6.0% Fat / 9.0% SNF',
      targetPkts: 24,
      litersPerCrate: 12.0,
      pricePerUnit: 34,
      color: 'border-orange-200 bg-white text-orange-950 shadow-xs hover:border-orange-400',
      tagColor: 'bg-orange-50 text-orange-700 border-orange-200',
      barColor: 'bg-orange-500',
    },
    {
      id: 'blue_500',
      name: 'Blue (Toned Milk 500ml)',
      fatSnf: '3.0% Fat / 8.5% SNF',
      targetPkts: 24,
      litersPerCrate: 12.0,
      pricePerUnit: 25,
      color: 'border-sky-200 bg-white text-sky-950 shadow-xs hover:border-sky-400',
      tagColor: 'bg-sky-50 text-sky-700 border-sky-200',
      barColor: 'bg-sky-500',
    },
    {
      id: 'blue_200',
      name: 'Blue (Toned Milk 200ml)',
      fatSnf: '3.0% Fat / 8.5% SNF',
      targetPkts: 60,
      litersPerCrate: 12.0,
      pricePerUnit: 10,
      color: 'border-cyan-200 bg-white text-cyan-950 shadow-xs hover:border-cyan-400',
      tagColor: 'bg-cyan-50 text-cyan-700 border-cyan-200',
      barColor: 'bg-cyan-500',
    },
    {
      id: 'gold_500',
      name: 'Gold (Standardised Milk 500ml)',
      fatSnf: '4.5% Fat / 8.5% SNF',
      targetPkts: 24,
      litersPerCrate: 12.0,
      pricePerUnit: 30,
      color: 'border-amber-200 bg-white text-amber-950 shadow-xs hover:border-amber-400',
      tagColor: 'bg-amber-50 text-amber-700 border-amber-200',
      barColor: 'bg-amber-500',
    },
  ];

  return (
    <div className="space-y-6">
      {/* Overview Header */}
      <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-4 p-5 bg-white border border-sky-100 rounded-xl shadow-xs">
        <div>
          <h2 className="text-xl font-bold text-slate-900 flex items-center gap-2">
            <ShieldCheck className="w-5 h-5 text-emerald-500" />
            <span>12.0 Liter Crate Capacity & Quality Compliance</span>
          </h2>
          <p className="text-xs text-slate-500 mt-1">
            Automated verification of pouch volume, SKU purity, and crate volumetric packing standards.
          </p>
        </div>
        <div className="flex items-center gap-3">
          <div className="text-right">
            <div className="text-xs text-slate-500">Shift Compliance</div>
            <div className="text-2xl font-bold font-mono text-emerald-600">{passRate.toFixed(1)}%</div>
          </div>
        </div>
      </div>

      {/* SKU Scoreboard Cards */}
      <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-4">
        {skuDefs.map((sku) => {
          const pouchCount = variants[sku.id] || 0;
          const crateCount = crateVariants[sku.id] || 0;
          const valuation = pouchCount * sku.pricePerUnit;

          return (
            <div
              key={sku.id}
              className={`border rounded-xl p-4 transition ${sku.color}`}
            >
              <div className="flex items-start justify-between">
                <div>
                  <h3 className="text-base font-bold text-slate-900">{sku.name}</h3>
                  <p className="text-xs text-slate-500 font-mono mt-0.5">{sku.fatSnf}</p>
                </div>
                <span className={`text-xs px-2.5 py-0.5 rounded-full font-mono font-bold border ${sku.tagColor}`}>
                  {sku.targetPkts} pkts / 12L
                </span>
              </div>

              <div className="grid grid-cols-3 gap-2 mt-4 pt-3 border-t border-slate-100 text-center">
                <div>
                  <div className="text-[10px] text-slate-400 font-semibold uppercase">Crates</div>
                  <div className="text-lg font-bold font-mono text-slate-900 mt-0.5">
                    {crateCount}
                  </div>
                </div>
                <div>
                  <div className="text-[10px] text-slate-400 font-semibold uppercase">Pouches</div>
                  <div className="text-lg font-bold font-mono text-slate-900 mt-0.5">
                    {pouchCount}
                  </div>
                </div>
                <div>
                  <div className="text-[10px] text-slate-400 font-semibold uppercase">Value (₹)</div>
                  <div className="text-lg font-bold font-mono text-slate-900 mt-0.5">
                    ₹{valuation.toLocaleString()}
                  </div>
                </div>
              </div>
            </div>
          );
        })}
      </div>

      {/* Quality Breakdown & Defect Distribution */}
      <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
        {/* Compliance Rate Card */}
        <div className="bg-white border border-sky-100 rounded-xl p-5 shadow-xs">
          <h3 className="text-sm font-bold text-slate-900 flex items-center gap-2 mb-4">
            <CheckCircle2 className="w-4 h-4 text-emerald-500" />
            <span>Shift Acceptance Summary</span>
          </h3>
          <div className="space-y-4">
            <div>
              <div className="flex justify-between text-xs text-slate-600 mb-1 font-medium">
                <span>Passed & Compliant Crates (12.0L Exact)</span>
                <span className="font-mono font-bold text-emerald-600">
                  {passedCrates} crates ({passRate.toFixed(1)}%)
                </span>
              </div>
              <div className="w-full bg-slate-100 h-2.5 rounded-full overflow-hidden">
                <div
                  className="bg-emerald-500 h-full rounded-full transition-all duration-500"
                  style={{ width: `${passRate}%` }}
                />
              </div>
            </div>

            <div>
              <div className="flex justify-between text-xs text-slate-600 mb-1 font-medium">
                <span>Defective / Non-compliant Crates</span>
                <span className="font-mono font-bold text-rose-600">
                  {defectCrates} crates ({(100 - passRate).toFixed(1)}%)
                </span>
              </div>
              <div className="w-full bg-slate-100 h-2.5 rounded-full overflow-hidden">
                <div
                  className="bg-rose-500 h-full rounded-full transition-all duration-500"
                  style={{ width: `${100 - passRate}%` }}
                />
              </div>
            </div>

            <div className="p-3 bg-sky-50/70 rounded-lg border border-sky-200 text-xs text-slate-700 space-y-1 mt-4">
              <div className="font-semibold text-slate-900">Government Quality Norms:</div>
              <p>• Crates must contain exactly 12.0 Liters before dispatch.</p>
              <p>• Overfilled crates (+1 or more extra packets) trigger warning alarms to prevent pouch puncture.</p>
              <p>• Underfilled crates trigger defect alerts for immediate manual top-up.</p>
            </div>
          </div>
        </div>

        {/* Defect Reasons Pareto */}
        <div className="bg-white border border-sky-100 rounded-xl p-5 shadow-xs">
          <h3 className="text-sm font-bold text-slate-900 flex items-center gap-2 mb-4">
            <AlertTriangle className="w-4 h-4 text-amber-500" />
            <span>Defect Pareto Categorization</span>
          </h3>
          <div className="space-y-3">
            {[
              { label: 'Overfilled Crates (>12.0L Capacity)', count: defectCrates > 0 ? defectCrates : 0, pct: defectCrates > 0 ? 100 : 0, color: 'bg-amber-500' },
              { label: 'Underfilled Crates (<12.0L Capacity)', count: 0, pct: 0, color: 'bg-rose-500' },
              { label: 'SKU Variant Contamination (Mixed Pouches)', count: 0, pct: 0, color: 'bg-purple-500' },
              { label: 'Damaged / Leaking Pouch Artifact', count: 0, pct: 0, color: 'bg-cyan-500' },
            ].map((d) => (
              <div key={d.label} className="space-y-1">
                <div className="flex justify-between text-xs">
                  <span className="text-slate-600 font-medium">{d.label}</span>
                  <span className="font-mono text-slate-500">{d.count} crates</span>
                </div>
                <div className="w-full bg-slate-100 h-2 rounded-full overflow-hidden">
                  <div
                    className={`${d.color} h-full rounded-full`}
                    style={{ width: `${d.pct}%` }}
                  />
                </div>
              </div>
            ))}
          </div>
        </div>
      </div>
    </div>
  );
};
