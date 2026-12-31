import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { getJson } from '../lib/api';
import { alertKey } from '../lib/format';
import type { ProductionStats, CrateRecord, AlertItem, FrameStatus } from '../types';

const LIVE_TIMEOUT_MS = 3500;
const SILENT_OPEN_TIMEOUT_MS = 4500;
const SSE_RECONNECT_MIN_MS = 2100;
const SSE_RECONNECT_JITTER_MS = 400;
const EVENT_SOURCE_CLOSED = typeof EventSource !== 'undefined' && typeof EventSource.CLOSED === 'number'
  ? EventSource.CLOSED
  : 2;

function mergeRecent<T>(newer: T[], older: T[], id: (item: T) => string, limit: number) {
  const items = new Map<string, T>();
  for (const item of [...newer, ...older]) {
    const key = id(item);
    if (!items.has(key)) items.set(key, item);
    if (items.size === limit) break;
  }
  return [...items.values()];
}

const crateId = (crate: CrateRecord) => crate.id_ambiguous
  ? JSON.stringify([crate.crate_id, crate.db_row_id ?? crate.timestamp])
  : crate.crate_id;
const skipSubscription = () => () => {};

export function shallowEqual<T>(a: T, b: T): boolean {
  if (Object.is(a, b)) return true;
  if (typeof a !== 'object' || a === null || typeof b !== 'object' || b === null) {
    return false;
  }
  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
      if (!Object.is(a[i], b[i])) return false;
    }
    return true;
  }
  const keysA = Object.keys(a as Record<string, unknown>);
  const keysB = Object.keys(b as Record<string, unknown>);
  if (keysA.length !== keysB.length) return false;
  for (let i = 0; i < keysA.length; i++) {
    const key = keysA[i];
    if (
      !Object.prototype.hasOwnProperty.call(b, key)
      || !Object.is((a as Record<string, unknown>)[key], (b as Record<string, unknown>)[key])
    ) {
      return false;
    }
  }
  return true;
}

function stabilizeRecord<T extends Record<string, unknown> | undefined>(prev: T, next: T): T {
  if (!prev || !next) return next;
  return shallowEqual(prev, next) ? prev : next;
}

function stabilizeFrame(prev: FrameStatus | undefined, next: FrameStatus | undefined): FrameStatus | undefined {
  if (!prev || !next) return next;
  const breakdown = stabilizeRecord(prev.breakdown, next.breakdown);
  const candidate = breakdown === next.breakdown ? next : { ...next, breakdown };
  return shallowEqual(prev, candidate) ? prev : candidate;
}

function stabilizeStats(prev: ProductionStats | null, next: ProductionStats | null): ProductionStats | null {
  if (!prev || !next) return next;
  const variant_counts = stabilizeRecord(prev.variant_counts, next.variant_counts);
  const crate_variant_counts = stabilizeRecord(prev.crate_variant_counts, next.crate_variant_counts);
  const current_shift = prev.current_shift && next.current_shift && shallowEqual(prev.current_shift, next.current_shift)
    ? prev.current_shift
    : next.current_shift;
  const current_frame = stabilizeFrame(prev.current_frame, next.current_frame) ?? next.current_frame;
  const candidate: ProductionStats =
    variant_counts === next.variant_counts
    && crate_variant_counts === next.crate_variant_counts
    && current_shift === next.current_shift
    && current_frame === next.current_frame
      ? next
      : { ...next, variant_counts, crate_variant_counts, current_shift, current_frame };
  return shallowEqual(prev, candidate) ? prev : candidate;
}

export interface StatsStore {
  get: () => ProductionStats | null;
  set: (next: ProductionStats | null) => void;
  subscribe: (listener: () => void) => () => void;
}

export function createStatsStore(initial: ProductionStats | null = null): StatsStore {
  let value: ProductionStats | null = initial;
  const listeners = new Set<() => void>();
  return {
    get: () => value,
    set(next: ProductionStats | null) {
      const stabilized = stabilizeStats(value, next);
      if (Object.is(value, stabilized)) return;
      value = stabilized;
      listeners.forEach((listener) => listener());
    },
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
  };
}

