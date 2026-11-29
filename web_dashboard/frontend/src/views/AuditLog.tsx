import { useMemo, useRef, useState } from 'react';
import * as Dialog from '@radix-ui/react-dialog';
import { Download, ImageOff, X } from 'lucide-react';
import { DashboardFilterMenu } from '@/components/block/dashboard-shell';
import { count, currency, volume } from '../lib/format';
import type { CrateRecord } from '../types';

const pageSize = 15;
const verdictOptions = [
  { value: 'all', label: 'All' },
  { value: 'pass', label: 'Passed' },
  { value: 'warn', label: 'Warnings' },
  { value: 'defect', label: 'Defects' },
];

function Snapshot({ src, detail = false }: { src?: string; detail?: boolean }) {
  const [failed, setFailed] = useState(false);
  if (!src || failed) {
    return <span className={`flex items-center justify-center gap-2 bg-slate-100 text-slate-700 ${detail ? 'min-h-32 p-4 text-sm' : 'h-10 w-15 rounded' }`}>
      <ImageOff aria-hidden="true" className="size-4" />{detail ? 'Snapshot unavailable' : <span className="sr-only">Thumbnail unavailable</span>}
    </span>;
  }
  return (
    <img
      src={src}
      alt={detail ? 'Inspection snapshot of the milk crate' : ''}
      loading={detail ? 'eager' : 'lazy'}
      decoding="async"
      onError={() => setFailed(true)}
      className={detail ? 'mx-auto max-h-[42dvh] w-full object-contain' : 'h-10 w-15 rounded object-cover'}
    />
  );
}

function Verdict({ crate }: { crate: CrateRecord }) {
  const tone = crate.verdict_level === 'pass' ? 'border-emerald-200 bg-emerald-50 text-emerald-900'
    : crate.verdict_level === 'warn' ? 'border-amber-200 bg-amber-50 text-amber-900'
    : crate.verdict_level === 'defect' ? 'border-rose-200 bg-rose-50 text-rose-900'
    : 'border-slate-200 bg-slate-50 text-slate-800';
  return <span className={`inline-flex rounded-md border px-2 py-1 text-xs font-semibold ${tone}`}>{crate.verdict}</span>;
}

