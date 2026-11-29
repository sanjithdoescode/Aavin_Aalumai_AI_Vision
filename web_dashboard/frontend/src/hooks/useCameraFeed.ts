import { useEffect, useState } from 'react';

export function useCameraFeed() {
  const [unavailable, setUnavailable] = useState(false);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    if (!unavailable) return;
    const timer = window.setTimeout(() => setAttempt((value) => value + 1), 3000);
    return () => window.clearTimeout(timer);
  }, [unavailable, attempt]);

  return {
    unavailable,
    imageProps: {
      src: attempt ? `/video_feed?retry=${attempt}` : '/video_feed',
      onLoad: () => setUnavailable(false),
      onError: () => setUnavailable(true),
    },
  };
}
