import { useEffect, useRef, useState } from 'react';

const RETRY_DELAY_MS = 3000;
const STALLED_RETRY_MS = 15000;

/**
 * Manages the MJPEG `<img>` stream with bounded error retries and explicit
 * cache-busting when `reconnectKey` advances after an SSE reconnection.
 */
export function useCameraFeed(reconnectKey = 0) {
  const [unavailable, setUnavailable] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const [errorSeq, setErrorSeq] = useState(0);
  const lastReconnectKey = useRef(reconnectKey);

  useEffect(() => {
    if (reconnectKey === lastReconnectKey.current) return;
    lastReconnectKey.current = reconnectKey;
    if (reconnectKey > 0) {
      setAttempt((value) => value + 1);
    }
  }, [reconnectKey]);

  useEffect(() => {
    if (!unavailable) return;
    const timer = window.setTimeout(() => setAttempt((value) => value + 1), RETRY_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [unavailable, errorSeq]);

  // Guard against silent socket hangs when an MJPEG retry neither loads nor errors.
  useEffect(() => {
    if (!unavailable) return;
    const watchdog = window.setTimeout(() => setAttempt((value) => value + 1), STALLED_RETRY_MS);
    return () => window.clearTimeout(watchdog);
  }, [unavailable, attempt]);

  return {
    unavailable,
    imageProps: {
      src: attempt ? `/video_feed?retry=${attempt}` : '/video_feed',
      onLoad: () => setUnavailable(false),
      onError: () => {
        setUnavailable(true);
        setErrorSeq((value) => value + 1);
      },
    },
  };
}