export function useStatsSelector<T>(
  store: StatsStore,
  selector: (stats: ProductionStats | null) => T,
  options?: { enabled?: boolean; equalityFn?: (a: T, b: T) => boolean },
): T {
  const enabled = options?.enabled ?? true;
  const equalityFn = options?.equalityFn ?? shallowEqual;
  const selectorRef = useRef(selector);
  selectorRef.current = selector;
  const equalityRef = useRef(equalityFn);
  equalityRef.current = equalityFn;

  const cacheRef = useRef<{
    hasValue: boolean;
    store: StatsStore | null;
    enabled: boolean;
    stats: ProductionStats | null;
    selector: ((stats: ProductionStats | null) => T) | null;
    value: T;
  }>({
    hasValue: false,
    store: null,
    enabled: true,
    stats: null,
    selector: null,
    value: undefined as T,
  });

  const getSnapshot = useCallback(() => {
    const currentStats = enabled ? store.get() : null;
    const cache = cacheRef.current;
    if (
      cache.hasValue
      && cache.store === store
      && cache.enabled === enabled
      && Object.is(cache.stats, currentStats)
      && Object.is(cache.selector, selectorRef.current)
    ) {
      return cache.value;
    }
    const nextValue = selectorRef.current(currentStats);
    if (cache.hasValue && equalityRef.current(cache.value, nextValue)) {
      cache.store = store;
      cache.enabled = enabled;
      cache.stats = currentStats;
      cache.selector = selectorRef.current;
      return cache.value;
    }
    cache.hasValue = true;
    cache.store = store;
    cache.enabled = enabled;
    cache.stats = currentStats;
    cache.selector = selectorRef.current;
    cache.value = nextValue;
    return nextValue;
  }, [store, enabled]);

  return useSyncExternalStore(
    enabled ? store.subscribe : skipSubscription,
    getSnapshot,
    getSnapshot,
  );
}

export function isFrameAgeStale(frame: FrameStatus | undefined | null): boolean {
  return Boolean(
    frame && (frame.frame_age_ms ?? 0) > 5000 && ['LIVE', 'SIM', 'REPLAY'].includes(frame.pipeline_status),
  );
}

export function isJournalPaused(stats: ProductionStats | null): boolean {
  return Boolean(
    stats?.journal_paused
    || stats?.journal_blocked
    || (stats?.quarantined_outbox_count ?? 0) > 0
    || (stats?.unresolved_exits ?? 0) > 0,
  );
}

export function selectConnectionSlice(stats: ProductionStats | null) {
  const frame = stats?.current_frame;
  const frameAgeStale = isFrameAgeStale(frame);
  const pipelineError = frame?.pipeline_status === 'ERROR';
  const persistenceOk = stats?.persistence_ok ?? true;
  const journalPaused = isJournalPaused(stats);
  const cameraStalled = Boolean(frame?.is_stalled || frame?.pipeline_status === 'STALE' || frameAgeStale);
  const cameraStandby = frame?.pipeline_status === 'STANDBY' || frame?.pipeline_status === 'INIT';
  return {
    persistenceOk,
    journalPaused,
    pipelineError,
    cameraStalled,
    cameraStandby,
    countingActiveOverride: stats?.counting_active,
  };
}

export function deriveConnectionInfo(
  slice: ReturnType<typeof selectConnectionSlice>,
  live: boolean,
  streamError: boolean,
  receivedTick: boolean,
) {
  const { persistenceOk, journalPaused, pipelineError, cameraStalled, cameraStandby, countingActiveOverride } = slice;
  // A live event stream can still be reporting a paused camera or an unhealthy journal.
  if (!live) {
    return { countingActive: false, connectionLabel: streamError ? 'Reconnecting' : receivedTick ? 'Data delayed' : 'Connecting' };
  }
  if (!persistenceOk || journalPaused) return { countingActive: false, connectionLabel: 'Persistence degraded' };
  if (pipelineError) return { countingActive: false, connectionLabel: 'Pipeline error' };
  if (cameraStalled) return { countingActive: false, connectionLabel: 'Camera paused' };
  if (cameraStandby) return { countingActive: false, connectionLabel: 'Camera standby' };
  if (countingActiveOverride === false) return { countingActive: false, connectionLabel: 'Counting paused' };
  return { countingActive: true, connectionLabel: 'Live data' };
}

export function selectHealthBannerState(stats: ProductionStats | null) {
  const persistenceOk = stats?.persistence_ok ?? true;
  const journalPaused = isJournalPaused(stats);
  const persistenceDegraded = Boolean(stats && (!persistenceOk || journalPaused));
  const pipelineError = stats?.current_frame?.pipeline_status === 'ERROR';
  return {
    persistenceDegraded,
    pipelineError,
    quarantinedOutboxCount: stats?.quarantined_outbox_count ?? 0,
    unresolvedExits: stats?.unresolved_exits ?? 0,
    pendingInspections: stats?.pending_inspections ?? 0,
  };
}

