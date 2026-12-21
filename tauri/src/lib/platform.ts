import type { BackendConfig, RuntimeEnvironment } from './types';

interface TauriInternals {
  invoke: <T = unknown>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
}

interface DahowWindowConfig {
  baseUrl?: string;
  token?: string;
}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: TauriInternals;
    __DAHOW_CONFIG__?: DahowWindowConfig;
  }
}

const TOKEN_STORAGE_KEY = 'dahow_session_token';

function readUrlToken(): string {
  try {
    const params = new URLSearchParams(window.location.search);
    const token = params.get('token');
    if (token) {
      sessionStorage.setItem(TOKEN_STORAGE_KEY, token);
      return token;
    }
    return sessionStorage.getItem(TOKEN_STORAGE_KEY) || '';
  } catch {
    return '';
  }
}

export function detectEnvironment(): RuntimeEnvironment {
  if (typeof window !== 'undefined' && window.__TAURI_INTERNALS__?.invoke) {
    return 'tauri';
  }
  if (typeof navigator !== 'undefined' && /CEF|DahowCEF/i.test(navigator.userAgent)) {
    return 'cef';
  }
  if (typeof window !== 'undefined' && window.__DAHOW_CONFIG__) {
    return 'cef';
  }
  if (typeof window !== 'undefined' && new URLSearchParams(window.location.search).has('token')) {
    return 'cef';
  }
  return 'browser';
}

export async function resolveBackendConfig(): Promise<BackendConfig> {
  const env = detectEnvironment();

  if (env === 'tauri' && window.__TAURI_INTERNALS__?.invoke) {
    try {
      const cfg = await window.__TAURI_INTERNALS__.invoke<{
        baseUrl?: string;
        base_url?: string;
        token?: string;
        status?: string;
      }>('get_backend_config');
      const baseUrl = (cfg.baseUrl || cfg.base_url || 'http://127.0.0.1:8000').replace(/\/+$/, '');
      return {
        baseUrl,
        token: cfg.token || '',
        status: cfg.status || 'running',
        env: 'tauri',
      };
    } catch {
      return {
        baseUrl: (import.meta.env.VITE_BACKEND_URL || 'http://127.0.0.1:8000').replace(/\/+$/, ''),
        token: import.meta.env.VITE_BACKEND_TOKEN || '',
        status: 'fallback',
        env: 'tauri',
      };
    }
  }

  const injected = typeof window !== 'undefined' ? window.__DAHOW_CONFIG__ : undefined;
  const urlToken = readUrlToken();
  const viteUrl = (import.meta.env.VITE_BACKEND_URL as string | undefined) || '';
  const viteToken = (import.meta.env.VITE_BACKEND_TOKEN as string | undefined) || '';

  if (injected?.baseUrl || injected?.token) {
    return {
      baseUrl: (injected.baseUrl || window.location.origin).replace(/\/+$/, ''),
      token: injected.token || urlToken || viteToken,
      status: 'injected',
      env,
    };
  }

  // Same-origin (CEF static-dir or Vite dev proxy) with optional bootstrap check
  const baseUrl = viteUrl ? viteUrl.replace(/\/+$/, '') : '';
  let token = urlToken || viteToken;

  if (!token) {
    try {
      const resp = await fetch(`${baseUrl}/api/bootstrap`, { credentials: 'same-origin' });
      if (resp.ok) {
        const data = (await resp.json()) as { token?: string; baseUrl?: string };
        if (data.token) {
          token = data.token;
          sessionStorage.setItem(TOKEN_STORAGE_KEY, token);
        }
      }
    } catch {
      // Optional endpoint; ignore when unavailable or offline
    }
  }

  return {
    baseUrl,
    token,
    status: 'ready',
    env,
  };
}

export async function restartNativeBackend(): Promise<boolean> {
  if (window.__TAURI_INTERNALS__?.invoke) {
    try {
      await window.__TAURI_INTERNALS__.invoke('restart_backend');
      return true;
    } catch {
      return false;
    }
  }
  return false;
}

export async function saveCsvFile(filename: string, csvBody: string): Promise<string> {
  const safeName = filename.endsWith('.csv') ? filename : `${filename}.csv`;
  const withBom = csvBody.startsWith('\uFEFF') ? csvBody : `\uFEFF${csvBody}`;

  if (window.__TAURI_INTERNALS__?.invoke) {
    try {
      const savedPath = await window.__TAURI_INTERNALS__.invoke<string | null>('save_csv_file', {
        filename: safeName,
        content: withBom,
      });
      if (savedPath) {
        return `已儲存至 ${savedPath}`;
      }
      return '已取消儲存';
    } catch {
      // Fallback to browser download if native dialog unavailable
    }
  }

  const blob = new Blob([withBom], { type: 'text/csv;charset=utf-8;' });
  const url = URL.createObjectURL(blob);
  const link = document.createElement('a');
  link.href = url;
  link.download = safeName;
  document.body.appendChild(link);
  link.click();
  document.body.removeChild(link);
  URL.revokeObjectURL(url);
  return `已下載 ${safeName}`;
}
