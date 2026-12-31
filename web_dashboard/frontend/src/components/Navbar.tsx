import { memo, useEffect, useState, type ReactNode } from 'react';
import { AlertTriangle, ArrowRight, ArrowUpRight, Bell, BellOff, CircleAlert, Info, X, ChartColumn, ClipboardList, ScanLine, Settings2, ShieldCheck, Tv } from 'lucide-react';
import { DashboardShell } from '@/components/block/dashboard-shell';
import { EmptyState } from '@/components/ui/operations';
import { alertKey } from '@/lib/format';
import type { AlertItem } from '@/types';
import logo from '../assets/aavin-mark.jpg';
import '../styles/console.css';

const navigation = [
  { id: 'production', title: 'Production', items: [
    { id: '/', label: 'Live Operations', icon: ScanLine },
    { id: '/quality', label: 'Quality Control', icon: ShieldCheck },
    { id: '/audit', label: 'Audit Log', icon: ClipboardList },
    { id: '/analytics', label: 'Shift Analytics', icon: ChartColumn },
  ] },
  { id: 'system', title: 'System', items: [
    { id: '/settings', label: 'Settings & Diagnostics', icon: Settings2 },
  ] },
];
const routes = navigation.flatMap(group => group.items);

const brand = {
  name: 'Aavin Aalumai',
  description: 'Aavin Madurai',
  logo: <img src={logo} alt="" width="42" height="42" className="rounded-full" />,
};

export function useDashboardPath() {
  const [path, setPath] = useState(window.location.pathname);
  useEffect(() => {
    const syncPath = () => setPath(window.location.pathname);
    window.addEventListener('popstate', syncPath);
    return () => window.removeEventListener('popstate', syncPath);
  }, []);
  const current = routes.find(item => item.id === path) ?? routes[0];
  useEffect(() => {
    document.title = `${current.label} | ${brand.name} · ${brand.description}`;
  }, [current]);
  return current.id;
}

export function navigateTo(href: string) {
  if (window.location.pathname + window.location.search !== href) {
    window.history.pushState(null, '', href);
    window.dispatchEvent(new PopStateEvent('popstate'));
  }
}

function renderNavigation({ activeItemId, onSelect }: { activeItemId?: string; onSelect: (id: string) => void }) {
  return (
    <div className="site-nav">
      {navigation.map(group => (
        <div key={group.id}>
          <p>{group.title}</p>
          {group.items.map(({ id, label, icon: Icon }) => (
            <a key={id} href={id} aria-current={activeItemId === id ? 'page' : undefined}
              onClick={event => {
                if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
                event.preventDefault();
                navigateTo(id);
                onSelect(id);
              }}>
              <Icon aria-hidden="true" size={19} />{id === '/settings' ? 'Settings' : label}
            </a>
          ))}
        </div>
      ))}
    </div>
  );
}

export const Alerts = memo(function Alerts({ alerts, unavailable }: { alerts: AlertItem[]; unavailable: boolean }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" popoverTarget="recent-alerts" className="alert-trigger"
        aria-label={unavailable ? 'Alerts unavailable' : `Recent alerts (${alerts.length})`}>
        <Bell aria-hidden="true" size={19} />
        {(!!alerts.length || unavailable) && <span>{unavailable ? '!' : alerts.length}</span>}
      </button>
      <span className="sr-only" role="status">{unavailable ? 'Alerts unavailable' : alerts[0]?.message}</span>
      <section id="recent-alerts" popover="auto" onToggle={event => setOpen(event.newState === 'open')}
        aria-labelledby="alerts-heading" className="console-panel">
        <div className="panel-heading">
          <h2 id="alerts-heading">Recent alerts</h2>
          <button type="button" aria-label="Close alerts" className="control control-ghost control-icon"
            popoverTarget="recent-alerts" popoverTargetAction="hide"><X aria-hidden="true" size={17} /></button>
        </div>
        {unavailable && <EmptyState error>Alerts unavailable</EmptyState>}
        {!unavailable && !alerts.length && (
          <div className="empty-state"><BellOff aria-hidden="true" size={20} />All caught up</div>
        )}
        <ul>
          {open && alerts.map(alert => {
            const error = ['error', 'defect', 'critical'].includes(alert.level);
            const warning = ['warn', 'warning'].includes(alert.level);
            const Icon = error ? CircleAlert : warning ? AlertTriangle : Info;
            return (
              <li key={alertKey(alert)} data-level={error ? 'defect' : warning ? 'warn' : undefined}>
                <Icon aria-hidden="true" size={18} />
                <div><strong>{alert.message}</strong>
                  <p>{alert.crate_id && alert.crate_id !== 'N/A' && `Crate ${alert.crate_id} · `}{alert.timestamp}</p>
                </div>
              </li>
            );
          })}
        </ul>
        <button type="button" popoverTarget="recent-alerts" popoverTargetAction="hide"
          onClick={() => navigateTo('/audit')} className="audit-link">View audit log <ArrowRight aria-hidden="true" size={15} /></button>
      </section>
    </>
  );
});

export const Navbar = memo(function Navbar({ path, live, degraded = false, connectionLabel, authControls, alerts, children }: {
  path: string;
  live: boolean;
  degraded?: boolean;
  connectionLabel: string;
  authControls?: ReactNode;
  alerts?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="dashboard-frame h-dvh">
      <a className="sr-only focus:not-sr-only focus:absolute focus:z-50 focus:bg-white focus:p-3" href="#dashboard-content">Skip to content</a>
      <DashboardShell
        brand={brand}
        navigation={navigation}
        activeItemId={path}
        renderNavigation={renderNavigation}
        title={routes.find((item) => item.id === path)?.label}
        defaultSidebarWidth={224}
        minSidebarWidth={216}
        maxSidebarWidth={320}
        headerActions={
          <div className="site-actions">
            <span role="status" className={`connection-badge ${live && !degraded ? 'connection-live' : 'connection-waiting'}`}>
              <span aria-hidden="true" />{connectionLabel}
            </span>
            {alerts}
            {authControls}
            <a href="/monitor" target="_blank" rel="noreferrer" className="console-button" aria-label="Open overhead kiosk in a new tab">
              <Tv aria-hidden="true" size={17} />
              <span className="hidden sm:inline">Overhead kiosk</span>
              <ArrowUpRight aria-hidden="true" size={15} className="hidden sm:inline" />
            </a>
          </div>
        }
      >
        <main id="dashboard-content" tabIndex={0} className="mx-auto w-full max-w-[100rem] space-y-5">
          {children}
        </main>
      </DashboardShell>
    </div>
  );
});