export function selectShiftKpis(stats: ProductionStats | null) {
  if (!stats) return null;
  return {
    total_crates: stats.total_crates,
    passed_crates: stats.passed_crates,
    defect_crates: stats.defect_crates,
    pass_rate_pct: stats.pass_rate_pct,
    total_packets: stats.total_packets,
    total_liters: stats.total_liters,
    total_value_rs: stats.total_value_rs,
  };
}

export function selectQualityShift(stats: ProductionStats | null) {
  if (!stats) return null;
  return {
    total_crates: stats.total_crates,
    passed_crates: stats.passed_crates,
    defect_crates: stats.defect_crates,
    pass_rate_pct: stats.pass_rate_pct,
    variant_counts: stats.variant_counts,
    crate_variant_counts: stats.crate_variant_counts,
  };
}

export function selectAnalyticsShift(stats: ProductionStats | null) {
  if (!stats) return null;
  return {
    shift_start: stats.shift_start,
    server_time: stats.server_time,
    total_crates: stats.total_crates,
    total_liters: stats.total_liters,
    variant_counts: stats.variant_counts,
  };
}

export function selectSettingsSlice(stats: ProductionStats | null) {
  return {
    camera_index: stats?.camera_index,
    confidence_threshold: stats?.confidence_threshold,
    auto_log_enabled: stats?.auto_log_enabled,
    error_correction_enabled: stats?.error_correction_enabled,
    model_mode: stats?.model_mode,
    app_version: stats?.app_version,
  };
}

export function selectPrecisionSettings(stats: ProductionStats | null) {
  const strictCounting = stats?.strict_counting ?? false;
  const errorCorrection = stats?.effective_error_correction ?? ((stats?.error_correction_enabled ?? true) && !strictCounting);
  return {
    hasStats: stats !== null,
    strictCounting,
    errorCorrection,
  };
}

export function selectHasStats(stats: ProductionStats | null): boolean {
  return stats !== null;
}

