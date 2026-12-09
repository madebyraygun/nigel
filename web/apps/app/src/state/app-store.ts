import { signal, computed, Signal } from '../mixins/signal-watcher.js';
import {
  ApiError,
  appLocked,
  appPasswordChangeRequired,
  appSignInRequired,
  type ApiClient,
} from '../api/index.js';
import type { SetupRequest, StatusResponse } from '../api/types.js';
import { initializeSession, type Session } from './session.js';

/**
 * Read-only view handed to consumers. Mutation goes through the store's
 * actions, which keep the derived flags consistent.
 */
export interface ReadonlySignal<T> {
  get(): T;
}

/** What an unlock attempt told us, in the shape the unlock screen needs. */
export type UnlockOutcome =
  | { ok: true }
  | { ok: false; message: string; attemptsRemaining?: number; retryAfterMs?: number };

/**
 * Where the app is in its boot sequence.
 *
 * `sign-in` — the server is shared and this browser has no live session, so
 * the sign-in gate is the only thing rendered. Nothing about the books is
 * shown before it, not even their name.
 * `change-password` — signed in with a temporary password, which has to be
 * replaced before the server will answer anything else.
 * `no-access` — signed in, but the server's role check refuses this user the
 * status every screen starts from, so there is nothing to open but Sign out.
 * `starting` — the first `/api/status` has not answered yet.
 * `locked` — the database is encrypted and this process has no key, so the
 * unlock gate is the only thing rendered and no screen exists to fetch data.
 * `needs-setup` — there is no database yet, so the setup gate collects the
 * four answers a set of books is created from.
 * `failed` — status could not be read at all.
 * `ready` — the app proper.
 */
export type BootPhase =
  | 'sign-in'
  | 'change-password'
  | 'no-access'
  | 'starting'
  | 'locked'
  | 'needs-setup'
  | 'failed'
  | 'ready';

/** What a data-directory switch reported. */
export type SwitchOutcome = { ok: true } | { ok: false; message: string };

/** What a setup attempt reported. */
export type SetupOutcome = { ok: true } | { ok: false; message: string };

export interface AppStore {
  status: ReadonlySignal<StatusResponse | null>;
  statusLoading: ReadonlySignal<boolean>;
  statusError: ReadonlySignal<ApiError | null>;

  boot: Signal.Computed<BootPhase>;
  locked: Signal.Computed<boolean>;
  initialized: Signal.Computed<boolean>;
  companyName: Signal.Computed<string>;
  version: Signal.Computed<string>;

  /** Who is signed in, and the sign-in and sign-out actions. */
  session: Session;

  /**
   * Who is signed in, then the status: the order the gates are decided in.
   * Run at boot and again once a sign-in or a password change lands.
   */
  start(): Promise<void>;
  refreshStatus(): Promise<void>;
  unlock(password: string): Promise<UnlockOutcome>;
  runSetup(input: SetupRequest): Promise<SetupOutcome>;
  switchDataDir(path: string): Promise<SwitchOutcome>;
}

export interface AppStoreOptions {
  /**
   * How the app restarts itself after a data-directory switch.
   *
   * Injected because jsdom cannot implement `location.reload`, and because the
   * point of the reload is that every screen re-derives from a fresh status —
   * which is exactly what a test needs to observe.
   */
  reload?: () => void;
}

let _status: Signal.State<StatusResponse | null>;
let _statusLoading: Signal.State<boolean>;
let _statusError: Signal.State<ApiError | null>;
let _store: AppStore | null = null;

export function initializeAppStore(
  client: ApiClient,
  options: AppStoreOptions = {},
): AppStore {
  const reload = options.reload ?? (() => window.location.reload());
  _status = signal<StatusResponse | null>(null);
  const session = initializeSession(client, { reload, booksShown: () => _status.get() !== null });
  _statusLoading = signal(false);
  _statusError = signal<ApiError | null>(null);

  const refreshStatus = async (): Promise<void> => {
    _statusLoading.set(true);
    try {
      _status.set(await client.getStatus());
      _statusError.set(null);
    } catch (error) {
      _statusError.set(
        error instanceof ApiError
          ? error
          : new ApiError({
              code: 'unknown',
              rawCode: 'unknown',
              message: String(error),
              status: 0,
            }),
      );
    } finally {
      _statusLoading.set(false);
    }
  };

  const start = async (): Promise<void> => {
    await session.loadPrincipal();
    // Status would only be refused the same way; the gate is already decided.
    if (appSignInRequired.get()) return;
    await refreshStatus();
  };

  const unlock = async (password: string): Promise<UnlockOutcome> => {
    try {
      await client.unlock(password);
      await refreshStatus();
      return { ok: true };
    } catch (error) {
      if (!(error instanceof ApiError)) {
        return { ok: false, message: String(error) };
      }
      const details = error.invalidPasswordDetails();
      return {
        ok: false,
        message: error.message,
        ...(details ?? {}),
      };
    }
  };

  const runSetup = async (input: SetupRequest): Promise<SetupOutcome> => {
    try {
      _status.set(await client.setup(input));
      _statusError.set(null);
    } catch (error) {
      return {
        ok: false,
        message: error instanceof ApiError ? error.message : String(error),
      };
    }
    // The route answers the fresh status, so the phase moves without a second
    // round trip; the refresh is what picks up the background update check.
    await refreshStatus();
    return { ok: true };
  };

  const switchDataDir = async (path: string): Promise<SwitchOutcome> => {
    try {
      await client.setDataDir(path);
    } catch (error) {
      return {
        ok: false,
        message: error instanceof ApiError ? error.message : String(error),
      };
    }
    // Everything on screen describes the database we just stopped serving, so
    // the honest move is to start over rather than patch state item by item.
    reload();
    return { ok: true };
  };

  _store = {
    status: _status,
    statusLoading: _statusLoading,
    statusError: _statusError,

    // Either source can be authoritative first: status reports it at load,
    // and a 423 on any later call raises it without a status round trip.
    locked: computed(() => (_status.get()?.locked ?? false) || appLocked.get()),
    // Derived rather than stored, so a 423 from any later call sends the whole
    // app back to the gate without a bespoke code path.
    boot: computed((): BootPhase => {
      // Ahead of everything: an expired session must not leave a screen up
      // that can only answer with errors, and a temporary password must be
      // replaced before the server will answer anything else.
      if (appSignInRequired.get()) return 'sign-in';
      if (appPasswordChangeRequired.get()) return 'change-password';
      if (_statusError.get()?.isRoleForbidden) return 'no-access';
      const locked = (_status.get()?.locked ?? false) || appLocked.get();
      // Locked wins: an encrypted file is somebody's books, and offering to
      // set up over it would be offering to replace them.
      if (locked) return 'locked';
      const status = _status.get();
      if (status && !status.initialized) return 'needs-setup';
      if (_statusError.get()) return 'failed';
      if (!status) return 'starting';
      return 'ready';
    }),
    initialized: computed(() => _status.get()?.initialized ?? false),
    companyName: computed(() => _status.get()?.companyName || 'Nigel'),
    version: computed(() => _status.get()?.version ?? ''),

    session,
    start,
    refreshStatus,
    unlock,
    runSetup,
    switchDataDir,
  };

  return _store;
}

export function getAppStore(): AppStore {
  if (!_store) {
    throw new Error('app store used before initializeAppStore()');
  }
  return _store;
}

/** Test seam: drop the singleton so each test starts clean. */
export function resetAppStore(): void {
  _store = null;
}
