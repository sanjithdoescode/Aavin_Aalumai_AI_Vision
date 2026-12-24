import { memo, useCallback, useEffect, useState, type ReactNode } from 'react';
import { Tv } from 'lucide-react';
import { DashboardShell } from '@/components/block/dashboard-shell';
import { RailToc, type RailTocItem } from '@/components/ui/rail-toc';
import logo from '../assets/aavin_aalumai_logo.jpg';

const railItems: RailTocItem[] = [
  { id: '/', label: 'Live Operations', depth: 0 },
  { id: '/quality', label: 'Quality & 12 L Compliance', depth: 1 },
  { id: '/audit', label: 'Audit Log', depth: 1 },
  { id: '/analytics', label: 'Shift Analytics', depth: 1 },
  { id: '/settings', label: 'Settings & Diagnostics', depth: 0 },
];

const navigation = [
  { id: 'console', title: 'Console', items: railItems.map((item) => ({ id: item.id, label: item.label, href: item.id })) },
];

const brand = {
  name: 'Aavin Aalumai',
  description: 'Aavin Madurai',
  logo: <img src={logo} alt="" className="size-10 rounded-lg object-contain" />,
};

export function useDashboardPath() {
  const [path, setPath] = useState(window.location.pathname);
  useEffect(() => {
    const syncPath = () => setPath(window.location.pathname);
    window.addEventListener('popstate', syncPath);
    return () => window.removeEventListener('popstate', syncPath);
  }, []);
  return railItems.some((item) => item.id === path) ? path : '/';
}

export function navigateTo(href: string) {
  if (window.location.pathname !== href) {
    window.history.pushState(null, '', href);
    window.dispatchEvent(new PopStateEvent('popstate'));
  }
}

export const Navbar = memo(function Navbar({ path, live, degraded = false, connectionLabel, authControls, children }: {
  path: string;
  live: boolean;
  degraded?: boolean;
  connectionLabel: string;
  authControls?: ReactNode;
  children: ReactNode;
}) {
  const renderNavigation = useCallback(({ activeItemId, onSelect }: { activeItemId?: string; onSelect: (id: string) => void }) => (
    <div className="px-4 py-4">
      <RailToc
        title="Operations Rail"
        items={railItems}
        activeId={activeItemId}
        className="w-full [--rail:#165bbb]"
        onSelectItem={(item) => {
          navigateTo(item.id);
          onSelect(item.id);
        }}
      />
    </div>
  ), []);

  return (
    <div className="dashboard-frame h-dvh">
      <a className="sr-only focus:not-sr-only focus:absolute focus:z-50 focus:bg-white focus:p-3" href="#dashboard-content">Skip to content</a>
      <DashboardShell
        brand={brand}
        navigation={navigation}
        activeItemId={path}
        renderNavigation={renderNavigation}
        title={<>
          <span className="mobile-site-label">Aavin Madurai</span>
          {railItems.find((item) => item.id === path)?.label}
        </>}
        defaultSidebarWidth={252}
        minSidebarWidth={236}
        maxSidebarWidth={320}
        headerActions={
          <div className="flex shrink-0 items-center gap-2 sm:gap-3">
            {authControls}
            <span role="status" className={`connection-badge ${live && !degraded ? 'connection-live' : 'connection-waiting'}`}>
              <span aria-hidden="true" />
              {connectionLabel}
            </span>
            <a href="/monitor" target="_blank" rel="noreferrer" className="console-button" aria-label="Open overhead kiosk in a new tab">
              <Tv aria-hidden="true" className="size-4" />
              <span className="hidden lg:inline">Overhead kiosk</span>
            </a>
          </div>
        }
      >
        <main id="dashboard-content" tabIndex={-1} className="mx-auto w-full max-w-[100rem] space-y-5 px-4 pt-4 pb-28 sm:px-6 sm:pt-6 sm:pb-28">
          {children}
        </main>
      </DashboardShell>
    </div>
  );
});