export function useSSE({ monitor = false }: { monitor?: boolean; showTelemetry?: boolean } = {}) {
  const [statsStore] = useState(() => createStatsStore());
  const [cratesLoaded, setCratesLoaded] = useState(false);
  const [crates, setCrates] = useState<CrateRecord[]>([]);
  const [alerts, setAlerts] = useState<AlertItem[]>([]);
  const [streamError, setStreamError] = useState(false);
  const [receivedTick, setReceivedTick] = useState(false);
  const [connected, setConnected] = useState(false);
  const [tickExpired, setTickExpired] = useState(false);
  const [reconnectCount, setReconnectCount] = useState(0);
  const [authRequired, setAuthRequired] = useState(false);
  const [errors, setErrors] = useState<Partial<Record<'stats' | 'crates' | 'alerts', boolean>>>({});
  const refresh = useRef<(part?: 'crates') => void | Promise<void>>(() => {});

  useEffect(() => {
    const controller = new AbortController();
    let disposed = false;
    let es: EventSource | null = null;
    let shift = 0;
    let refreshOnOpen = false;
    let tickVersion = 0;
    let tickTimer: number | undefined;
    let reconnectTimer: number | undefined;
    let isConnected = false;
    let hasReceivedTick = false;
    let hasStreamError = false;
    let isTickExpired = false;
    let isAuthLocked = false;
    let crateEvents: CrateRecord[] = [];
    let alertEvents: AlertItem[] = [];
    const requestIds = { stats: 0, crates: 0, alerts: 0 };

    const updateConnected = (next: boolean) => {
      if (isConnected !== next) {
        isConnected = next;
        setConnected(next);
      }
    };
    const updateReceivedTick = (next: boolean) => {
      if (hasReceivedTick !== next) {
        hasReceivedTick = next;
        setReceivedTick(next);
      }
    };
    const updateStreamError = (next: boolean) => {
      if (hasStreamError !== next) {
        hasStreamError = next;
        setStreamError(next);
      }
    };
    const updateTickExpired = (next: boolean) => {
      if (isTickExpired !== next) {
        isTickExpired = next;
        setTickExpired(next);
      }
    };
    const updateAuthLocked = (next: boolean) => {
      if (isAuthLocked !== next) {
        isAuthLocked = next;
        setAuthRequired(next);
      }
    };

    const clearTickTimer = () => {
      if (tickTimer !== undefined) {
        window.clearTimeout(tickTimer);
        tickTimer = undefined;
      }
    };
    const clearReconnectTimer = () => {
      if (reconnectTimer !== undefined) {
        window.clearTimeout(reconnectTimer);
        reconnectTimer = undefined;
      }
    };
    const closeStream = () => {
      clearTickTimer();
      clearReconnectTimer();
      if (es) {
        es.close();
        es = null;
      }
    };
    const scheduleReconnect = () => {
      if (disposed || isAuthLocked || reconnectTimer !== undefined) return;
      const delay = SSE_RECONNECT_MIN_MS + Math.floor(Math.random() * SSE_RECONNECT_JITTER_MS);
      reconnectTimer = window.setTimeout(() => {
        reconnectTimer = undefined;
        connect();
      }, delay);
    };
    const armTickDeadline = (currentEs: EventSource, timeoutMs: number) => {
      clearTickTimer();
      tickTimer = window.setTimeout(() => {
        tickTimer = undefined;
        if (disposed || es !== currentEs) return;
        refreshOnOpen = true;
        updateConnected(false);
        updateReceivedTick(false);
        updateTickExpired(true);
        updateStreamError(true);
        currentEs.close();
        es = null;
        scheduleReconnect();
      }, timeoutMs);
    };

    let lastSessionKey: string | null = null;
    let historyShift: string | null = null;
    const invalidateHistory = () => {
      shift++;
      crateEvents = [];
      alertEvents = [];
      setCrates([]);
      setCratesLoaded(false);
      setAlerts([]);
    };
    const clearTelemetry = () => {
      closeStream();
      refreshOnOpen = false;
      lastSessionKey = null;
      historyShift = null;
      tickVersion++;
      invalidateHistory();
      requestIds.stats++;
      requestIds.crates++;
      requestIds.alerts++;
      statsStore.set(null);
      updateConnected(false);
      updateReceivedTick(false);
      updateTickExpired(false);
      updateStreamError(false);
      setErrors((prev) => (Object.keys(prev).length === 0 ? prev : {}));
    };
    const receiveStats = (data: ProductionStats) => {
      const identity = data.shift_id != null ? String(data.shift_id) : data.shift_start;
      const changed = historyShift !== null && identity != null && historyShift !== identity;
      if (identity != null) historyShift = identity;
      if (changed) invalidateHistory();
      statsStore.set(data);
      if (changed && !monitor) hydrateHistory();
      return changed;
    };

    async function read<T>(part: keyof typeof requestIds, path: string, accept: (data: T) => void) {
      const request = ++requestIds[part];
      const currentShift = shift;
      const isCurrent = () => !controller.signal.aborted && currentShift === shift && request === requestIds[part];
      try {
        const data = await getJson<T>(path, {
          signal: controller.signal,
          cache: 'no-store',
          promptAuthOn401: false,
        });
        if (isCurrent()) {
          updateAuthLocked(false);
          accept(data);
          setErrors((prev) => (prev[part] === false ? prev : { ...prev, [part]: false }));
          if (part === 'stats' && !disposed && !es) {
            connect();
          }
        }
      } catch (err) {
        if (isCurrent()) {
          const status = (err as { status?: number } | undefined)?.status;
          if (status === 401) {
            updateAuthLocked(true);
            clearTelemetry();
          }
          setErrors((prev) => (prev[part] === true ? prev : { ...prev, [part]: true }));
        }
      }
    }

    const refreshCrates = () => {
      crateEvents = [];
      return read<CrateRecord[]>('crates', '/api/crates', (rows) => {
        setCrates(mergeRecent(crateEvents, rows, crateId, 100));
        setCratesLoaded(true);
      });
    };
    function hydrateHistory() {
      void refreshCrates();
      alertEvents = [];
      void read<AlertItem[]>('alerts', '/api/alerts', (rows) => setAlerts(mergeRecent(alertEvents, rows, alertKey, 50)));
    }
    const hydrate = () => {
      const version = tickVersion;
      void read<ProductionStats>('stats', '/api/stats', (data) => {
        if (version === tickVersion) receiveStats(data);
      });
      if (!monitor) hydrateHistory();
    };
    refresh.current = (part) => {
      if (part === 'crates') return refreshCrates();
      if (isAuthLocked) {
        updateAuthLocked(false);
      }
      if (!es) {
        connect();
      }
      hydrate();
    };

    const connect = () => {
      if (disposed || isAuthLocked) return;
      if (reconnectTimer !== undefined) {
        window.clearTimeout(reconnectTimer);
        reconnectTimer = undefined;
      }
      const currentEs = new EventSource('/api/v1/stream');
      es = currentEs;

      function listen<T>(name: string, consume: (data: T) => void) {
        currentEs.addEventListener(name, (e: MessageEvent<string>) => {
          if (disposed || es !== currentEs) return;
          try {
            consume(JSON.parse(e.data) as T);
          } catch {
            console.warn(`Invalid ${name} event received`);
          }
        });
      }

      currentEs.onopen = () => {
        if (disposed || es !== currentEs) return;
        updateConnected(true);
        if (!hasReceivedTick) {
          armTickDeadline(currentEs, SILENT_OPEN_TIMEOUT_MS);
        }
        if (refreshOnOpen) {
          setReconnectCount((count) => count + 1);
          hydrate();
        }
        refreshOnOpen = true;
      };
      currentEs.onerror = () => {
        if (disposed || es !== currentEs) return;
        refreshOnOpen = true;
        updateConnected(false);
        updateReceivedTick(false);
        updateStreamError(true);
        // EventSource closes permanently on HTTP 502/503 (e.g., nginx during service restart);
        // schedule a fresh EventSource so recovery never stalls.
        if (currentEs.readyState === EVENT_SOURCE_CLOSED) {
          clearTickTimer();
          currentEs.close();
          es = null;
          scheduleReconnect();
        } else {
          armTickDeadline(currentEs, SILENT_OPEN_TIMEOUT_MS);
        }
      };
      armTickDeadline(currentEs, SILENT_OPEN_TIMEOUT_MS);
      listen<ProductionStats>('tick', (data) => {
        const nextSessionKey = String(data.source_generation ?? '');
        tickVersion++;
        const changed = receiveStats(data);
        if (!monitor && !changed && lastSessionKey !== null && lastSessionKey !== nextSessionKey) {
          hydrateHistory();
        }
        lastSessionKey = nextSessionKey;
        updateReceivedTick(true);
        updateStreamError(false);
        updateTickExpired(false);
        armTickDeadline(currentEs, LIVE_TIMEOUT_MS);
      });
      if (!monitor) {
        listen<CrateRecord>('crate', (crate) => {
          crateEvents = mergeRecent([crate], crateEvents, crateId, 100);
          setCrates((prev) => mergeRecent([crate], prev, crateId, 100));
        });
        listen<AlertItem>('alert', (alert) => {
          alertEvents = mergeRecent([alert], alertEvents, alertKey, 50);
          setAlerts((prev) => mergeRecent([alert], prev, alertKey, 50));
        });
      }
      currentEs.addEventListener('reset', () => {
        if (disposed || es !== currentEs) return;
        historyShift = null;
        invalidateHistory();
        updateReceivedTick(false);
        updateTickExpired(false);
        armTickDeadline(currentEs, SILENT_OPEN_TIMEOUT_MS);
        statsStore.set(null);
        hydrate();
      });
    };

    connect();
    hydrate();

    const onAuthChanged = (e: Event) => {
      if (disposed) return;
      const detail = (e as CustomEvent<{ authenticated?: boolean }>).detail;
      if (detail?.authenticated === true) {
        updateAuthLocked(false);
        clearTelemetry();
        connect();
        hydrate();
      } else if (detail?.authenticated === false) {
        clearTelemetry();
        hydrate();
      }
    };
    window.addEventListener('aavin-auth-changed', onAuthChanged);

    return () => {
      disposed = true;
      window.removeEventListener('aavin-auth-changed', onAuthChanged);
      refresh.current = () => {};
      closeStream();
      controller.abort();
    };
  }, [monitor, statsStore]);

  const live = connected && receivedTick && !tickExpired;
  return {
    statsStore,
    crates,
    cratesLoaded,
    alerts,
    errors,
    live,
    connected,
    streamError,
    receivedTick,
    reconnectCount,
    authRequired,
    refreshCrates: useCallback(() => refresh.current('crates'), []),
    retry: useCallback(() => refresh.current(), []),
  };
}
