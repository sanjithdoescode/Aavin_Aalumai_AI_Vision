import React, { useState, useEffect } from 'react';
import { Navbar } from './components/Navbar';
import { KpiStrip } from './components/KpiStrip';
import { LiveOperations } from './views/LiveOperations';
import { QualityControl } from './views/QualityControl';
import { DispatchBooth } from './views/DispatchBooth';
import { AuditLog } from './views/AuditLog';
import { AnalyticsView } from './views/AnalyticsView';
import { SettingsView } from './views/SettingsView';
import { useSSE } from './hooks/useSSE';
import type { BoothData } from './types';

export const App: React.FC = () => {
  const [currentTab, setCurrentTab] = useState<string>('live');
  const { stats, crates, alerts, booth, connected, lastTickTs, refreshCrates, refreshBooth } = useSSE();
  const [toast, setToast] = useState<{ message: string; type: 'success' | 'error' | 'info' } | null>(null);

  // Sync client URL with tab on navigation
  useEffect(() => {
    const path = window.location.pathname.replace(/^\//, '');
    if (['quality', 'dispatch', 'audit', 'analytics', 'settings'].includes(path)) {
      setCurrentTab(path);
    }
  }, []);

  const handleTabChange = (tab: string) => {
    setCurrentTab(tab);
    const newPath = tab === 'live' ? '/' : `/${tab}`;
    window.history.pushState(null, '', newPath);
  };

  const showToast = (message: string, type: 'success' | 'error' | 'info' = 'info') => {
    setToast({ message, type });
    setTimeout(() => setToast(null), 3000);
  };

  // Trigger manual crate inspection
  const handleTriggerInspection = async () => {
    try {
      const res = await fetch('/api/trigger_crate', { method: 'POST' });
      const data = await res.json();
      if (res.ok && data.success) {
        showToast(`Crate ${data.crate.crate_id} inspected successfully!`, 'success');
        refreshCrates();
      } else {
        showToast(data.message || 'No crate detected in inspection zone.', 'error');
      }
    } catch (err: any) {
      showToast(`Trigger error: ${err.message}`, 'error');
    }
  };

  // Reset shift production statistics
  const handleResetShift = async () => {
    try {
      const res = await fetch('/api/reset_shift', { method: 'POST' });
      const data = await res.json();
      if (res.ok && data.success) {
        showToast('Shift production counters reset successfully.', 'success');
        refreshCrates();
      } else {
        showToast(data.message || 'Failed to reset shift.', 'error');
      }
    } catch (err: any) {
      showToast(`Reset error: ${err.message}`, 'error');
    }
  };

  // Update settings (confidence, auto-log, camera)
  const handleUpdateSettings = async (newSettings: {
    confidence_threshold?: number;
    auto_log_enabled?: boolean;
    camera_index?: string | number;
  }) => {
    try {
      const res = await fetch('/api/settings', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(newSettings),
      });
      const data = await res.json();
      if (res.ok && data.success) {
        showToast(data.message || 'Settings updated.', 'success');
      } else {
        showToast(data.message || 'Failed to update settings.', 'error');
      }
    } catch (err: any) {
      showToast(`Settings error: ${err.message}`, 'error');
    }
  };

  // Update vehicle booth delivery requirements
  const handleUpdateBooth = async (boothPayload: Partial<BoothData>) => {
    try {
      const res = await fetch('/api/booth', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(boothPayload),
      });
      const data = await res.json();
      if (res.ok && data.success) {
        showToast('Booth loading indent updated.', 'success');
        refreshBooth();
      } else {
        showToast('Failed to update booth indent.', 'error');
      }
    } catch (err: any) {
      showToast(`Booth error: ${err.message}`, 'error');
    }
  };

  // Reset booth loaded pouch tally
  const handleResetBoothLoaded = async () => {
    try {
      const res = await fetch('/api/booth', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ reset_loaded: true }),
      });
      const data = await res.json();
      if (res.ok && data.success) {
        showToast('Vehicle loading tally reset for new truck.', 'success');
        refreshBooth();
      }
    } catch (err: any) {
      showToast(`Reset error: ${err.message}`, 'error');
    }
  };

  return (
    <div className="min-h-screen bg-slate-50 text-slate-800 flex flex-col selection:bg-sky-500 selection:text-white">
      {/* Top Navigation */}
      <Navbar
        currentTab={currentTab}
        setCurrentTab={handleTabChange}
        stats={stats}
        connected={connected}
        lastTickTs={lastTickTs}
      />

      {/* Main Container */}
      <main className="flex-1 max-w-7xl w-full mx-auto px-4 sm:px-6 lg:px-8 py-5">
        {/* Production KPI Summary Strip */}
        <KpiStrip stats={stats} />

        {/* Dynamic Route View */}
        {currentTab === 'live' && (
          <LiveOperations
            stats={stats}
            alerts={alerts}
            onTriggerInspection={handleTriggerInspection}
            onResetShift={handleResetShift}
          />
        )}

        {currentTab === 'quality' && <QualityControl stats={stats} />}

        {currentTab === 'dispatch' && (
          <DispatchBooth
            booth={booth}
            onUpdateBooth={handleUpdateBooth}
            onResetLoaded={handleResetBoothLoaded}
          />
        )}

        {currentTab === 'audit' && <AuditLog crates={crates} />}

        {currentTab === 'analytics' && <AnalyticsView stats={stats} />}

        {currentTab === 'settings' && (
          <SettingsView
            stats={stats}
            onUpdateSettings={handleUpdateSettings}
          />
        )}
      </main>

      {/* Modern Industrial Toast Notification */}
      {toast && (
        <div className="fixed bottom-5 right-5 z-50 animate-in fade-in slide-in-from-bottom-3 duration-200">
          <div
            className={`px-4 py-2.5 rounded-xl shadow-lg border text-xs font-semibold flex items-center gap-2 ${
              toast.type === 'success'
                ? 'bg-white border-emerald-400 text-emerald-800 shadow-emerald-500/10'
                : toast.type === 'error'
                ? 'bg-white border-rose-400 text-rose-800 shadow-rose-500/10'
                : 'bg-white border-sky-300 text-sky-900 shadow-sky-500/10'
            }`}
          >
            <span>{toast.message}</span>
          </div>
        </div>
      )}
    </div>
  );
};
