import { describe, it, expect, vi, beforeEach } from 'vitest';
import { ApiError, appPasswordChangeRequired, appSignInRequired } from '../api/index.js';
import { initializeSession } from './session.js';
import { ACME_ADMIN, FakeApiClient, sharedMe } from '../__mocks__/fake-api-client.js';

describe('session', () => {
  beforeEach(() => {
    appSignInRequired.set(false);
    appPasswordChangeRequired.set(false);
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
  });

  it('starts over once signed out', async () => {
    const reload = vi.fn();
    const session = initializeSession(new FakeApiClient(), { reload });
    await expect(session.signOut()).resolves.toEqual({ ok: true });
    expect(reload).toHaveBeenCalledOnce();
    expect(session.principal.get()).toBeNull();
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
      message: 'Use at least 12 characters.',
    });
  });
});
