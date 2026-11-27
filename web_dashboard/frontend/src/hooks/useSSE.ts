import { useEffect, useState, useRef, useCallback } from 'react';
import type { ProductionStats, CrateRecord, AlertItem, BoothData } from '../types';

export function useSSE() {
  const [stats, setStats] = useState<ProductionStats | null>(null);
  const [crates, setCrates] = useState<CrateRecord[]>([]);
  const [alerts, setAlerts] = useState<AlertItem[]>([]);
  const [booth, setBooth] = useState<BoothData | null>(null);
  const [connected, setConnected] = useState<boolean>(false);
  const [lastTickTs, setLastTickTs] = useState<number>(Date.now());

  const eventSourceRef = useRef<EventSource | null>(null);
  const reconnectTimeoutRef = useRef<number | null>(null);

  // Initial data hydration via REST
  const hydrate = useCallback(async () => {
    try {
      const [statsRes, cratesRes, alertsRes, boothRes] = await Promise.allSettled([
        fetch('/api/stats').then((r) => r.json()),
        fetch('/api/crates').then((r) => r.json()),
        fetch('/api/alerts').then((r) => r.json()),
        fetch('/api/booth').then((r) => r.json()),
      ]);

      if (statsRes.status === 'fulfilled') setStats(statsRes.value);
      if (cratesRes.status === 'fulfilled') setCrates(cratesRes.value);
      if (alertsRes.status === 'fulfilled') setAlerts(alertsRes.value);
      if (boothRes.status === 'fulfilled') setBooth(boothRes.value);
    } catch (e) {
      console.warn('[SSE Hydrate Warning]:', e);
    }
  }, []);

  const connect = useCallback(() => {
    if (eventSourceRef.current) {
      eventSourceRef.current.close();
    }

    const es = new EventSource('/api/v1/stream');
    eventSourceRef.current = es;

    es.onopen = () => {
      setConnected(true);
    };

    es.addEventListener('tick', (e: MessageEvent) => {
      try {
        const data = JSON.parse(e.data) as ProductionStats;
        setStats(data);
        setLastTickTs(Date.now());
      } catch (err) {
        console.error('[SSE Tick Parse Error]', err);
      }
    });

    es.addEventListener('crate', (e: MessageEvent) => {
      try {
        const crate = JSON.parse(e.data) as CrateRecord;
        setCrates((prev) => [crate, ...prev.slice(0, 99)]);
      } catch (err) {
        console.error('[SSE Crate Parse Error]', err);
      }
    });

    es.addEventListener('alert', (e: MessageEvent) => {
      try {
        const alert = JSON.parse(e.data) as AlertItem;
        setAlerts((prev) => [alert, ...prev.slice(0, 49)]);
      } catch (err) {
        console.error('[SSE Alert Parse Error]', err);
      }
    });

    es.addEventListener('booth', (e: MessageEvent) => {
      try {
        const b = JSON.parse(e.data) as BoothData;
        setBooth(b);
      } catch (err) {
        console.error('[SSE Booth Parse Error]', err);
      }
    });

    es.addEventListener('reset', () => {
      hydrate();
    });

    es.onerror = () => {
      setConnected(false);
      es.close();
      if (!reconnectTimeoutRef.current) {
        reconnectTimeoutRef.current = window.setTimeout(() => {
          reconnectTimeoutRef.current = null;
          connect();
        }, 2000);
      }
    };
  }, [hydrate]);

  useEffect(() => {
    hydrate();
    connect();

    return () => {
      if (eventSourceRef.current) {
        eventSourceRef.current.close();
      }
      if (reconnectTimeoutRef.current) {
        clearTimeout(reconnectTimeoutRef.current);
      }
    };
  }, [hydrate, connect]);

  const refreshCrates = useCallback(async () => {
    try {
      const res = await fetch('/api/crates');
      if (res.ok) {
        const data = await res.json();
        setCrates(data);
      }
    } catch (e) {
      console.warn('[refreshCrates Error]:', e);
    }
  }, []);

  const refreshBooth = useCallback(async () => {
    try {
      const res = await fetch('/api/booth');
      if (res.ok) {
        const data = await res.json();
        setBooth(data);
      }
    } catch (e) {
      console.warn('[refreshBooth Error]:', e);
    }
  }, []);

  return {
    stats,
    crates,
    alerts,
    booth,
    connected,
    lastTickTs,
    refreshCrates,
    refreshBooth,
  };
}
