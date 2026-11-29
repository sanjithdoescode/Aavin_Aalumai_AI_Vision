import { useEffect, useState, type ComponentProps, type ReactNode } from 'react';
import { Activity, BarChart3, ClipboardCheck, FileSpreadsheet, Settings, Tv } from 'lucide-react';
import {
  DashboardPopover, DashboardPopoverContent, DashboardPopoverTrigger, DashboardShell,
} from '@/components/block/dashboard-shell';
import { NotificationBell } from '@/components/ui/notification-bell';
import { alertKey } from '../lib/format';
import logo from '../assets/aavin_aalumai_logo.jpg';
import type { AlertItem } from '../types';

const operationItems = [
  { id: '/', label: 'Live Operations', icon: Activity },
  { id: '/quality', label: 'Quality & 12 L Compliance', icon: ClipboardCheck },
];
const reviewItems = [
  { id: '/audit', label: 'Audit Log', icon: FileSpreadsheet },
  { id: '/analytics', label: 'Shift Analytics', icon: BarChart3 },
  { id: '/settings', label: 'Settings & Diagnostics', icon: Settings },
];
const navigation = [
  { id: 'operations', title: 'Operations', items: operationItems.map((item) => ({ ...item, href: item.id })) },
  { id: 'review', title: 'Review & setup', items: reviewItems.map((item) => ({ ...item, href: item.id })) },
];
const pages = [...operationItems, ...reviewItems];

export function useDashboardPath() {
  const [path, setPath] = useState(window.location.pathname);
  useEffect(() => {
    const syncPath = () => setPath(window.location.pathname);
    window.addEventListener('popstate', syncPath);
    return () => window.removeEventListener('popstate', syncPath);
  }, []);
  return pages.some((item) => item.id === path) ? path : '/';
}

function DashboardLink({ href, onClick, ...props }: ComponentProps<'a'> & { href: string }) {
  return <a {...props} href={href} onClick={(event) => {
    onClick?.(event);
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    if (window.location.pathname !== href) {
      window.history.pushState(null, '', href);
      window.dispatchEvent(new PopStateEvent('popstate'));
    }
  }} />;
}

function RecentAlerts({ alerts, unavailable }: { alerts: AlertItem[]; unavailable: boolean }) {
  const [seen, setSeen] = useState(new Set<string>());
  const [open, setOpen] = useState(false);

  useEffect(() => {
    if (open) setSeen(new Set(alerts.map(alertKey)));
  }, [alerts, open]);

  const unread = alerts.filter((item) => !seen.has(alertKey(item))).length;

  return (
    <DashboardPopover open={open} onOpenChange={setOpen}>
      <DashboardPopoverTrigger asChild>
        <NotificationBell count={unread} size={40} aria-label={`Recent alerts, ${unread} unread`} />
      </DashboardPopoverTrigger>
      <DashboardPopoverContent align="end" className="w-[min(22rem,calc(100vw-2rem))] p-4">
        <h2 className="text-base font-bold">Recent alerts</h2>
        {unavailable && <p className="mt-2 text-sm text-amber-900">Alert history could not be refreshed.</p>}
        {alerts.length ? (
          <ul className="mt-2 max-h-72 divide-y divide-slate-200 overflow-y-auto">
            {alerts.map((alert) => (
              <li key={alertKey(alert)} className="py-2 text-sm">
                <span className="block break-words font-medium">{alert.message}</span>
                <span className="text-slate-600">{alert.timestamp}</span>
              </li>
            ))}
          </ul>
        ) : !unavailable && <p className="mt-2 text-sm text-slate-600">No alerts to show.</p>}
      </DashboardPopoverContent>
    </DashboardPopover>
  );
}

export function Navbar({ path, live, connectionLabel, alerts, alertsUnavailable, children }: {
  path: string;
  live: boolean;
  connectionLabel: string;
  alerts: AlertItem[];
  alertsUnavailable: boolean;
  children: ReactNode;
}) {
  return (
    <div className="dashboard-frame h-dvh">
      <a className="sr-only focus:not-sr-only focus:absolute focus:z-50 focus:bg-white focus:p-3" href="#dashboard-content">Skip to content</a>
      <DashboardShell
        brand={{
          name: 'Aavin Aalumai',
          description: 'Aavin Madurai',
          logo: <img src={logo} alt="" className="size-10 rounded-lg object-contain" />,
        }}
        navigation={navigation}
        activeItemId={path}
        linkComponent={DashboardLink}
        title={<>
          <span className="mobile-site-label">Aavin Madurai</span>
          {pages.find((item) => item.id === path)?.label}
        </>}
        defaultSidebarWidth={252}
        minSidebarWidth={236}
        maxSidebarWidth={320}
        headerActions={
          <div className="flex shrink-0 items-center gap-2 sm:gap-3">
            <span role="status" className={`connection-badge ${live ? 'connection-live' : 'connection-waiting'}`}>
              <span aria-hidden="true" />
              {connectionLabel}
            </span>
            <RecentAlerts alerts={alerts} unavailable={alertsUnavailable} />
            <a href="/monitor" target="_blank" rel="noreferrer" className="console-button" aria-label="Open overhead kiosk in a new tab">
              <Tv aria-hidden="true" className="size-4" />
              <span className="hidden lg:inline">Overhead kiosk</span>
            </a>
          </div>
        }
      >
        <main id="dashboard-content" tabIndex={-1} className="mx-auto w-full max-w-[100rem] space-y-5 px-4 py-4 sm:px-6 sm:py-6">
          {children}
        </main>
      </DashboardShell>
    </div>
  );
}
