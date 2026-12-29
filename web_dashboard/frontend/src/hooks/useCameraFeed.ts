import { useEffect, useRef, useState } from 'react';

const INITIAL_LOAD_TIMEOUT_MS = 5000;
const RETRY_DELAY_MS = 3000;
const STALLED_RETRY_MS = 15000;
const TELEMETRY_STALL_GRACE_MS = 2500;

export interface CameraFeedOptions {
  live?: boolean;
  stalled?: boolean;
  pipelineStatus?: string;
}

/**
 * Manages the MJPEG `<img>` stream without assuming every multipart frame fires
 * `onLoad` and without churning healthy streams. Covers initial hangs, network
 * errors, telemetry stalls, visibility changes, and explicit recovery cache-busting.
 */
export function useCameraFeed(reconnectKey = 0, options?: CameraFeedOptions) {
  const [unavailable, setUnavailable] = useState(false);
  const [stale, setStale] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const [errorSeq, setErrorSeq] = useState(0);
  const lastReconnectKey = useRef(reconnectKey);
  const telemetryStalled = Boolean(options?.stalled || options?.pipelineStatus === 'STALE');
  const wasTelemetryStalledRef = useRef(false);
  const needsRecoveryRefreshRef = useRef(false);
  const bumpAttempt = () => {
    setLoaded(false);
    setAttempt((value) => value + 1);
  };

  useEffect(() => {
    if (reconnectKey === lastReconnectKey.current) return;
    lastReconnectKey.current = reconnectKey;
    if (reconnectKey > 0) {
      bumpAttempt();
    }
  }, [reconnectKey]);

  // First-image / attempt load deadline so initial hangs surface unavailable instead of silent green.
  useEffect(() => {
    if (loaded) return;
    const deadline = window.setTimeout(() => {
      setStale(true);
      setUnavailable(true);
      bumpAttempt();
    }, INITIAL_LOAD_TIMEOUT_MS);
    return () => window.clearTimeout(deadline);
  }, [loaded, attempt]);

  useEffect(() => {
    if (!unavailable) return;
    const timer = window.setTimeout(() => bumpAttempt(), RETRY_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [unavailable, errorSeq]);

  // Guard against silent socket hangs when an MJPEG retry neither loads nor errors.
  useEffect(() => {
    if (!unavailable) return;
    const watchdog = window.setTimeout(() => bumpAttempt(), STALLED_RETRY_MS);
    return () => window.clearTimeout(watchdog);
  }, [unavailable, attempt]);

  // Track telemetry stall recovery: stay calm while healthy; mark stale & refresh on recovery.
  useEffect(() => {
    if (telemetryStalled) {
      wasTelemetryStalledRef.current = true;
      const t = window.setTimeout(() => {
        needsRecoveryRefreshRef.current = true;
        setStale(true);
      }, TELEMETRY_STALL_GRACE_MS);
      return () => window.clearTimeout(t);
    }
    if (wasTelemetryStalledRef.current) {
      wasTelemetryStalledRef.current = false;
      if (needsRecoveryRefreshRef.current) {
        needsRecoveryRefreshRef.current = false;
        setStale(false);
        bumpAttempt();
      } else {
        setStale(false);
        bumpAttempt();
      }
    }
  }, [telemetryStalled]);

  useEffect(() => {
    const onVisible = () => {
      if (document.visibilityState === 'visible' && (unavailable || stale || !loaded)) {
        bumpAttempt();
      }
    };
    document.addEventListener('visibilitychange', onVisible);
    return () => document.removeEventListener('visibilitychange', onVisible);
  }, [unavailable, stale, loaded]);

  return {
    unavailable,
    stale: stale || unavailable,
    imageProps: {
      src: attempt ? `/video_feed?retry=${attempt}` : '/video_feed',
      onLoad: () => {
        setLoaded(true);
        setUnavailable(false);
        setStale(false);
      },
      onError: () => {
        setLoaded(false);
        setUnavailable(true);
        setStale(true);
        setErrorSeq((value) => value + 1);
      },
    },
  };
}
