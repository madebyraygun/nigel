import { signal, type Signal } from '../mixins/signal-watcher.js';
import {
  ApiError,
  appPasswordChangeRequired,
  appSignInRequired,
  type ApiClient,
} from '../api/index.js';
import type { MeResponse } from '../api/types.js';

/**
 * What a sign-in attempt told us, in the shape the sign-in screen needs.
 *
 * `code` — the password was right and the account has two-step on; ask for
 * the code and send all three again. `wait` — a rate limit or a busy server;
 * the form stays shut for `retryAfterMs`.
 */
export type SignInOutcome =
  | { ok: true; mustChangePassword: boolean }
  | { ok: false; kind: 'code' }
  | { ok: false; kind: 'refused'; message: string }
  | { ok: false; kind: 'wait'; message: string; retryAfterMs: number };

export type ChangeOwnPasswordOutcome = { ok: true } | { ok: false; message: string };

export type SignOutOutcome = { ok: true } | { ok: false; message: string };

export interface SignInInput {
  email: string;
  password: string;
  code?: string;
}

export interface Session {
  /** Who is signed in, from `GET /api/auth/me`; null until it answers or when it could not. */
  principal: Signal.State<MeResponse | null>;
  loadPrincipal(): Promise<void>;
  signIn(input: SignInInput): Promise<SignInOutcome>;
  changeOwnPassword(currentPassword: string, newPassword: string): Promise<ChangeOwnPasswordOutcome>;
  signOut(): Promise<SignOutOutcome>;
}

export interface SessionOptions {
  /** How the app starts over once signed out; injected because jsdom cannot reload. */
  reload?: () => void;
}

const BUSY_MESSAGE = 'Nigel is busy checking other sign-ins. Try again in a moment.';

function messageOf(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

let _session: Session | null = null;

export function initializeSession(client: ApiClient, options: SessionOptions = {}): Session {
  const reload = options.reload ?? (() => window.location.reload());
  const principal = signal<MeResponse | null>(null);

  const loadPrincipal = async (): Promise<void> => {
    try {
      const me = await client.me();
      principal.set(me);
      appPasswordChangeRequired.set(me.user?.mustChangePassword ?? false);
    } catch {
      // A 401 has already raised the signal that decides what is shown; any
      // other failure leaves the principal unknown, which shows no account.
      principal.set(null);
    }
  };

  const signIn = async (input: SignInInput): Promise<SignInOutcome> => {
    try {
      const { user } = await client.login(input);
      principal.set({ mode: 'shared', user, role: user.role });
      return { ok: true, mustChangePassword: user.mustChangePassword };
    } catch (error) {
      if (!(error instanceof ApiError)) {
        return { ok: false, kind: 'refused', message: messageOf(error) };
      }
      if (error.code === 'totp_required') return { ok: false, kind: 'code' };
      const retryAfterMs = error.retryAfterMs;
      if (retryAfterMs !== null) {
        const message = error.code === 'busy' ? BUSY_MESSAGE : error.message;
        return { ok: false, kind: 'wait', message, retryAfterMs };
      }
      return { ok: false, kind: 'refused', message: error.message };
    }
  };

  const changeOwnPassword = async (
    currentPassword: string,
    newPassword: string,
  ): Promise<ChangeOwnPasswordOutcome> => {
    try {
      await client.changeOwnPassword({ currentPassword, newPassword });
    } catch (error) {
      return { ok: false, message: messageOf(error) };
    }
    await loadPrincipal();
    return { ok: true };
  };

  const signOut = async (): Promise<SignOutOutcome> => {
    try {
      await client.logout();
    } catch (error) {
      // A session that had already ended is as signed out as this one gets.
      if (!(error instanceof ApiError && error.isSignInRequired)) {
        return { ok: false, message: messageOf(error) };
      }
    }
    principal.set(null);
    // Every screen and store holds what the last user loaded; starting over
    // is the one way to be sure none of it is left for the next.
    reload();
    return { ok: true };
  };

  _session = { principal, loadPrincipal, signIn, changeOwnPassword, signOut };
  appSignInRequired.set(false);
  appPasswordChangeRequired.set(false);
  return _session;
}

export function getSession(): Session {
  if (!_session) throw new Error('session used before initializeSession()');
  return _session;
}
