import { afterEach, expect, it, vi } from 'vitest';
import { act, cleanup, renderHook } from '@testing-library/react';
import { useSSE } from '../hooks/useSSE';
import { useKioskAutoReload } from '../hooks/useKioskAutoReload';
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});
class Stream extends EventTarget {
  static last: Stream;
  constructor() {
    super();
    Stream.last = this;
  }
  onopen = () => {};
  close() {}
  emit(data: object) {
    this.dispatchEvent(new MessageEvent('tick', { data: JSON.stringify(data) }));
  }
}
const ok = (x: unknown) => new Response(JSON.stringify(x), { status: 200 });
const settle = () =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(10);
  });
it('keeps ambiguous IDs distinct and clears history on missed reset even when reloading fails', async () => {
  vi.useFakeTimers();
  vi.stubGlobal('EventSource', Stream);
  let old = true;
  const events = [11, 12].map((db_row_id) => ({ crate_id: 'old', id_ambiguous: true, db_row_id }));
  vi.stubGlobal('fetch', async (u: string) =>
    u === '/api/crates'
      ? old
        ? ok(events)
        : new Response('{}', { status: 503 })
      : ok(u === '/api/alerts' ? [] : { shift_start: old ? 'A' : 'B' }),
  );
  const { result } = renderHook(() => useSSE());
  await settle();
  const s = Stream.last;
  act(() => {
    s.onopen();
    s.emit({ shift_start: 'A' });
  });
  expect(result.current.crates).toHaveLength(2);
  old = false;
  act(() => s.emit({ shift_start: 'B' }));
  await settle();
  expect(result.current.statsStore.get()?.shift_start).toBe('B');
  expect(result.current.crates).toEqual([]);
  expect(result.current.cratesLoaded).toBe(false);
  expect(result.current.errors.crates).toBe(true);
});
it('retries repaired deployments after extended asset failures', async () => {
  vi.useFakeTimers();
  let changed = false,
    ready = false,
    checks = 0,
    reloads = 0,
    probes = 0;
  vi.stubGlobal('fetch', async (u: string) => {
    if (u === '/livez') {
      probes++;
      return ok({ live: true, boot_id: 'b' });
    }
    if (u === '/monitor')
      return new Response(
        '<div id="root"></div><script src="/assets/' + (changed ? 'new' : 'old') + '.js"></script>',
        { headers: { 'Content-Type': 'text/html' } },
      );
    checks++;
    return new Response(null, {
      status: ready ? 200 : 503,
      headers: { 'Content-Type': 'application/javascript' },
    });
  });
  renderHook(() =>
    useKioskAutoReload({
      live: true,
      connected: true,
      streamError: false,
      reconnectCount: 0,
      reloadPage: () => {
        reloads++;
      },
    }),
  );
  await settle();
  changed = true;
  await act(async () => {
    await vi.advanceTimersByTimeAsync(12 * 30000);
  });
  expect(checks).toBeGreaterThan(0);
  expect(reloads).toBe(0);
  ready = true;
  await act(async () => {
    window.dispatchEvent(new Event('online'));
    await vi.advanceTimersByTimeAsync(4 * 30000);
  });
  expect(probes).toBeGreaterThan(1);
  expect(reloads).toBe(1);
});
