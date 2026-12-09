import { describe, it, expect, vi, beforeEach } from 'vitest';
import { ApiError, appPasswordChangeRequired, appSignInRequired } from '../api/index.js';
import {
  resetUnloadAllowed,
  setUnsavedChanges,
  unloadAllowed,
  unsavedChanges,
} from './unsaved.js';
import { BUSY_MESSAGE, SESSION_CHANNEL, getSession, initializeSession } from './session.js';

const signedOut = () =>
  new ApiError({
    code: 'unauthorized',
    rawCode: 'unauthorized',
    message: 'Sign in to continue.',
    status: 401,
    details: { mode: 'shared' },
  });
import { ACME_ADMIN, FakeApiClient, sharedMe } from '../__mocks__/fake-api-client.js';

describe('session', () => {
  beforeEach(() => {
    appSignInRequired.set(false);
    appPasswordChangeRequired.set(false);
    resetUnloadAllowed();
    setUnsavedChanges(null);
  });

  it('loads who is signed in, and raises the password gate when one is due', async () => {
    const client = new FakeApiClient();
    client.meResponse = sharedMe({ ...ACME_ADMIN, mustChangePassword: true });
    const session = initializeSession(client);
    await session.loadPrincipal();
    expect(session.principal.get()?.user?.email).toBe('owner@acme.example');
    expect(appPasswordChangeRequired.get()).toBe(true);
  });

  it('knows nobody when who-am-I cannot be answered', async () => {
    const client = new FakeApiClient();
    client.meError = new Error('offline');
    const session = initializeSession(client);
    await session.loadPrincipal();
    expect(session.principal.get()).toBeNull();
    expect(session.principalError.get()).toBe('offline');
  });

  it('lifts the sign-in gate only when who-am-I answers', async () => {
    const client = new FakeApiClient();
    client.meResponse = sharedMe(ACME_ADMIN);
    const session = initializeSession(client);
    appSignInRequired.set(true);
    await session.signIn({ email: 'owner@acme.example', password: 'x' });
    expect(appSignInRequired.get()).toBe(true);
    await session.loadPrincipal();
    expect(appSignInRequired.get()).toBe(false);
  });

  it('keeps who was signed in through a failed reload of it', async () => {
    const client = new FakeApiClient();
    client.meResponse = sharedMe(ACME_ADMIN);
    const session = initializeSession(client);
    await session.loadPrincipal();
    client.meError = new Error('offline');
    await session.loadPrincipal();
    expect(session.principal.get()?.user?.email).toBe('owner@acme.example');
    expect(session.principalError.get()).toBe('offline');
    client.meError = null;
    await session.loadPrincipal();
    expect(session.principalError.get()).toBeNull();
  });

  it('keeps who was signed in when the session ends, without calling it an error', async () => {
    const client = new FakeApiClient();
    client.meResponse = sharedMe(ACME_ADMIN);
    const session = initializeSession(client);
    await session.loadPrincipal();
    client.meError = signedOut();
    await session.loadPrincipal();
    expect(session.principal.get()?.user?.email).toBe('owner@acme.example');
    expect(session.principalError.get()).toBeNull();
    expect(appSignInRequired.get()).toBe(true);
  });

  it("says Nigel's own words for a busy server, whatever the server's were", async () => {
    const client = new FakeApiClient();
    client.loginErrors = [
      new ApiError({
        code: 'busy',
        rawCode: 'busy',
        message: 'Server busy.',
        status: 503,
        details: { retryAfterMs: 2000 },
      }),
    ];
    const session = initializeSession(client);
    await expect(session.signIn({ email: 'owner@acme.example', password: 'x' })).resolves.toEqual({
      ok: false,
      kind: 'wait',
      message: BUSY_MESSAGE,
      retryAfterMs: 2000,
    });
  });

  it('starts over, rather than showing the last user, when someone else signs in', async () => {
    const reload = vi.fn();
    const client = new FakeApiClient();
    client.meResponse = sharedMe(ACME_ADMIN);
    const session = initializeSession(client, { reload, booksShown: () => true });
    await session.loadPrincipal();
    setUnsavedChanges({ heading: 'Discard?', message: 'Not saved.' });
    client.signInAs = { ...ACME_ADMIN, id: 2, email: 'sam@acme.example' };
    const outcome = await session.signIn({ email: 'sam@acme.example', password: 'x' });
    expect(outcome).toMatchObject({ ok: true, restarting: true });
    expect(reload).toHaveBeenCalledOnce();
    expect(session.principal.get()?.user?.email).toBe('owner@acme.example');
    // The last user's draft does not get to ask the next one "Leave site?".
    expect(unloadAllowed()).toBe(true);
    expect(unsavedChanges()).toBeNull();
  });

  it('starts over when nobody knows who the page was loaded for', async () => {
    const reload = vi.fn();
    const client = new FakeApiClient();
    const session = initializeSession(client, { reload, booksShown: () => true });
    await session.loadPrincipal();
    expect(session.principal.get()?.user).toBeNull();
    const outcome = await session.signIn({ email: 'owner@acme.example', password: 'x' });
    expect(outcome).toMatchObject({ ok: true, restarting: true });
    expect(reload).toHaveBeenCalledOnce();
  });

  it('carries on in place when nothing from the books was loaded yet', async () => {
    const reload = vi.fn();
    const session = initializeSession(new FakeApiClient(), { reload, booksShown: () => false });
    const outcome = await session.signIn({ email: 'owner@acme.example', password: 'x' });
    expect(outcome).toMatchObject({ ok: true, restarting: false });
    expect(reload).not.toHaveBeenCalled();
    expect(unloadAllowed()).toBe(false);
  });

  it('carries on in place when the same user signs back in', async () => {
    const reload = vi.fn();
    const client = new FakeApiClient();
    client.meResponse = sharedMe(ACME_ADMIN);
    const session = initializeSession(client, { reload, booksShown: () => true });
    await session.loadPrincipal();
    const outcome = await session.signIn({ email: 'owner@acme.example', password: 'x' });
    expect(outcome).toMatchObject({ ok: true, restarting: false });
    expect(reload).not.toHaveBeenCalled();
  });

  it('starts over once signed out', async () => {
    const reload = vi.fn();
    const session = initializeSession(new FakeApiClient(), { reload });
    await expect(session.signOut()).resolves.toEqual({ ok: true });
    expect(reload).toHaveBeenCalledOnce();
    expect(session.principal.get()).toBeNull();
  });

  it("tells this browser's other tabs to start over too", async () => {
    const tab = new BroadcastChannel(SESSION_CHANNEL);
    const heard = new Promise<unknown>((resolve) => {
      tab.onmessage = (event) => resolve(event.data);
    });
    try {
      initializeSession(new FakeApiClient(), { reload: vi.fn() });
      await getSession().signOut();
      await expect(heard).resolves.toEqual({ type: 'signed-out' });
    } finally {
      tab.close();
    }
  });

  it('starts over when another tab signs out', async () => {
    const reload = vi.fn();
    initializeSession(new FakeApiClient(), { reload });
    const tab = new BroadcastChannel(SESSION_CHANNEL);
    try {
      tab.postMessage({ type: 'signed-out' });
      await vi.waitFor(() => expect(reload).toHaveBeenCalledOnce());
    } finally {
      tab.close();
    }
  });

  it('tells the other tabs who signed in', async () => {
    const tab = new BroadcastChannel(SESSION_CHANNEL);
    const heard = new Promise<unknown>((resolve) => {
      tab.onmessage = (event) => resolve(event.data);
    });
    try {
      const client = new FakeApiClient();
      client.signInAs = { ...ACME_ADMIN, id: 7 };
      await initializeSession(client, { reload: vi.fn() }).signIn({
        email: 'owner@acme.example',
        password: 'x',
      });
      await expect(heard).resolves.toEqual({ type: 'signed-in', userId: 7 });
    } finally {
      tab.close();
    }
  });

  it('starts over when another tab signs in as someone else, and not for the same user', async () => {
    const reload = vi.fn();
    const client = new FakeApiClient();
    client.meResponse = sharedMe(ACME_ADMIN);
    const session = initializeSession(client, { reload });
    await session.loadPrincipal();
    const tab = new BroadcastChannel(SESSION_CHANNEL);
    try {
      tab.postMessage({ type: 'signed-in', userId: ACME_ADMIN.id });
      await new Promise((r) => setTimeout(r, 20));
      expect(reload).not.toHaveBeenCalled();
      tab.postMessage({ type: 'signed-in', userId: ACME_ADMIN.id + 1 });
      await vi.waitFor(() => expect(reload).toHaveBeenCalledOnce());
    } finally {
      tab.close();
    }
  });

  it('counts a session that had already ended as signed out', async () => {
    const reload = vi.fn();
    const client = new FakeApiClient();
    client.logoutError = new ApiError({
      code: 'unauthorized',
      rawCode: 'unauthorized',
      message: 'Sign in.',
      status: 401,
      details: { mode: 'shared' },
    });
    const session = initializeSession(client, { reload });
    await expect(session.signOut()).resolves.toEqual({ ok: true });
    expect(reload).toHaveBeenCalledOnce();
  });

  it('stays put and says why when sign-out could not reach the server', async () => {
    const reload = vi.fn();
    const client = new FakeApiClient();
    client.logoutError = new ApiError({
      code: 'unknown',
      rawCode: 'network_error',
      message: 'Could not reach the nigel server.',
      status: 0,
    });
    const session = initializeSession(client, { reload });
    await expect(session.signOut()).resolves.toEqual({
      ok: false,
      message: 'Could not reach the nigel server.',
    });
    expect(reload).not.toHaveBeenCalled();
  });

  it('turns a refused password change into its message', async () => {
    const client = new FakeApiClient();
    client.changeOwnPasswordError = new ApiError({
      code: 'bad_request',
      rawCode: 'bad_request',
      message: 'Use at least 12 characters.',
      status: 400,
      details: { reason: 'too_short' },
    });
    const session = initializeSession(client);
    await expect(session.changeOwnPassword('a', 'b')).resolves.toEqual({
      ok: false,
      kind: 'refused',
      message: 'Use at least 12 characters.',
    });
  });

  it('holds a password change to the wait the server asks for', async () => {
    const client = new FakeApiClient();
    client.changeOwnPasswordError = new ApiError({
      code: 'too_many_attempts',
      rawCode: 'too_many_attempts',
      message: 'Try again later.',
      status: 429,
      details: { retryAfterMs: 30_000 },
    });
    const session = initializeSession(client);
    await expect(session.changeOwnPassword('a', 'b')).resolves.toEqual({
      ok: false,
      kind: 'wait',
      message: 'Try again later.',
      retryAfterMs: 30_000,
    });
  });
});
