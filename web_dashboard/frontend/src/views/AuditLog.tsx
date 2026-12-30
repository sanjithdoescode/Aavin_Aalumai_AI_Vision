import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import * as Dialog from '@radix-ui/react-dialog';
import { ArrowLeft, ChevronRight, Clock, Download, FolderOpen, ImageOff, RefreshCw, X } from 'lucide-react';
import { DashboardFilterMenu } from '@/components/block/dashboard-filter-menu';
import { DiscoverButton } from '@/components/block/discover-button';
import { Button } from '@/components/motion/button/base';
import { AnimatedCounter } from '@/components/ui/animated-counter';
import { Folder } from '@/components/ui/folder-component';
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
    <div
      className={`group flex flex-col items-center rounded-xl border p-4 text-center transition-colors ${
        selected
          ? 'border-[#165bbb] bg-blue-50/50 ring-2 ring-[#165bbb]/20'
          : 'border-[#dce3eb] bg-slate-50/60 hover:border-[#165bbb]/50 hover:bg-blue-50/30'
      }`}
    >
      <div className="flex min-h-[190px] w-full items-center justify-center pt-5">
        <Folder
          color={active || selected ? 'blue' : 'white'}
          size="sm"
          onClick={onSelect}
          role="button"
          tabIndex={0}
          aria-label={`Open ${title}`}
          onKeyDown={(event) => {
            if (event.key === 'Enter' || event.key === ' ') {
              event.preventDefault();
              onSelect();
            }
          }}
        />
      </div>
      <Button
        variant="ghost"
        size="md"
        onClick={onSelect}
        className="mt-2 h-auto w-full flex-col gap-0 rounded-lg px-2 py-1.5 text-center font-normal"
      >
        <span className="flex flex-wrap items-center justify-center gap-1.5 text-base font-bold text-[#142d4b]">
          <span>{title}</span>
          {badge && (
            <span className="inline-flex items-center rounded-md border border-blue-200 bg-blue-100 px-1.5 py-0.5 text-xs font-semibold text-[#165bbb]">
              {badge}
            </span>
          )}
        </span>
        {subtitle && <span className="mt-0.5 block text-xs font-semibold text-[#475b71]">{subtitle}</span>}
        <span className="mt-2 flex flex-wrap items-center justify-center gap-x-3 gap-y-1 text-xs font-medium text-[#475b71]">
          <span><AnimatedCounter value={crateCount} grouping="indian" /> crates</span>
          <span><AnimatedCounter value={totalLiters} decimals={1} grouping="indian" suffix=" L" /></span>
          <span className="text-emerald-800"><AnimatedCounter value={passedCount} grouping="indian" /> pass</span>
          {defectCount > 0 && <span className="text-rose-800"><AnimatedCounter value={defectCount} grouping="indian" /> issue</span>}
        </span>
      </Button>
    </div>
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
  const [showRecords, setShowRecords] = useState(false);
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

  const level = activeDay ? 'shifts' : activeWeek ? 'days' : activeMonth ? 'weeks' : 'months';

  return (
    <div className="space-y-5">
      <section className="console-panel overflow-hidden" aria-labelledby="shift-folders">
        <div className="space-y-3 border-b border-slate-200 p-4 sm:p-5">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div>
              <h2 id="shift-folders" className="flex items-center gap-2 text-lg font-bold">
                <FolderOpen aria-hidden="true" className="size-5 text-[#165bbb]" />
                Shift &amp; archive folders
              </h2>
              <p className="mt-0.5 text-sm text-[#475b71]">
                Logs are organized by Month &rarr; Week &rarr; Day &rarr; Shift (Morning 09:00–14:00, Evening 14:00–21:00, Night 21:00–06:00).
              </p>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              {hierarchy?.current_shift && (
                <span className="inline-flex items-center gap-1.5 rounded-lg border border-blue-200 bg-blue-50 px-3 py-1.5 text-xs font-semibold text-[#165bbb]">
                  <Clock aria-hidden="true" className="size-3.5" />
                  Active: {hierarchy.current_shift.label} ({hierarchy.current_shift.window})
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
              <DiscoverButton
                label={showRecords ? 'Hide inspections' : 'Recent crate inspections'}
                onClick={() => setShowRecords((prev) => !prev)}
                className="[--obsidian-discover-surface:#e6eef9] [--obsidian-discover-text:#142d4b] [--obsidian-discover-fill:#165bbb] [--obsidian-discover-active-text:#fff]"
              />
            </div>
          </div>

          <nav aria-label="Log folder breadcrumbs" className="flex flex-wrap items-center gap-1.5 text-sm">
            {monthId && (
              <Button variant="secondary" size="sm" className="mr-1" onClick={goBack} aria-label="Go up one folder level">
                <ArrowLeft aria-hidden="true" className="size-4" />
                Back
              </Button>
            )}
            <Button
              variant="ghost"
              size="sm"
              className={`rounded-md px-2 py-1 font-semibold ${!monthId ? 'bg-blue-50 text-[#165bbb]' : 'text-[#475b71] hover:bg-slate-100'}`}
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
                  className={`rounded-md px-2 py-1 font-semibold ${monthId && !weekId ? 'bg-blue-50 text-[#165bbb]' : 'text-[#475b71] hover:bg-slate-100'}`}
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
                  className={`rounded-md px-2 py-1 font-semibold ${weekId && !dayId ? 'bg-blue-50 text-[#165bbb]' : 'text-[#475b71] hover:bg-slate-100'}`}
                  onClick={() => { setSelectedShift(null); setDayId(null); }}
                >
                  {activeWeek.label}
                </Button>
              </>
            )}
            {activeDay && (
              <>
                <ChevronRight aria-hidden="true" className="size-4 text-slate-400" />
                <span className="rounded-md bg-blue-50 px-2 py-1 font-semibold text-[#165bbb]">
                  {activeDay.label}
                </span>
              </>
            )}
          </nav>
        </div>

        <div className="p-4 sm:p-5">
          {(hierarchy?.partial || hierarchy?.degraded) && (
            <p role="status" className="mb-3 rounded-lg border border-amber-200 bg-amber-50 px-3 py-2 text-sm font-medium text-amber-900">
              Some shift logs could not be repaired or read ({hierarchy.error_count ?? hierarchy.errors?.length ?? 1} issue(s)); displayed folder totals may be partial.
            </p>
          )}
          {hierarchyError ? (
            <div role="alert" className="flex flex-wrap items-center justify-between gap-3 text-sm font-medium text-rose-800">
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
          ) : hierarchyLoading && !hierarchy ? (
            <p role="status" className="text-sm text-slate-700">Loading shift folders…</p>
          ) : !hierarchy?.months.length ? (
            <p role="status" className="text-sm text-slate-700">No shift log folders recorded yet.</p>
          ) : (
            <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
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
        <div className="space-y-3 border-b border-slate-200 p-4 sm:p-5">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div>
              <h2 id="audit-records" className="text-lg font-bold">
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
                    <p role="status" className="text-xs font-semibold text-amber-900">
                      Showing latest {count(folderRows.length)} of {count(activeShiftNode.crate_count)} crates (view truncated; export shift CSV for full history).
                    </p>
                  )}
                </div>
              )}
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <Button variant="primary" size="sm" onClick={exportShift} disabled={exporting}>
                <Download aria-hidden="true" className="size-4" />{exporting ? 'Preparing CSV…' : 'Export shift CSV'}
              </Button>
              <Button variant="secondary" size="sm" onClick={() => setShowRecords(false)} aria-label="Hide crate inspections">
                <X aria-hidden="true" className="size-4" />
                Close
              </Button>
            </div>
          </div>
          {exportError && <p role="alert" className="text-sm font-medium text-rose-800">{exportError}</p>}
          <div className="flex flex-wrap items-center gap-3">
            <label className="w-full space-y-1 text-sm font-semibold sm:max-w-xs">
              <span className="sr-only">Search crate ID or milk variant</span>
              <input
                ref={searchInput}
                type="search"
                className="console-input"
                placeholder="Search crate ID or milk variant"
                value={search}
                onChange={(event) => { setSearch(event.target.value); setPage(1); }}
              />
            </label>
            <DashboardFilterMenu
              label="Verdict"
              value={verdict}
              options={verdictOptions}
              onValueChange={(value) => { setVerdict(value); setPage(1); }}
            />
          </div>
        </div>

        {folderLoading ? (
          <p role="status" className="px-4 py-8 text-sm text-slate-700">Loading shift records…</p>
        ) : folderError ? (
          <div role="alert" className="flex flex-wrap items-center justify-between gap-3 px-4 py-8 text-sm text-rose-800">
            <span>{folderError}</span>
            <Button variant="secondary" size="sm" onClick={() => setFolderRetryCount((n) => n + 1)}>
              <RefreshCw aria-hidden="true" className="size-4" />
              Retry
            </Button>
          </div>
        ) : visible.length ? (
          <div className="overflow-x-auto" role="region" aria-label="Crate inspection table" tabIndex={0}>
            <table className="w-full min-w-195 text-left text-sm">
              <thead className="bg-slate-50 text-slate-700">
                <tr>
                  {['Snapshot', 'Crate ID', 'Time', 'Milk variant', 'Pouches', 'Volume', 'Value', 'Verdict'].map((label) => (
                    <th key={label} scope="col" className="px-3 py-2 first:pl-4">{label}</th>
                  ))}
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-200">
                {visible.map((crate, idx) => (
                  <tr key={`${crate.crate_id}-${crate.timestamp}-${firstIndex + idx}`} className="hover:bg-blue-50/40">
                    <td className="py-2 pl-4 pr-2">
                      <Button
                        variant="ghost"
                        size="icon"
                        aria-label={`View snapshot for ${crate.crate_id}`}
                        className="h-auto w-auto rounded p-0"
                        onClick={(event) => { opener.current = event.currentTarget; setSelected(crate); }}
                      >
                        <Snapshot key={crate.thumbnail_url || crate.snapshot_url} src={crate.thumbnail_url || crate.snapshot_url} />
                      </Button>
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
            {selectedShift
              ? (displayedCrates.length ? 'No inspections match these filters.' : 'No shift inspection records found.')
              : unavailable ? 'Inspection records could not be refreshed.' : !loaded ? 'Loading inspection records…' : displayedCrates.length ? 'No inspections match these filters.' : 'No inspected crates recorded.'}
          </p>
        )}

        <div className="flex flex-wrap items-center justify-between gap-3 border-t border-slate-200 p-4 text-sm">
          <p>{filtered.length ? `${count(firstIndex + 1)}–${count(firstIndex + visible.length)} of ${count(filtered.length)} records` : '0 records shown'}</p>
          <div className="flex flex-wrap items-center gap-2">
            <Button variant="secondary" size="sm" disabled={currentPage <= 1} onClick={() => setPage(currentPage - 1)}>Previous</Button>
            <span>{currentPage} / {totalPages}</span>
            <Button variant="secondary" size="sm" disabled={currentPage >= totalPages} onClick={() => setPage(currentPage + 1)}>Next</Button>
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
                      <Button variant="secondary" size="icon" aria-label="Close snapshot"><X aria-hidden="true" className="size-4" /></Button>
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
      )}
    </div>
  );
}
