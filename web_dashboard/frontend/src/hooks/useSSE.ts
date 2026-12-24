import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { getJson } from '../lib/api';
import { alertKey } from '../lib/format';
import type { ProductionStats, CrateRecord, AlertItem } from '../types';

const LIVE_TIMEOUT_MS = 3500;

function mergeRecent<T>(newer: T[], older: T[], id: (item: T) => string, limit: number) {
  const items = new Map<string, T>();
  for (const item of [...newer, ...older]) {
    const key = id(item);
    if (!items.has(key)) items.set(key, item);
    if (items.size === limit) break;
  }
  return [...items.values()];
}

const crateId = (crate: CrateRecord) => crate.crate_id;

const noStats = () => null;
const skipSubscription = () => () => {};

function createStatsStore() {
  let value: ProductionStats | null = null;
  const listeners = new Set<() => void>();
  return {
    get: () => value,
    set(next: ProductionStats | null) {
      value = next;
      listeners.forEach((listener) => listener());
    },
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
  };
}

export function useSSE({ monitor = false, showTelemetry = true } = {}) {
  const [statsStore] = useState(createStatsStore);
  const stats = useSyncExternalStore(
    showTelemetry ? statsStore.subscribe : skipSubscription,
    showTelemetry ? statsStore.get : noStats,
  );
  const [cratesLoaded, setCratesLoaded] = useState(false);
  const [crates, setCrates] = useState<CrateRecord[]>([]);
  const [alerts, setAlerts] = useState<AlertItem[]>([]);
  const [streamError, setStreamError] = useState(false);
  const [receivedTick, setReceivedTick] = useState(false);
  const [connected, setConnected] = useState(false);
  const [tickExpired, setTickExpired] = useState(false);
  const [errors, setErrors] = useState<Partial<Record<'stats' | 'crates' | 'alerts', boolean>>>({});
  const refresh = useRef<(part?: 'crates') => void | Promise<void>>(() => {});

  useEffect(() => {
    const es = new EventSource('/api/v1/stream');
    const controller = new AbortController();
    let shift = 0;
    let refreshOnOpen = false;
    let tickVersion = 0;
    let tickTimer: number | undefined;
    let crateEvents: CrateRecord[] = [];
    let alertEvents: AlertItem[] = [];
    const requestIds = { stats: 0, crates: 0, alerts: 0 };

    async function read<T>(part: keyof typeof requestIds, path: string, accept: (data: T) => void) {
      const request = ++requestIds[part];
      const currentShift = shift;
      const isCurrent = () => !controller.signal.aborted && currentShift === shift && request === requestIds[part];
      try {
        const data = await getJson<T>(path, { signal: controller.signal, cache: 'no-store' });
        if (isCurrent()) {
          accept(data);
          setErrors((prev) => ({ ...prev, [part]: false }));
        }
      } catch {
        if (isCurrent()) setErrors((prev) => ({ ...prev, [part]: true }));
      }
    }

    const refreshCrates = () => {
      crateEvents = [];
      return read<CrateRecord[]>('crates', '/api/crates', (rows) => {
        setCrates(mergeRecent(crateEvents, rows, crateId, 100));
        setCratesLoaded(true);
      });
    };
    const hydrate = () => {
      const version = tickVersion;
      void read<ProductionStats>('stats', '/api/stats', (data) => {
        if (version === tickVersion) statsStore.set(data);
      });
      if (monitor) return;
      refreshCrates();
      alertEvents = [];
      void read<AlertItem[]>('alerts', '/api/alerts', (rows) => setAlerts(mergeRecent(alertEvents, rows, alertKey, 50)));
    };
    refresh.current = (part) => {
      if (part === 'crates') return refreshCrates();
      hydrate();
    };

    function listen<T>(name: string, consume: (data: T) => void) {
      es.addEventListener(name, (e: MessageEvent<string>) => {
        try {
          consume(JSON.parse(e.data) as T);
        } catch {
          console.warn(`Invalid ${name} event received`);
        }
      });
    }

    es.onopen = () => {
      setConnected(true);
      if (refreshOnOpen) hydrate();
      refreshOnOpen = true;
    };
    es.onerror = () => {
      refreshOnOpen = true;
      setConnected(false);
      setReceivedTick(false);
      setStreamError(true);
    };
    listen<ProductionStats>('tick', (data) => {
      tickVersion++;
      statsStore.set(data);
      setReceivedTick(true);
      setStreamError(false);
      setTickExpired(false);
      window.clearTimeout(tickTimer);
      tickTimer = window.setTimeout(() => setTickExpired(true), LIVE_TIMEOUT_MS);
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
    es.addEventListener('reset', () => {
      shift++;
      setReceivedTick(false);
      setTickExpired(false);
      window.clearTimeout(tickTimer);
      statsStore.set(null);
      setCrates([]);
      setCratesLoaded(false);
      setAlerts([]);
      hydrate();
    });
    hydrate();

    return () => {
      refresh.current = () => {};
      window.clearTimeout(tickTimer);
      es.close();
      controller.abort();
    };
  }, [monitor, statsStore]);

  const live = connected && receivedTick && !tickExpired;
  const frame = stats?.current_frame;
  const frameAgeStale = Boolean(
    frame && (frame.frame_age_ms ?? 0) > 5000 && ['LIVE', 'SIM', 'REPLAY'].includes(frame.pipeline_status),
  );
  const pipelineError = frame?.pipeline_status === 'ERROR';
  const persistenceOk = stats?.persistence_ok ?? true;
  const journalPaused = Boolean(
    stats?.journal_paused
    || stats?.journal_blocked
    || (stats?.quarantined_outbox_count ?? 0) > 0
    || (stats?.unresolved_exits ?? 0) > 0,
  );
  const cameraStalled = Boolean(frame?.is_stalled || frame?.pipeline_status === 'STALE' || frameAgeStale);
  const cameraStandby = frame?.pipeline_status === 'STANDBY' || frame?.pipeline_status === 'INIT';
  const countingActive = live && (stats?.counting_active ?? (
    persistenceOk && !journalPaused && !pipelineError && !cameraStalled && !cameraStandby
  ));
  const connectionLabel = !live
    ? (streamError ? 'Reconnecting' : receivedTick ? 'Data delayed' : 'Connecting')
    : !persistenceOk || journalPaused
      ? 'Persistence degraded'
      : pipelineError
        ? 'Pipeline error'
        : cameraStalled
          ? 'Camera paused'
          : cameraStandby
            ? 'Camera standby'
            : 'Live data';
  return {
    stats, crates, cratesLoaded, alerts, errors, live,
    persistenceOk, journalPaused, pipelineError, countingActive,
    connectionLabel,
    refreshCrates: useCallback(() => refresh.current('crates'), []),
    retry: useCallback(() => refresh.current(), []),
  };
}