export function AuditLog({ crates, unavailable, loaded }: { crates: CrateRecord[]; unavailable: boolean; loaded: boolean }) {
  const [search, setSearch] = useState('');
  const [verdict, setVerdict] = useState('all');
  const [page, setPage] = useState(1);
  const [exporting, setExporting] = useState(false);
  const [exportError, setExportError] = useState('');
  const [selected, setSelected] = useState<CrateRecord | null>(null);
  const opener = useRef<HTMLButtonElement | null>(null);
  const searchInput = useRef<HTMLInputElement | null>(null);
  const filtered = useMemo(() => {
    const query = search.trim().toLowerCase();
    return crates.filter((crate) => (
      (verdict === 'all' || crate.verdict_level === verdict)
      && (crate.crate_id.toLowerCase().includes(query) || crate.dominant_name.toLowerCase().includes(query))
    ));
  }, [crates, search, verdict]);
  const totalPages = Math.max(1, Math.ceil(filtered.length / pageSize));
  const currentPage = Math.min(page, totalPages);
  const firstIndex = (currentPage - 1) * pageSize;
  const visible = filtered.slice(firstIndex, firstIndex + pageSize);

  async function exportShift() {
    setExporting(true);
    setExportError('');
    try {
      const response = await fetch('/api/export_csv');
      if (response.status === 404) {
        setExportError('No audit records are available to export.');
        return;
      }
      if (!response.ok || !response.headers.get('content-type')?.includes('text/csv')) {
        throw new Error('CSV download failed.');
      }
      const url = URL.createObjectURL(await response.blob());
      const link = document.createElement('a');
      const filename = response.headers.get('content-disposition')?.match(/filename="?([\w.-]+\.csv)"?/i)?.[1];
      link.href = url;
      link.download = filename ?? 'shift-audit.csv';
      document.body.append(link);
      link.click();
      link.remove();
      window.setTimeout(() => URL.revokeObjectURL(url), 1000);
    } catch {
      setExportError('The shift CSV could not be downloaded. Try again.');
    } finally {
      setExporting(false);
    }
  }

  return (
    <section className="console-panel overflow-hidden" aria-labelledby="audit-records">
      <div className="space-y-3 border-b border-slate-200 p-4 sm:p-5">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h2 id="audit-records" className="text-lg font-bold">Recent crate inspections</h2>
          <button type="button" className="console-button console-primary" onClick={exportShift} disabled={exporting}>
            <Download aria-hidden="true" className="size-4" />{exporting ? 'Preparing CSV…' : 'Export shift CSV'}
          </button>
        </div>
        {exportError && <p role="alert" className="text-sm font-medium text-rose-800">{exportError}</p>}
        <div className="flex flex-wrap items-center gap-3">
          <label className="w-full space-y-1 text-sm font-semibold sm:max-w-xs">
            <span className="sr-only">Search crate ID or milk variant</span>
            <input ref={searchInput} type="search" className="console-input" placeholder="Search crate ID or milk variant" value={search} onChange={(event) => { setSearch(event.target.value); setPage(1); }} />
          </label>
          <DashboardFilterMenu label="Verdict" value={verdict} options={verdictOptions} onValueChange={(value) => { setVerdict(value); setPage(1); }} />
        </div>
      </div>
      {visible.length ? (
        <div className="overflow-x-auto" role="region" aria-label="Crate inspection table" tabIndex={0}>
          <table className="w-full min-w-195 text-left text-sm">
            <thead className="bg-slate-50 text-slate-700">
              <tr>
                {['Snapshot', 'Crate ID', 'Time', 'Milk variant', 'Pouches', 'Volume', 'Value', 'Verdict'].map((label) => <th key={label} scope="col" className="px-3 py-2 first:pl-4">{label}</th>)}
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-200">
              {visible.map((crate) => (
                <tr key={crate.crate_id} className="hover:bg-blue-50/40">
                  <td className="py-2 pl-4 pr-2">
                    <button
                      type="button"
                      aria-label={`View snapshot for ${crate.crate_id}`}
                      className="rounded"
                      onClick={(event) => { opener.current = event.currentTarget; setSelected(crate); }}
                    >
                      <Snapshot key={crate.thumbnail_url || crate.snapshot_url} src={crate.thumbnail_url || crate.snapshot_url} />
                    </button>
                  </td>
                  <th scope="row" className="whitespace-nowrap px-3 py-2 font-semibold">{crate.crate_id}</th>
                  <td className="px-3 py-2 text-slate-700">{crate.timestamp}</td>
                  <td className="px-3 py-2">{crate.dominant_name}</td>
                  <td className="whitespace-nowrap px-3 py-2">{count(crate.total_packets)} / {count(crate.expected_packets)}</td>
                  <td className="whitespace-nowrap px-3 py-2">{volume(crate.total_liters)} L</td>
                  <td className="px-3 py-2">{currency(crate.total_value_rs)}</td>
                  <td className="px-3 py-2"><Verdict crate={crate} /></td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        <p role="status" className="px-4 py-8 text-sm text-slate-700">
          {unavailable ? 'Inspection records could not be refreshed.' : !loaded ? 'Loading inspection records…' : crates.length ? 'No inspections match these filters.' : 'No inspected crates recorded.'}
        </p>
      )}
      <div className="flex flex-wrap items-center justify-between gap-3 border-t border-slate-200 p-4 text-sm">
        <p>{filtered.length ? `${count(firstIndex + 1)}–${count(firstIndex + visible.length)} of ${count(filtered.length)} records` : '0 records shown'}</p>
        <div className="flex flex-wrap items-center gap-2">
          <button type="button" className="console-button" disabled={currentPage <= 1} onClick={() => setPage(currentPage - 1)}>Previous</button>
          <span>{currentPage} / {totalPages}</span>
          <button type="button" className="console-button" disabled={currentPage >= totalPages} onClick={() => setPage(currentPage + 1)}>Next</button>
        </div>
      </div>

      <Dialog.Root open={Boolean(selected)} onOpenChange={(open) => { if (!open) setSelected(null); }}>
        <Dialog.Portal>
          <Dialog.Overlay className="fixed inset-0 z-50 bg-slate-950/65" />
          <Dialog.Content
            aria-describedby={undefined}
            className="fixed inset-x-4 top-1/2 z-50 mx-auto max-h-[calc(100dvh-2rem)] max-w-3xl -translate-y-1/2 overflow-auto rounded-xl bg-white p-4 shadow-xl sm:p-6"
            onCloseAutoFocus={(event) => {
              event.preventDefault();
              (opener.current?.isConnected ? opener.current : searchInput.current)?.focus();
            }}
          >
            {selected && (
              <div className="space-y-4">
                <div className="flex items-start justify-between gap-4">
                  <div>
                    <Dialog.Title className="mb-2 text-xl font-bold">Crate {selected.crate_id}</Dialog.Title>
                    <Verdict crate={selected} />
                  </div>
                  <Dialog.Close asChild>
                    <button type="button" className="console-button" aria-label="Close snapshot"><X aria-hidden="true" className="size-4" /></button>
                  </Dialog.Close>
                </div>
                <div className="overflow-hidden rounded-lg bg-slate-950">
                  <Snapshot key={selected.crate_id} src={selected.snapshot_url} detail />
                </div>
                <dl className="grid grid-cols-2 gap-3 sm:grid-cols-4">
                  {Object.entries({
                    'Inspection time': selected.timestamp,
                    'Verified pouches': `${count(selected.verified_packets ?? selected.total_packets)} / ${count(selected.expected_packets)}`,
                    'Crate volume': `${volume(selected.total_liters)} L`,
                    'Retail value': currency(selected.total_value_rs),
                  }).map(([label, value]) => (
                    <div key={label} className="rounded-lg border border-slate-200 bg-slate-50 p-3 text-sm">
                      <dt className="text-slate-700">{label}</dt><dd className="font-bold">{value}</dd>
                    </div>
                  ))}
                </dl>
                {selected.overlap_note && <p className="rounded-lg border border-blue-200 bg-blue-50 p-3 text-sm">{selected.overlap_note}</p>}
              </div>
            )}
          </Dialog.Content>
        </Dialog.Portal>
      </Dialog.Root>
    </section>
  );
}
