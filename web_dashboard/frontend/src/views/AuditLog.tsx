import '../styles/audit.css';
import { EmptyState, Meter, Verdict } from '@/components/ui/operations';
import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { showDialog } from '@/components/ui/dialog';
import { ArrowLeft, ChevronLeft, ChevronRight, Search, History, Clock, Download, FolderOpen, ImageOff, RefreshCw, X } from 'lucide-react';
import { Button } from '@/components/motion/button/base';
import { AnimatedCounter } from '@/components/ui/animated-counter';
import { getAuthGeneration, getJson } from '../lib/api';
import { count, currency, volume } from '../lib/format';
import type {
  CrateRecord,
  DayFolderNode,
  LogsHierarchy,
  MonthFolderNode,
  ShiftFolderNode,
  WeekFolderNode,
} from '../types';

const DashboardFilterMenu = lazy(() => import('@/components/block/dashboard-filter-menu')
  .then(menu => ({ default: menu.DashboardFilterMenu })));

const pageSize = 15;
const verdictOptions = [
  { value: 'all', label: 'All' },
  { value: 'pass', label: 'Passed' },
  { value: 'warn', label: 'Warnings' },
  { value: 'defect', label: 'Defects' },
];

type FolderSelection = {
  month: string;
  week: string;
  day: string;
  shift: string;
};

function Snapshot({ src, detail = false }: { src?: string; detail?: boolean }) {
  const [failed, setFailed] = useState(false);
  if (!src || failed) {
    return (
      <span className={`flex items-center justify-center gap-2 bg-slate-100 text-slate-700 ${detail ? 'min-h-32 p-4 text-sm' : 'h-10 w-15 rounded'}`}>
        <ImageOff aria-hidden="true" className="size-4" />
        {detail ? 'Snapshot unavailable' : <span className="sr-only">Thumbnail unavailable</span>}
      </span>
    );
  }
  return (
    <img
      src={src}
      alt={detail ? 'Inspection snapshot of the milk crate' : ''}
      width={detail ? undefined : 64}
      height={detail ? undefined : 40}
      loading={detail ? 'eager' : 'lazy'}
      decoding="async"
      onError={() => setFailed(true)}
      className={detail ? 'mx-auto max-h-[42dvh] w-full object-contain' : 'h-10 w-15 rounded object-cover'}
    />
  );
}

