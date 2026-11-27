import React, { useState } from 'react';
import { Truck, Check, RotateCcw, Save, AlertCircle } from 'lucide-react';
import type { BoothData } from '../types';

interface DispatchBoothProps {
  booth: BoothData | null;
  onUpdateBooth: (data: Partial<BoothData>) => Promise<void>;
  onResetLoaded: () => Promise<void>;
}

export const DispatchBooth: React.FC<DispatchBoothProps> = ({
  booth,
  onUpdateBooth,
  onResetLoaded,
}) => {
  const [vehicleNo, setVehicleNo] = useState(booth?.vehicle_no || 'TN-01-AB-1234');
  const [boothName, setBoothName] = useState(booth?.name || 'Anna Nagar Depot (Booth 104)');
  const [boothId, setBoothId] = useState(booth?.booth_id || 'B-104');
  const [saving, setSaving] = useState(false);
  const [saveSuccess, setSaveSuccess] = useState(false);

  const requirements = booth?.requirements || {
    red_1000: 240,
    red_500: 480,
    blue_500: 960,
    blue_200: 600,
    gold_500: 360,
  };

  const loaded = booth?.loaded || {
    red_1000: 0,
    red_500: 0,
    blue_500: 0,
    blue_200: 0,
    gold_500: 0,
  };

  const [reqs, setReqs] = useState<Record<string, number>>(requirements);

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    setSaving(true);
    try {
      await onUpdateBooth({
        vehicle_no: vehicleNo,
        name: boothName,
        booth_id: boothId,
        requirements: reqs,
      });
      setSaveSuccess(true);
      setTimeout(() => setSaveSuccess(false), 2500);
    } finally {
      setSaving(false);
    }
  };

  const handleReset = async () => {
    if (window.confirm('Reset loaded packet counts for this dispatch truck?')) {
      await onResetLoaded();
    }
  };

  const skuLabels: Record<string, string> = {
    red_1000: 'Red Full Cream 1L (12 pkts/crate)',
    red_500: 'Red Full Cream 500ml (24 pkts/crate)',
    blue_500: 'Blue Toned 500ml (24 pkts/crate)',
    blue_200: 'Blue Toned 200ml (60 pkts/crate)',
    gold_500: 'Gold Standardised 500ml (24 pkts/crate)',
  };

  // Calculate total loaded vs required
  const totalTarget = Object.values(reqs).reduce((a, b) => a + Number(b || 0), 0);
  const totalLoaded = Object.values(loaded).reduce((a, b) => a + Number(b || 0), 0);
  const overallPct = totalTarget > 0 ? Math.min(100, Math.round((totalLoaded / totalTarget) * 100)) : 0;

  return (
    <div className="space-y-6">
      {/* Top Banner */}
      <div className="bg-white border border-sky-100 rounded-xl p-5 flex flex-col md:flex-row md:items-center justify-between gap-4 shadow-xs">
        <div>
          <div className="flex items-center gap-2 text-xs font-mono text-sky-600 font-bold uppercase tracking-wider mb-1">
            <Truck className="w-4 h-4" />
            <span>Active Factory Loading Bay</span>
          </div>
          <h2 className="text-xl font-bold text-slate-900">
            {vehicleNo} — {boothName}
          </h2>
          <p className="text-xs text-slate-500 mt-0.5">
            Real-time automated tally of milk pouches loaded onto this delivery truck.
          </p>
        </div>

        <div className="flex items-center gap-4">
          <div className="text-right">
            <div className="text-xs text-slate-500">Total Loading Progress</div>
            <div className="text-2xl font-bold font-mono text-slate-900">
              {totalLoaded.toLocaleString()}{' '}
              <span className="text-sm font-normal text-slate-500">
                / {totalTarget.toLocaleString()} pkts
              </span>
            </div>
          </div>
          <button
            onClick={handleReset}
            className="flex items-center gap-1.5 px-3 py-2 rounded-md text-xs font-semibold bg-white text-slate-600 hover:text-rose-600 hover:bg-rose-50 border border-slate-200 transition"
            title="Clear tally for next vehicle"
          >
            <RotateCcw className="w-3.5 h-3.5" />
            <span>Reset Truck Tally</span>
          </button>
        </div>
      </div>

      {/* Progress Bars Per SKU */}
      <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
        {Object.keys(reqs).map((skuKey) => {
          const target = reqs[skuKey] || 0;
          const current = loaded[skuKey] || 0;
          const pct = target > 0 ? Math.min(100, Math.round((current / target) * 100)) : 0;
          const isComplete = current >= target && target > 0;

          return (
            <div
              key={skuKey}
              className={`p-4 rounded-xl border transition shadow-xs ${
                isComplete
                  ? 'bg-emerald-50/50 border-emerald-300'
                  : 'bg-white border-sky-100 hover:border-sky-300'
              }`}
            >
              <div className="flex items-start justify-between mb-2">
                <div>
                  <h4 className="text-sm font-bold text-slate-900">
                    {skuLabels[skuKey] || skuKey}
                  </h4>
                  <div className="text-xs text-slate-500 mt-0.5 font-mono">
                    Loaded: <span className="text-slate-900 font-bold">{current}</span> / Target: {target}
                  </div>
                </div>
                <span
                  className={`px-2 py-0.5 rounded text-xs font-mono font-bold ${
                    isComplete
                      ? 'bg-emerald-100 text-emerald-800 border border-emerald-300'
                      : 'bg-sky-50 text-sky-700 border border-sky-200'
                  }`}
                >
                  {pct}%
                </span>
              </div>

              <div className="w-full bg-slate-100 h-2 rounded-full overflow-hidden mt-3">
                <div
                  className={`h-full rounded-full transition-all duration-300 ${
                    isComplete ? 'bg-emerald-500' : 'bg-sky-500'
                  }`}
                  style={{ width: `${pct}%` }}
                />
              </div>
            </div>
          );
        })}
      </div>

      {/* Editable Dispatch Requirements Form */}
      <form
        onSubmit={handleSave}
        className="bg-white border border-sky-100 rounded-xl p-5 space-y-4 shadow-xs"
      >
        <div className="border-b border-slate-100 pb-3">
          <h3 className="text-base font-bold text-slate-900 flex items-center gap-2">
            <span>Edit Vehicle Indent & Delivery Targets</span>
          </h3>
          <p className="text-xs text-slate-500 mt-0.5">
            Configure vehicle registration and target pouch quantities for this shift's distribution route.
          </p>
        </div>

        <div className="grid grid-cols-1 sm:grid-cols-3 gap-4">
          <div>
            <label className="block text-xs font-semibold text-slate-700 mb-1">
              Vehicle Registration No.
            </label>
            <input
              type="text"
              value={vehicleNo}
              onChange={(e) => setVehicleNo(e.target.value)}
              className="w-full px-3 py-2 bg-white border border-slate-200 rounded-lg text-sm text-slate-900 font-mono focus:outline-none focus:border-sky-500 focus:ring-1 focus:ring-sky-500"
            />
          </div>

          <div>
            <label className="block text-xs font-semibold text-slate-700 mb-1">
              Depot / Booth Name
            </label>
            <input
              type="text"
              value={boothName}
              onChange={(e) => setBoothName(e.target.value)}
              className="w-full px-3 py-2 bg-white border border-slate-200 rounded-lg text-sm text-slate-900 focus:outline-none focus:border-sky-500 focus:ring-1 focus:ring-sky-500"
            />
          </div>

          <div>
            <label className="block text-xs font-semibold text-slate-700 mb-1">
              Route / Booth ID
            </label>
            <input
              type="text"
              value={boothId}
              onChange={(e) => setBoothId(e.target.value)}
              className="w-full px-3 py-2 bg-white border border-slate-200 rounded-lg text-sm text-slate-900 font-mono focus:outline-none focus:border-sky-500 focus:ring-1 focus:ring-sky-500"
            />
          </div>
        </div>

        <div>
          <label className="block text-xs font-semibold text-slate-700 mb-2">
            Target Pouches by Milk Variant
          </label>
          <div className="grid grid-cols-2 sm:grid-cols-5 gap-3">
            {Object.keys(reqs).map((skuKey) => (
              <div key={skuKey}>
                <span className="block text-[11px] text-slate-500 font-semibold capitalize mb-1 truncate">
                  {skuKey.replace('_', ' ')}
                </span>
                <input
                  type="number"
                  min="0"
                  step="12"
                  value={reqs[skuKey] || 0}
                  onChange={(e) =>
                    setReqs({
                      ...reqs,
                      [skuKey]: parseInt(e.target.value) || 0,
                    })
                  }
                  className="w-full px-2.5 py-1.5 bg-white border border-slate-200 rounded-lg text-sm text-slate-900 font-mono focus:outline-none focus:border-sky-500 focus:ring-1 focus:ring-sky-500"
                />
              </div>
            ))}
          </div>
        </div>

        <div className="flex items-center justify-end gap-3 pt-3 border-t border-slate-100">
          {saveSuccess && (
            <span className="text-xs text-emerald-600 flex items-center gap-1 font-semibold">
              <Check className="w-3.5 h-3.5" />
              <span>Target requirements updated successfully!</span>
            </span>
          )}
          <button
            type="submit"
            disabled={saving}
            className="flex items-center gap-1.5 px-4 py-2 rounded-lg text-xs font-semibold bg-sky-500 hover:bg-sky-600 text-white shadow-xs transition"
          >
            <Save className="w-3.5 h-3.5" />
            <span>{saving ? 'Saving...' : 'Save Requirements'}</span>
          </button>
        </div>
      </form>
    </div>
  );
};
