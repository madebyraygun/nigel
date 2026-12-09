import { signal, type Signal } from '../mixins/signal-watcher.js';
import {
  ApiError,
  appPasswordChangeRequired,
  appSignInRequired,
  type ApiClient,
} from '../api/index.js';
import type { MeResponse } from '../api/types.js';
import { allowUnload } from './unsaved.js';

/** A refusal the form shows as it is, or a wait it holds the form shut for. */
export type Refusal =
  | { ok: false; kind: 'refused'; message: string }
  | { ok: false; kind: 'wait'; message: string; retryAfterMs: number };

/**
 * What a sign-in attempt told us, in the shape the sign-in screen needs.
 *
 * `code` — the password was right and the account has two-step on; ask for
 * the code and send all three again. `wait` — a rate limit or a busy server;
 * the form stays shut for `retryAfterMs`. `restarting` — someone other than
 * the user whose session ended signed in, so the page is starting over rather
 * than showing them what the last user left open.
 */
export type SignInOutcome =
  | { ok: true; mustChangePassword: boolean; restarting: boolean }
  | { ok: false; kind: 'code' }
  | Refusal;

export type ChangeOwnPasswordOutcome = { ok: true } | Refusal;

export type SignOutOutcome = { ok: true } | { ok: false; message: string };

export interface SignInInput {
  email: string;
  password: string;
  code?: string;
}

export interface Session {
  /**
   * Who is signed in, from `GET /api/auth/me`; null until it first answers.
   * Kept through a failed or refused reload, so an expired session still
   * knows whose it was.
   */
  principal: Signal.State<MeResponse | null>;
  /** The last `me` failure other than a dead session, or null. */
  principalError: Signal.State<string | null>;
  loadPrincipal(): Promise<void>;
  signIn(input: SignInInput): Promise<SignInOutcome>;
  changeOwnPassword(currentPassword: string, newPassword: string): Promise<ChangeOwnPasswordOutcome>;
  signOut(): Promise<SignOutOutcome>;
}

export interface SessionOptions {
  /** How the app starts over once signed out; injected because jsdom cannot reload. */
  reload?: () => void;
  /**
   * Whether anything from the books has been loaded into this page. A sign-in
   * after that carries on in place only for the user it was loaded for.
   */
  booksShown?: () => boolean;
}

/** What one tab tells this browser's others. */
type SessionMessage = { type: 'signed-out' } | { type: 'signed-in'; userId: number };

export const BUSY_MESSAGE = 'Nigel is busy checking other sign-ins. Try again in a moment.';

/** Where a sign-out or a sign-in tells this browser's other tabs. */
export const SESSION_CHANNEL = 'nigel-session';

function messageOf(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function refusalOf(error: unknown): Refusal {
  if (error instanceof ApiError) {
    const retryAfterMs = error.retryAfterMs;
    if (retryAfterMs !== null) {
      const message = error.code === 'busy' ? BUSY_MESSAGE : error.message;
      return { ok: false, kind: 'wait', message, retryAfterMs };
    }
  }
  return { ok: false, kind: 'refused', message: messageOf(error) };
}

let _session: Session | null = null;
let _channel: BroadcastChannel | null = null;

export function initializeSession(client: ApiClient, options: SessionOptions = {}): Session {
  const reload = options.reload ?? (() => window.location.reload());
  const principal = signal<MeResponse | null>(null);
  const principalError = signal<string | null>(null);

  const booksShown = options.booksShown ?? (() => false);

  /** Start over on purpose: nothing unsaved is this person's to keep, so nothing asks first. */
  const restart = (): void => {
    allowUnload();
    reload();
  };

  _channel?.close();
  _channel = typeof BroadcastChannel === 'undefined' ? null : new BroadcastChannel(SESSION_CHANNEL);
  const channel = _channel;
  // The tabs share one cookie, so another tab's sign-out ended this tab's
  // session, and another tab's sign-in made this one's requests that user's.
  // Either way, what is on screen here may belong to someone else.
  if (channel) {
    channel.onmessage = (event: MessageEvent<SessionMessage>) => {
      const message = event.data;
      if (message?.type === 'signed-in' && principal.get()?.user?.id === message.userId) return;
      restart();
    };
  }
  const tell = (message: SessionMessage): void => channel?.postMessage(message);

  const loadPrincipal = async (): Promise<void> => {
    try {
      const me = await client.me();
      principal.set(me);
      principalError.set(null);
      // Both gates move together, so no render sees the one without the
      // other. The sign-in gate lifts here rather than on login: a session is
      // live when it answers, and a browser that refused the cookie has
      // signed in and is still signed out.
      appPasswordChangeRequired.set(me.user?.mustChangePassword ?? false);
      appSignInRequired.set(false);
    } catch (error) {
      // A dead session has already raised the gate that decides what is
      // shown. Anything else is a failed read, not a signed-out user: the
      // account and its Sign out stay, and the failure is said.
      principalError.set(
        error instanceof ApiError && error.isSignInRequired ? null : messageOf(error),
      );
    }
  };

  const signIn = async (input: SignInInput): Promise<SignInOutcome> => {
    const before = principal.get()?.user?.id ?? null;
    try {
      const { user } = await client.login(input);
      tell({ type: 'signed-in', userId: user.id });
      // Carry on in place only for the user the page was loaded for; a
      // previous user nobody knows (local mode, or a `me` that never
      // answered) is not that.
      if (booksShown() && before !== user.id) {
        restart();
        return { ok: true, mustChangePassword: user.mustChangePassword, restarting: true };
      }
      principal.set({ mode: 'shared', user, role: user.role });
      return { ok: true, mustChangePassword: user.mustChangePassword, restarting: false };
    } catch (error) {
      if (error instanceof ApiError && error.code === 'totp_required') {
        return { ok: false, kind: 'code' };
      }
      return refusalOf(error);
    }
  };

  const changeOwnPassword = async (
    currentPassword: string,
    newPassword: string,
  ): Promise<ChangeOwnPasswordOutcome> => {
    try {
      await client.changeOwnPassword({ currentPassword, newPassword });
    } catch (error) {
      return refusalOf(error);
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
    tell({ type: 'signed-out' });
    // Every screen and store holds what the last user loaded; starting over
    // is the one way to be sure none of it is left for the next.
    restart();
    return { ok: true };
  };

  _session = { principal, principalError, loadPrincipal, signIn, changeOwnPassword, signOut };
  appSignInRequired.set(false);
  appPasswordChangeRequired.set(false);
  return _session;
}

export function getSession(): Session {
  if (!_session) throw new Error('session used before initializeSession()');
  return _session;
}
