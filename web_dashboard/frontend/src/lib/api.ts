type ApiResponse = { success?: boolean; message?: string; error?: string };

export async function getJson<T>(url: string, init?: RequestInit): Promise<T> {
  const response = await fetch(url, init);
  const data = await response.json().catch(() => null) as T | null;
  const result = data as ApiResponse | null;
  if (!response.ok || result?.success === false || data == null) {
    throw new Error(result?.message || result?.error || `Request failed (HTTP ${response.status}).`);
  }
  return data;
}

async function post<T>(url: string, options?: RequestInit) {
  const data = await getJson<T & ApiResponse>(url, { ...options, method: 'POST' });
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

export type MutationResult = { ok: true } | { ok: false; message: string };
