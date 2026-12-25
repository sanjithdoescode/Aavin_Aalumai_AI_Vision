import {
  createElement,
  useEffect,
  useState,
  type ComponentType,
  type ReactNode,
} from 'react';
import type {
  RareToasterProps,
  ToastAction,
  ToastOptions,
  ToastPromiseMessages,
  ToastType,
} from '@/components/ui/toast';

export type { RareToasterProps, ToastAction, ToastOptions, ToastPromiseMessages, ToastType };

type ToastModule = typeof import('@/components/ui/toast');
type ToastId = string | number;
type ToastMethod = 'default' | 'success' | 'error' | 'warning' | 'info' | 'loading';

type QueuedCall =
  | {
      kind: 'show';
      method: ToastMethod;
      title: ReactNode;
      options: ToastOptions & { id: ToastId };
    }
  | {
      kind: 'dismiss';
      id?: ToastId;
    };

let nextLocalId = 1;
let loadedModule: ToastModule | null = null;
let loadPromise: Promise<ToastModule> | null = null;
let toasterRequested = false;
let toasterMounted = false;
const pendingQueue: QueuedCall[] = [];
const listeners = new Set<() => void>();

function notifyListeners() {
  for (const listener of listeners) {
    listener();
  }
}

function invokeCall(mod: ToastModule, call: QueuedCall) {
  if (call.kind === 'dismiss') {
    mod.toast.dismiss(call.id);
    return;
  }
  if (call.method === 'default') {
    mod.toast(call.title, call.options);
    return;
  }
  mod.toast[call.method](call.title, call.options);
}

function flushQueue() {
  if (!loadedModule || !toasterMounted || pendingQueue.length === 0) return;
  const queued = pendingQueue.splice(0, pendingQueue.length);
  for (const call of queued) {
    invokeCall(loadedModule, call);
  }
}

function ensureToastModule(): Promise<ToastModule> {
  if (!toasterRequested) {
    toasterRequested = true;
    notifyListeners();
  }
  if (loadedModule) return Promise.resolve(loadedModule);
  if (!loadPromise) {
    loadPromise = import('@/components/ui/toast').then((mod) => {
      loadedModule = mod;
      notifyListeners();
      flushQueue();
      return mod;
    });
  }
  return loadPromise;
}

function enqueueOrRun(method: ToastMethod, title: ReactNode, options?: ToastOptions): ToastId {
  const id: ToastId = options?.id ?? `aavin-toast-${nextLocalId++}`;
  const resolvedOptions: ToastOptions & { id: ToastId } = { ...options, id };

  if (loadedModule && toasterMounted) {
    invokeCall(loadedModule, { kind: 'show', method, title, options: resolvedOptions });
    return id;
  }

  pendingQueue.push({ kind: 'show', method, title, options: resolvedOptions });
  void ensureToastModule();
  return id;
}

function dismiss(id?: ToastId) {
  if (loadedModule && toasterMounted) {
    loadedModule.toast.dismiss(id);
    return;
  }
  if (!toasterRequested && pendingQueue.length === 0) return;
  pendingQueue.push({ kind: 'dismiss', id });
  void ensureToastModule();
}

const resolveMessage = <V,>(value: ReactNode | ((input: V) => ReactNode), input: V) =>
  typeof value === 'function' ? value(input) : value;

function promise<T>(
  task: Promise<T> | (() => Promise<T>),
  messages: ToastPromiseMessages<T>,
  options: ToastOptions = {},
): Promise<T> {
  const id = enqueueOrRun('loading', messages.loading, {
    ...options,
    duration: Infinity,
  });

  const settle = (method: 'success' | 'error', title: ReactNode) =>
    enqueueOrRun(method, title, { ...options, id, duration: options.duration });

  const pending = typeof task === 'function' ? task() : task;
  pending
    .then((data) => settle('success', resolveMessage(messages.success, data)))
    .catch((error) => settle('error', resolveMessage(messages.error, error)));
  return pending;
}

const createVariant =
  (method: ToastMethod) =>
  (title: ReactNode, options?: ToastOptions): ToastId =>
    enqueueOrRun(method, title, options);

export const toast = Object.assign(createVariant('default'), {
  success: createVariant('success'),
  error: createVariant('error'),
  warning: createVariant('warning'),
  info: createVariant('info'),
  loading: createVariant('loading'),
  promise,
  dismiss,
});

function MountedToasterBridge({
  ToasterComponent,
  toasterProps,
}: {
  ToasterComponent: ComponentType<RareToasterProps>;
  toasterProps: RareToasterProps;
}) {
  useEffect(() => {
    toasterMounted = true;
    flushQueue();
    return () => {
      toasterMounted = false;
    };
  }, []);

  return createElement(ToasterComponent, toasterProps);
}

export function LazyToaster(props: RareToasterProps) {
  const [ToasterComponent, setToasterComponent] = useState<ComponentType<RareToasterProps> | null>(
    () => (toasterRequested && loadedModule ? loadedModule.Toaster : null),
  );

  useEffect(() => {
    let active = true;

    const sync = () => {
      if (!active || !toasterRequested) return;
      if (loadedModule) {
        setToasterComponent(() => loadedModule!.Toaster);
      } else {
        void ensureToastModule().then((mod) => {
          if (active) setToasterComponent(() => mod.Toaster);
        });
      }
    };

    listeners.add(sync);
    sync();

    return () => {
      active = false;
      listeners.delete(sync);
    };
  }, []);

  if (!ToasterComponent) return null;

  return createElement(MountedToasterBridge, {
    ToasterComponent,
    toasterProps: props,
  });
}

/** Test-only helper to reset facade state between isolated unit tests. */
export function __resetToastFacadeForTests() {
  nextLocalId = 1;
  loadedModule = null;
  loadPromise = null;
  toasterRequested = false;
  toasterMounted = false;
  pendingQueue.length = 0;
  listeners.clear();
}