function FolderCard({
  title,
  subtitle,
  badge,
  active = false,
  selected = false,
  crateCount,
  passedCount,
  defectCount,
  totalLiters,
  onSelect,
}: {
  title: string;
  subtitle?: string;
  badge?: string;
  active?: boolean;
  selected?: boolean;
  crateCount: number;
  passedCount: number;
  defectCount: number;
  totalLiters: number;
  onSelect: () => void;
}) {
  return (
    <button type="button" aria-label={`Open ${title}, ${subtitle}, ${count(crateCount)} crates, ${count(passedCount)} passed, ${count(defectCount)} issues, ${volume(totalLiters)} L`}
      aria-current={selected || undefined} onClick={onSelect}
      className="shift-folder" data-active={active}>
      <span className="folder-title">
        <FolderOpen aria-hidden="true" size={21} />
        <span>{title}<small>{subtitle}</small></span>
        {badge && <span className="active-folder">{badge}</span>}
        <ChevronRight size={16} aria-hidden="true" />
      </span>
      <span className="folder-totals">
        <span><strong>{count(crateCount)}</strong> crates</span>
        <span>{volume(totalLiters)} L</span>
      </span>
      <Meter tone="pass" percent={crateCount ? 100 * passedCount / crateCount : 0} />
      <span className="folder-results">
        <span>{count(passedCount)} passed</span>
        <span className={defectCount ? 'field-error' : ''}>{count(defectCount)} issues</span>
      </span>
    </button>
  );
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

  const [hierarchy, setHierarchy] = useState<LogsHierarchy | null>(null);
  const [hierarchyLoading, setHierarchyLoading] = useState(true);
  const [hierarchyError, setHierarchyError] = useState('');
  const [authRequired, setAuthRequired] = useState(false);
  const [monthId, setMonthId] = useState<string | null>(null);
  const [weekId, setWeekId] = useState<string | null>(null);
  const [dayId, setDayId] = useState<string | null>(null);
  const [selectedShift, setSelectedShift] = useState<FolderSelection | null>(null);
  const [showRecords, setShowRecords] = useState(() => new URLSearchParams(window.location.search).has('recent'));
  const [foldersExpanded, setFoldersExpanded] = useState(!showRecords);
  const [folderRetryCount, setFolderRetryCount] = useState(0);
  const [folderState, setFolderState] = useState<{
    key: string | null;
    status: 'idle' | 'loading' | 'success' | 'error';
    rows: CrateRecord[];
    error: string;
  }>({ key: null, status: 'idle', rows: [], error: '' });
  const folderSeqRef = useRef(0);
  const hierarchySeqRef = useRef(0);
  const initializedRef = useRef(false);

  const fetchHierarchy = useCallback(async (jumpToCurrent = false, { promptAuth = false } = {}) => {
    const seq = ++hierarchySeqRef.current;
    setHierarchyLoading(true);
    setHierarchyError('');
    try {
      const data = await getJson<LogsHierarchy>('/api/logs/hierarchy', {
        cache: 'no-store',
        promptAuthOn401: promptAuth,
      });
      if (seq !== hierarchySeqRef.current) return;
      setAuthRequired(false);
      setHierarchy(data);
      if ((!initializedRef.current || jumpToCurrent) && data.months.length > 0) {
        initializedRef.current = true;
        const cur = data.current_shift;
        const curMonth = data.months.find((m) => m.id === cur.month) ?? data.months[0];
        const curWeek = curMonth?.weeks.find((w) => w.id === cur.week) ?? curMonth?.weeks[0];
        const curDay = curWeek?.days.find((d) => d.id === cur.day) ?? curWeek?.days[0];
        const curShift = curDay?.shifts.find((s) => s.id === cur.folder) ?? curDay?.shifts[0];
        if (curMonth && curWeek && curDay) {
          setMonthId(curMonth.id);
          setWeekId(curWeek.id);
          setDayId(curDay.id);
          if (jumpToCurrent && curShift) {
            setShowRecords(true);
            setSelectedShift({
              month: curMonth.id,
              week: curWeek.id,
              day: curDay.id,
              shift: curShift.id,
            });
          }
        }
      }
    } catch (err) {
      if (seq !== hierarchySeqRef.current) return;
      const status = (err as { status?: number } | undefined)?.status;
      if (status === 401) {
        setAuthRequired(true);
        setHierarchy(null);
        setHierarchyError('Operator authentication required to view shift logs.');
      } else {
        setHierarchyError('Shift folder hierarchy could not be loaded.');
      }
    } finally {
      if (seq === hierarchySeqRef.current) setHierarchyLoading(false);
    }
  }, []);

  useEffect(() => {
    void fetchHierarchy(false, { promptAuth: false });
    const onAuthChanged = (e: Event) => {
      const detail = (e as CustomEvent<{ authenticated?: boolean }>).detail;
      if (detail?.authenticated === false) {
        hierarchySeqRef.current++;
        setAuthRequired(true);
        setHierarchy(null);
        setSelectedShift(null);
        setSelected(null);
        setFolderState({ key: null, status: 'idle', rows: [], error: '' });
        setHierarchyLoading(false);
        setHierarchyError('Operator authentication required to view shift logs.');
        return;
      }
      void fetchHierarchy(false, { promptAuth: false });
    };
    window.addEventListener('aavin-auth-changed', onAuthChanged);
    return () => window.removeEventListener('aavin-auth-changed', onAuthChanged);
  }, [fetchHierarchy]);

  const activeShiftKey = selectedShift
    ? `${selectedShift.month}/${selectedShift.week}/${selectedShift.day}/${selectedShift.shift}`
    : null;

  useEffect(() => {
    const seq = ++folderSeqRef.current;
    if (!selectedShift || !activeShiftKey) {
      setFolderState({ key: null, status: 'idle', rows: [], error: '' });
      return;
    }
    const controller = new AbortController();
    setFolderState({ key: activeShiftKey, status: 'loading', rows: [], error: '' });
    const params = new URLSearchParams({
      month: selectedShift.month,
      week: selectedShift.week,
      day: selectedShift.day,
      shift: selectedShift.shift,
      limit: '500',
    });
    getJson<CrateRecord[]>(`/api/logs/records?${params.toString()}`, {
      signal: controller.signal,
      cache: 'no-store',
    })
      .then((rows) => {
        if (controller.signal.aborted || folderSeqRef.current !== seq) return;
        setFolderState({ key: activeShiftKey, status: 'success', rows, error: '' });
        setPage(1);
      })
      .catch((err) => {
        if (controller.signal.aborted || folderSeqRef.current !== seq) return;
        const status = (err as { status?: number } | undefined)?.status;
        if (status === 401) {
          setAuthRequired(true);
        }
        const message = err instanceof Error && err.message
          ? err.message
          : 'Shift inspection records could not be loaded.';
        setFolderState({ key: activeShiftKey, status: 'error', rows: [], error: message });
      });
    return () => controller.abort();
  }, [selectedShift, activeShiftKey, folderRetryCount]);

  const activeMonth: MonthFolderNode | undefined = useMemo(
    () => hierarchy?.months?.find((m) => m.id === monthId),
    [hierarchy, monthId],
  );
  const activeWeek: WeekFolderNode | undefined = useMemo(
    () => activeMonth?.weeks?.find((w) => w.id === weekId),
    [activeMonth, weekId],
  );
  const activeDay: DayFolderNode | undefined = useMemo(
    () => activeWeek?.days?.find((d) => d.id === dayId),
    [activeWeek, dayId],
  );

  const activeShiftNode: ShiftFolderNode | undefined = useMemo(() => {
    if (!selectedShift || !hierarchy?.months) return undefined;
    const m = hierarchy.months.find((item) => item.id === selectedShift.month);
    const w = m?.weeks?.find((item) => item.id === selectedShift.week);
    const d = w?.days?.find((item) => item.id === selectedShift.day);
    return d?.shifts?.find((item) => item.id === selectedShift.shift);
  }, [hierarchy, selectedShift]);

  const isFolderStateCurrent = Boolean(activeShiftKey && folderState.key === activeShiftKey);
  const folderLoading = Boolean(selectedShift && (!isFolderStateCurrent || folderState.status === 'loading'));
  const folderError = selectedShift && isFolderStateCurrent && folderState.status === 'error'
    ? folderState.error
    : '';
  const folderRows = selectedShift && isFolderStateCurrent && folderState.status === 'success'
    ? folderState.rows
    : [];
  const displayedCrates = selectedShift ? folderRows : crates;
  const isTruncatedShift = Boolean(
    selectedShift
    && activeShiftNode
    && isFolderStateCurrent
    && folderState.status === 'success'
    && activeShiftNode.crate_count > folderState.rows.length,
  );

  const filtered = useMemo(() => {
    const query = search.trim().toLowerCase();
    return displayedCrates.filter((crate) => (
      (verdict === 'all' || crate.verdict_level === verdict)
      && (crate.crate_id.toLowerCase().includes(query) || crate.dominant_name.toLowerCase().includes(query))
    ));
  }, [displayedCrates, search, verdict]);

  const totalPages = Math.max(1, Math.ceil(filtered.length / pageSize));
  const currentPage = Math.min(page, totalPages);
  const firstIndex = (currentPage - 1) * pageSize;
  const visible = filtered.slice(firstIndex, firstIndex + pageSize);

  function goBack() {
    setSelectedShift(null);
    if (dayId) {
      setDayId(null);
    } else if (weekId) {
      setWeekId(null);
    } else if (monthId) {
      setMonthId(null);
    }
  }

  async function exportShift() {
    setExporting(true);
    setExportError('');
    try {
      const endpoint = selectedShift
        ? `/api/logs/export?${new URLSearchParams(selectedShift).toString()}`
        : '/api/export_csv';
      const response = await fetch(endpoint, { credentials: 'same-origin' });
      if (response.status === 401) {
        setAuthRequired(true);
        window.dispatchEvent(new CustomEvent('aavin-auth-required', { detail: { generation: getAuthGeneration() } }));
        setExportError('Operator authentication required to export shift CSV.');
        return;
      }
      if (response.status === 404) {
        setExportError('No audit records are available to export.');
        return;
      }
      if (response.status === 503) {
        setExportError('Audit database is temporarily unavailable. Try again.');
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

  function closeSnapshot() {
    setSelected(null);
    // The original row may have rotated out while the snapshot was open.
    requestAnimationFrame(() => (opener.current?.isConnected ? opener.current : searchInput.current)?.focus());
  }

  function closeRecords() {
    setShowRecords(false);
    setFoldersExpanded(true);
    setSelectedShift(null);
  }

  const logErrors = hierarchy?.error_count ?? hierarchy?.errors?.length ?? 1;
  const level = activeDay ? 'shifts' : activeWeek ? 'days' : activeMonth ? 'weeks' : 'months';

  return (
    <div className="space-y-5">
      <section className="console-panel overflow-hidden" aria-labelledby="shift-folders">
        <div className="panel-heading">
          <h2 id="shift-folders"><FolderOpen aria-hidden="true" />Shift &amp; archive folders</h2>
          <div className="flex flex-wrap items-center gap-2">
            {hierarchy?.current_shift && (
              <span className="archive-current">
                <Clock aria-hidden="true" size={15} />{hierarchy.current_shift.label} · {hierarchy.current_shift.window}
              </span>
            )}
            <Button
              variant="secondary"
              size="sm"
              onClick={() => void fetchHierarchy(true, { promptAuth: true })}
              disabled={hierarchyLoading}
            >
              <RefreshCw aria-hidden="true" className={`size-4 ${hierarchyLoading ? 'animate-spin' : ''}`} />
              Current shift
            </Button>
            {showRecords ? (
              <Button variant="secondary" size="sm" aria-controls="archive-browser" aria-expanded={foldersExpanded && !hierarchyError} disabled={Boolean(hierarchyError)}
                onClick={() => setFoldersExpanded(!foldersExpanded)}>
                {foldersExpanded ? 'Hide folders' : 'Browse folders'}
              </Button>
            ) : (
              <Button variant="primary" size="sm" onClick={() => { setShowRecords(true); setFoldersExpanded(false); setPage(1); }}>
                <History size={16} aria-hidden="true" />Recent crate inspections
              </Button>
            )}
          </div>
        </div>
        {(hierarchy?.partial || hierarchy?.degraded) && (
          <p role="status" className="notice is-warning m-4">
            Some shift logs could not be repaired or read. Folder totals may be incomplete. The system reported {logErrors} log {logErrors === 1 ? 'error' : 'errors'}.
          </p>
        )}
        {hierarchyError && (
          <div role="alert" className="notice is-defect m-4">
            <span>{hierarchyError}</span>
            {authRequired && (
              <Button
                variant="secondary"
                size="sm"
                onClick={() => window.dispatchEvent(new CustomEvent('aavin-auth-required', { detail: { generation: getAuthGeneration() } }))}
              >
                Unlock
              </Button>
            )}
          </div>
        )}
        <div id="archive-browser" hidden={!foldersExpanded || Boolean(hierarchyError)}>
          <nav aria-label="Log folder breadcrumbs" className="folder-path">
            {monthId && (
              <Button variant="secondary" size="sm" className="mr-1" onClick={goBack} aria-label="Go up one folder level">
                <ArrowLeft aria-hidden="true" className="size-4" />
                Back
              </Button>
            )}
            <Button
              variant="ghost"
              size="sm"
              aria-current={!monthId ? 'location' : undefined}
              onClick={() => { setSelectedShift(null); setMonthId(null); setWeekId(null); setDayId(null); }}
            >
              All Months
            </Button>
            {activeMonth && (
              <>
                <ChevronRight aria-hidden="true" className="size-4 text-slate-400" />
                <Button
                  variant="ghost"
                  size="sm"
                  aria-current={monthId && !weekId ? 'location' : undefined}
                  onClick={() => { setSelectedShift(null); setWeekId(null); setDayId(null); }}
                >
                  {activeMonth.label}
                </Button>
              </>
            )}
            {activeWeek && (
              <>
                <ChevronRight aria-hidden="true" className="size-4 text-slate-400" />
                <Button
                  variant="ghost"
                  size="sm"
                  aria-current={weekId && !dayId ? 'location' : undefined}
                  onClick={() => { setSelectedShift(null); setDayId(null); }}
                >
                  {activeWeek.label}
                </Button>
              </>
            )}
            {activeDay && (
              <>
                <ChevronRight aria-hidden="true" className="size-4 text-slate-400" />
                <span aria-current="location">
                  {activeDay.label}
                </span>
              </>
            )}
          </nav>
          {hierarchyLoading && !hierarchy ? (
            <EmptyState busy>Loading shift folders…</EmptyState>
          ) : !hierarchy?.months.length ? (
            <EmptyState>No shift log folders recorded yet.</EmptyState>
          ) : (
            <div className="archive-folders">
              {level === 'months' && hierarchy.months.map((month) => (
                <FolderCard
                  key={month.id}
                  title={month.label}
                  subtitle={month.id}
                  active={month.id === hierarchy.current_shift.month}
                  crateCount={month.crate_count}
                  passedCount={month.passed_count}
                  defectCount={month.defect_count}
                  totalLiters={month.total_liters}
                  onSelect={() => { setMonthId(month.id); setWeekId(null); setDayId(null); }}
                />
              ))}

              {level === 'weeks' && activeMonth?.weeks.map((week) => (
                <FolderCard
                  key={week.id}
                  title={week.label}
                  subtitle={`${week.days.length} ${week.days.length === 1 ? 'day' : 'days'}`}
                  active={activeMonth.id === hierarchy.current_shift.month && week.id === hierarchy.current_shift.week}
                  crateCount={week.crate_count}
                  passedCount={week.passed_count}
                  defectCount={week.defect_count}
                  totalLiters={week.total_liters}
                  onSelect={() => { setWeekId(week.id); setDayId(null); }}
                />
              ))}

              {level === 'days' && activeWeek?.days.map((day) => (
                <FolderCard
                  key={day.id}
                  title={day.label}
                  subtitle={`${day.shifts.length} ${day.shifts.length === 1 ? 'shift' : 'shifts'}`}
                  active={day.id === hierarchy.current_shift.day}
                  crateCount={day.crate_count}
                  passedCount={day.passed_count}
                  defectCount={day.defect_count}
                  totalLiters={day.total_liters}
                  onSelect={() => setDayId(day.id)}
                />
              ))}

              {level === 'shifts' && activeDay?.shifts.map((shift) => {
                const isSelected = selectedShift?.month === activeMonth?.id
                  && selectedShift?.week === activeWeek?.id
                  && selectedShift?.day === activeDay.id
                  && selectedShift?.shift === shift.id;
                return (
                  <FolderCard
                    key={shift.id}
                    title={shift.label}
                    subtitle={shift.window}
                    badge={shift.is_current ? 'Active' : undefined}
                    active={shift.is_current}
                    selected={isSelected}
                    crateCount={shift.crate_count}
                    passedCount={shift.passed_count}
                    defectCount={shift.defect_count}
                    totalLiters={shift.total_liters}
                    onSelect={() => {
                      if (activeMonth && activeWeek) {
                        setSelectedShift({
                          month: activeMonth.id,
                          week: activeWeek.id,
                          day: activeDay.id,
                          shift: shift.id,
                        });
                        setShowRecords(true);
                      }
                    }}
                  />
                );
              })}
            </div>
          )}
        </div>
      </section>

      {showRecords && (
      <section className="console-panel overflow-hidden" aria-labelledby="audit-records">
        <div>
          <div className="panel-heading">
            <div>
              <h2 id="audit-records"><History aria-hidden="true" />
                {activeShiftNode && activeDay
                  ? `${activeShiftNode.label} inspections · ${activeDay.label}`
                  : 'Recent crate inspections'}
              </h2>
              {activeShiftNode && (
                <div className="mt-0.5 space-y-0.5">
                  <p className="text-sm text-[#475b71]">
                    Window {activeShiftNode.window} · Showing latest <AnimatedCounter value={displayedCrates.length} grouping="indian" /> of{' '}
                    <AnimatedCounter value={activeShiftNode.crate_count} grouping="indian" /> logged crates
                  </p>
                  {isTruncatedShift && (
                    <p role="status" className="notice is-warning">
                      Showing latest {count(folderRows.length)} of {count(activeShiftNode.crate_count)} crates (view truncated). Export shift CSV for full history.
                    </p>
                  )}
                </div>
              )}
            </div>
            <Button variant="ghost" size="icon" onClick={closeRecords} aria-label="Hide crate inspections">
              <X aria-hidden="true" size={18} />
            </Button>
          </div>
          {exportError && <p role="alert" className="field-error mx-5 mt-3">{exportError}</p>}
          <div className="audit-toolbar">
            <label>
              <Search aria-hidden="true" size={17} />
              <span className="sr-only">Search crate ID or milk variant</span>
              <input
                ref={searchInput}
                type="search"
                className="console-input"
                placeholder="Crate ID or milk variant"
                value={search}
                onChange={(event) => { setSearch(event.target.value); setPage(1); }}
              />
            </label>
            <Suspense fallback={<Button size="sm" variant="secondary" disabled>Verdict</Button>}>
              <DashboardFilterMenu
                label="Verdict"
                value={verdict}
                options={verdictOptions}
                onValueChange={(value) => { setVerdict(value); setPage(1); }}
              />
            </Suspense>
            {(search || verdict !== 'all') && (
              <Button variant="ghost" size="sm" onClick={() => { setVerdict('all'); setSearch(''); setPage(1); searchInput.current?.focus(); }}>
                Clear filters
              </Button>
            )}
            <Button variant="primary" className="export-button" onClick={exportShift} disabled={exporting}>
              <Download aria-hidden="true" size={16} />{exporting ? 'Preparing CSV…' : 'Export shift CSV'}
            </Button>
          </div>
        </div>

        {folderLoading ? (
          <EmptyState busy>Loading shift records…</EmptyState>
        ) : folderError ? (
          <div role="alert" className="flex flex-wrap items-center justify-between gap-3 px-4 py-8 text-sm text-rose-800">
            <span>{folderError}</span>
            <Button variant="secondary" size="sm" onClick={() => setFolderRetryCount((n) => n + 1)}>
              <RefreshCw aria-hidden="true" className="size-4" />
              Retry
            </Button>
          </div>
        ) : visible.length ? (
          <div>
            <table className="records-table audit-table" aria-labelledby="audit-records">
              <thead>
                <tr>
                  {['Snapshot', 'Crate ID', 'Time', 'Milk variant', 'Pouches', 'Volume', 'Value', 'Verdict'].map((label) => (
                    <th key={label} scope="col">{label}</th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {visible.map((crate, idx) => (
                  <tr key={`${crate.crate_id}-${crate.timestamp}-${firstIndex + idx}`}>
                    <td>
                      <Button
                        variant="ghost"
                        size="icon"
                        aria-label={`View snapshot for ${crate.crate_id}`}
                        className="snapshot-preview"
                        onClick={(event) => { opener.current = event.currentTarget; setSelected(crate); }}
                      >
                        <Snapshot key={crate.thumbnail_url || crate.snapshot_url} src={crate.thumbnail_url || crate.snapshot_url} />
                      </Button>
                    </td>
                    <th scope="row">{crate.crate_id}</th>
                    <td>{crate.timestamp}</td>
                    <td>{crate.dominant_name}</td>
                    <td><span className="audit-mobile-label" aria-hidden="true">Pouches</span>{count(crate.total_packets)} / {count(crate.expected_packets)}</td>
                    <td><span className="audit-mobile-label" aria-hidden="true">Volume</span>{volume(crate.total_liters)} L</td>
                    <td><span className="audit-mobile-label" aria-hidden="true">Value</span>{currency(crate.total_value_rs)}</td>
                    <td><Verdict crate={crate} /></td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : (
          <EmptyState error={!selectedShift && unavailable} busy={!selectedShift && !loaded && !unavailable}>
            {selectedShift
              ? (displayedCrates.length ? 'No inspections match these filters.' : 'No shift inspection records found.')
              : unavailable ? 'Inspection records could not be refreshed.' : !loaded ? 'Loading inspection records…' : displayedCrates.length ? 'No inspections match these filters.' : 'No inspected crates recorded.'}
          </EmptyState>
        )}

        <div className="audit-pagination">
          <p>{filtered.length ? `${count(firstIndex + 1)}–${count(firstIndex + visible.length)} of ${count(filtered.length)} records` : '0 records shown'}</p>
          <div className="flex flex-wrap items-center gap-2">
            <Button variant="secondary" size="sm" disabled={currentPage <= 1} onClick={() => setPage(currentPage - 1)}><ChevronLeft size={15} aria-hidden="true" />Previous</Button>
            <span>{currentPage} / {totalPages}</span>
            <Button variant="secondary" size="sm" disabled={currentPage >= totalPages} onClick={() => setPage(currentPage + 1)}>Next<ChevronRight size={15} aria-hidden="true" /></Button>
          </div>
        </div>

        {selected && (
          <dialog ref={showDialog} aria-labelledby="snapshot-title" className="dialog-card snapshot-card m-auto"
            onCancel={closeSnapshot} onClick={event => { if (event.target === event.currentTarget) closeSnapshot(); }}>
            <div className="panel-heading">
              <h2 id="snapshot-title">Crate {selected.crate_id}</h2>
              <Verdict crate={selected} />
              <Button variant="ghost" size="icon" aria-label="Close snapshot" onClick={closeSnapshot}>
                <X aria-hidden="true" size={16} />
              </Button>
            </div>
            <div className="bg-slate-950">
              <Snapshot key={selected.crate_id} src={selected.snapshot_url} detail />
            </div>
            <dl className="snapshot-details">
              {Object.entries({
                'Inspection time': selected.timestamp,
                'Milk variant': selected.dominant_name,
                'Optical count': count(selected.raw_optical_packets),
                'Verified pouches': `${count(selected.verified_packets ?? selected.total_packets)} / ${count(selected.expected_packets)}`,
                'Crate volume': `${volume(selected.total_liters)} L`,
                'Retail value': currency(selected.total_value_rs),
              }).map(([label, value]) => (
                <div key={label}>
                  <dt>{label}</dt><dd>{value}</dd>
                </div>
              ))}
            </dl>
            {selected.overlap_note && <p className="notice is-warning m-4">{selected.overlap_note}</p>}
          </dialog>
        )}
      </section>
      )}
    </div>
  );
}
