import { memo, useState } from 'react';
import { ArrowRight, History, ListFilter } from 'lucide-react';
import { EmptyState, VariantMark, Verdict } from './ui/operations';
import { navigateTo } from './Navbar';
import { count, volume } from '@/lib/format';
import type { CrateRecord } from '@/types';

function isIssue(crate: CrateRecord) {
  return crate.verdict_level === 'warn' || crate.verdict_level === 'defect';
}

function InspectionHistory({ crates }: { crates: CrateRecord[] }) {
  const [issuesOnly, setIssuesOnly] = useState(false);
  const issues = crates.filter(isIssue);
  const rows = (issuesOnly ? issues : crates).slice(0, 5);

  return (
    <>
      <div className="history-toolbar">
        <p id="history-scope">
          {count(issues.length)} {issues.length === 1 ? 'issue' : 'issues'} in the last {count(crates.length)} {crates.length === 1 ? 'crate' : 'crates'}
        </p>
        <div className="history-track" aria-hidden="true">
          <small>Latest</small>
          {crates.map(crate => (
            <span key={recordKey(crate)} data-level={crate.verdict_level}
              title={`${crate.timestamp} · ${crate.verdict}`} />
          ))}
        </div>
        <button type="button" className="control control-sm control-secondary"
          aria-pressed={issuesOnly} aria-describedby="history-scope" onClick={() => setIssuesOnly(!issuesOnly)}>
          <ListFilter aria-hidden="true" size={16} />Issues only
        </button>
      </div>
      {!rows.length ? <EmptyState>No warnings or defects in recent inspections.</EmptyState> : (
        <table className="records-table recent-table" aria-labelledby="recent-heading">
          <caption className="sr-only">
            {issuesOnly ? 'Latest warnings and defects' : 'Latest inspections'}, newest first. Showing {rows.length} records.
          </caption>
          <thead>
            <tr><th>Crate ID</th><th>Time</th><th>Milk variant</th><th>Pouches</th><th>Volume</th><th>Verdict</th></tr>
          </thead>
          <tbody>
            {rows.map(crate => (
              <tr key={recordKey(crate)}>
                <th scope="row">{crate.crate_id}</th>
                <td>{crate.timestamp}</td>
                <td><span className="record-variant"><VariantMark sku={crate.dominant_id} />{crate.dominant_name}</span></td>
                <td>{count(crate.verified_packets ?? crate.total_packets)} / {count(crate.expected_packets)}</td>
                <td>{volume(crate.total_liters)} L</td>
                <td><Verdict crate={crate} /></td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </>
  );
}

function recordKey(crate: CrateRecord) {
  return JSON.stringify([crate.crate_id, crate.db_row_id ?? crate.timestamp]);
}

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
      ) : <InspectionHistory crates={crates} />}
    </section>
  );
});
