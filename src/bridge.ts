// Unified Mail Grid desktop bridge: routes seamlessly to Tauri v2 Rust backend
// (or falls back to Electron preload bridge when running under legacy Electron).

type TauriCore = {
  invoke: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
  transformCallback: (cb: (payload: unknown) => void, once?: boolean) => number;
};

declare global {
  interface Window {
    __TAURI_INTERNALS__?: TauriCore;
  }
}

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && typeof window.__TAURI_INTERNALS__?.invoke === 'function';
}

export function installTauriBridge() {
  if (typeof window === 'undefined' || window.mailgrid || !isTauriRuntime()) return;
  const tauri = window.__TAURI_INTERNALS__!;
  const listeners = new Set<(event: string, data: unknown) => void>();

  // Subscribe to Tauri's `mailgrid:event` channel once
  const cbId = tauri.transformCallback((raw: unknown) => {
    const payload = (raw as { payload?: { event?: string; data?: unknown } })?.payload;
    if (payload?.event) {
      listeners.forEach((fn) => fn(payload.event!, payload.data));
    }
  });
  void tauri
    .invoke('plugin:event|listen', {
      event: 'mailgrid:event',
      target: { kind: 'Any' },
      handler: cbId,
    })
    .catch(() => {});

  window.mailgrid = {
    request: <T,>(method: string, params: unknown = {}) =>
      tauri.invoke<T>('mailgrid_request', { method, params }),
    openSystemSettings: (kind) => tauri.invoke<void>('mailgrid_system_settings', { kind }),
    testNotification: () => tauri.invoke<void>('mailgrid_test_notification'),
    relaunch: () => tauri.invoke<void>('mailgrid_relaunch'),
    restart: () => tauri.invoke<{ running: boolean }>('mailgrid_restart'),
    openExternal: (url) => tauri.invoke<void>('mailgrid_open_external', { url }),
    copy: (value, label) => tauri.invoke<boolean>('mailgrid_copy', { value, label }),
    onEvent: (callback) => {
      listeners.add(callback);
      return () => {
        listeners.delete(callback);
      };
    },
  };
}
