import { memo } from 'react';
import { EmptyState, Verdict } from './ui/operations';
import { ArrowRight, History } from 'lucide-react';
import { navigateTo } from './Navbar';
import { count, volume } from '@/lib/format';
import type { CrateRecord } from '@/types';

export const RecentInspections = memo(function RecentInspections({ crates, loaded, unavailable }: {
  crates: CrateRecord[];
  loaded: boolean;
  unavailable: boolean;
}) {
  return (
    <section aria-labelledby="recent-heading" className="console-panel overflow-hidden">
      <div className="panel-heading">
        <h2 id="recent-heading"><History aria-hidden="true" />Recent inspections</h2>
        <a href="/audit?recent" className="audit-link"
          onClick={event => {
            if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
            event.preventDefault();
            navigateTo('/audit?recent');
          }}>View audit log <ArrowRight aria-hidden="true" size={16} /></a>
      </div>
      {unavailable || !crates.length ? (
        <EmptyState busy={!loaded && !unavailable} error={unavailable}>
          {unavailable ? 'Recent inspections unavailable.' : loaded ? 'No inspections recorded yet.' : 'Loading recent inspections…'}
        </EmptyState>
      ) : (
        <table className="records-table recent-table" aria-labelledby="recent-heading">
          <thead>
            <tr><th>Crate ID</th><th>Time</th><th>Milk variant</th><th>Pouches</th><th>Volume</th><th>Verdict</th></tr>
          </thead>
          <tbody>
            {crates.slice(0, 5).map(crate => (
              <tr key={JSON.stringify([crate.crate_id, crate.db_row_id ?? crate.timestamp])}>
                <th scope="row">{crate.crate_id}</th>
                <td>{crate.timestamp}</td>
                <td>{crate.dominant_name}</td>
                <td>{count(crate.verified_packets ?? crate.total_packets)} / {count(crate.expected_packets)}</td>
                <td>{volume(crate.total_liters)} L</td>
                <td><Verdict crate={crate} /></td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
});
