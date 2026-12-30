type ApiResponse = { success?: boolean; message?: string; error?: string; auth_required?: boolean };

export type GetJsonOptions = RequestInit & { promptAuthOn401?: boolean };

const OPERATOR_TOKEN_STORAGE_KEY = 'aavin_operator_token';
let authGeneration = 0;
let autoLoginPromise: Promise<boolean> | null = null;

function getSavedOperatorToken(): string | null {
  try {
    const raw = window.localStorage.getItem(OPERATOR_TOKEN_STORAGE_KEY);
    return raw && raw.trim() ? raw.trim() : null;
  } catch {
    return null;
  }
}

function saveOperatorToken(token: string): void {
  try {
    if (token.trim()) {
      window.localStorage.setItem(OPERATOR_TOKEN_STORAGE_KEY, token.trim());
    }
  } catch {
    // Ignore storage errors (e.g. private browsing / quota)
  }
}

function clearSavedOperatorToken(): void {
  try {
    window.localStorage.removeItem(OPERATOR_TOKEN_STORAGE_KEY);
  } catch {
    // Ignore storage errors
  }
}

export function getAuthGeneration(): number {
  return authGeneration;
}

export function bumpAuthGeneration(): number {
  authGeneration += 1;
  return authGeneration;
}

export async function getJson<T>(url: string, init?: GetJsonOptions): Promise<T> {
  const { promptAuthOn401 = true, ...fetchInit } = init ?? {};
  const requestGeneration = authGeneration;
  const response = await fetch(url, { credentials: 'same-origin', ...fetchInit });
  if (response.status === 401 && promptAuthOn401 && requestGeneration === authGeneration) {
    window.dispatchEvent(new CustomEvent('aavin-auth-required', { detail: { generation: requestGeneration } }));
  }
  const data = await response.json().catch(() => null) as T | null;
  const result = data as ApiResponse | null;
  if (!response.ok || result?.success === false || data == null) {
    const err = new Error(result?.message || result?.error || `Request failed (HTTP ${response.status}).`);
    (err as Error & { status?: number }).status = response.status;
    throw err;
  }
  return data;
}

async function post<T>(url: string, options?: RequestInit) {
  const data = await getJson<T & ApiResponse>(url, { credentials: 'same-origin', ...options, method: 'POST' });
  if (data.success !== true) throw new Error('The server did not confirm the update.');
  return data;
}

export function postJson<T = unknown>(url: string, payload?: object) {
  return post<T>(url, payload && {
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload),
  });
}

export function postForm(url: string, body: FormData) {
  return post(url, { body });
}

export function getAuthStatus() {
  return getJson<{ authenticated: boolean; auth_required: boolean; kiosk_public_reads?: boolean }>('/api/auth/status', {
    cache: 'no-store',
    promptAuthOn401: false,
  });
}

export async function loginOperator(token: string) {
  const trimmed = token.trim();
  const res = await post<{ authenticated: boolean }>('/api/auth/login', {
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ token: trimmed }),
  });
  const nextAuthenticated = Boolean(res.authenticated);
  if (nextAuthenticated) {
    saveOperatorToken(trimmed);
  }
  const generation = bumpAuthGeneration();
  window.dispatchEvent(new CustomEvent('aavin-auth-changed', {
    detail: { authenticated: nextAuthenticated, generation },
  }));
  return res;
}

export async function tryAutoLoginOperator(): Promise<boolean> {
  const saved = getSavedOperatorToken();
  if (!saved) return false;
  if (autoLoginPromise) return autoLoginPromise;
  autoLoginPromise = (async () => {
    try {
      const res = await loginOperator(saved);
      return Boolean(res.authenticated);
    } catch (error) {
      const status = (error as { status?: number } | undefined)?.status;
      if (status === 401) {
        clearSavedOperatorToken();
      }
      return false;
    } finally {
      autoLoginPromise = null;
    }
  })();
  return autoLoginPromise;
}

export async function logoutOperator() {
  const res = await post<{ authenticated: boolean }>('/api/auth/logout');
  const nextAuthenticated = Boolean(res.authenticated);
  if (!nextAuthenticated) {
    clearSavedOperatorToken();
  }
  const generation = bumpAuthGeneration();
  window.dispatchEvent(new CustomEvent('aavin-auth-changed', {
    detail: { authenticated: nextAuthenticated, generation },
  }));
  return res;
}

export type MutationResult = { ok: true } | { ok: false; message: string };
