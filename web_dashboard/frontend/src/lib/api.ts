type ApiResponse = { success?: boolean; message?: string; error?: string; auth_required?: boolean };

export async function getJson<T>(url: string, init?: RequestInit): Promise<T> {
  const response = await fetch(url, { credentials: 'same-origin', ...init });
  if (response.status === 401) {
    window.dispatchEvent(new CustomEvent('aavin-auth-required'));
  }
  const data = await response.json().catch(() => null) as T | null;
  const result = data as ApiResponse | null;
  if (!response.ok || result?.success === false || data == null) {
    throw new Error(result?.message || result?.error || `Request failed (HTTP ${response.status}).`);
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
  return getJson<{ authenticated: boolean; auth_required: boolean }>('/api/auth/status');
}

export async function loginOperator(token: string) {
  const res = await post<{ authenticated: boolean }>('/api/auth/login', {
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ token }),
  });
  window.dispatchEvent(new CustomEvent('aavin-auth-changed', { detail: { authenticated: true } }));
  return res;
}

export async function logoutOperator() {
  const res = await post<{ authenticated: boolean }>('/api/auth/logout');
  window.dispatchEvent(new CustomEvent('aavin-auth-changed', { detail: { authenticated: false } }));
  return res;
}

export type MutationResult = { ok: true } | { ok: false; message: string };
