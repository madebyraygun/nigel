import { describe, it, expect, beforeEach, vi } from 'vitest';
import {
  ApiError,
  FetchApiClient,
  appLocked,
  appPasswordChangeRequired,
  appSignInRequired,
  appUnauthorized,
} from './client.js';

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });
}

function envelope(code: string, message: string, details?: unknown, status = 400): Response {
  return jsonResponse({ error: { code, message, ...(details ? { details } : {}) } }, status);
}

function clientFor(fetchImpl: typeof fetch): FetchApiClient {
  return new FetchApiClient({ fetchImpl });
}

/** A fetch that answers every POST with an empty object. */
function jsonPost() {
  return vi.fn().mockResolvedValue(jsonResponse({}));
}

describe('FetchApiClient', () => {
  beforeEach(() => {
    appLocked.set(false);
    appUnauthorized.set(false);
    appSignInRequired.set(false);
    appPasswordChangeRequired.set(false);
  });

  describe('signing in', () => {
    const user = {
      id: 1,
      email: 'owner@acme.example',
      displayName: 'Ada Acme',
      role: 'admin',
      totpEnabled: false,
      mustChangePassword: false,
    };

    it('posts a browser sign-in, with the code only when given', async () => {
      const fetchImpl = vi.fn().mockImplementation(async () => jsonResponse({ user }));
      const client = clientFor(fetchImpl);
      await client.login({ email: 'owner@acme.example', password: 'correct horse' });
      await client.login({ email: 'owner@acme.example', password: 'correct horse', code: '123456' });

      const [url, init] = fetchImpl.mock.calls[0];
      expect(url).toBe('/api/auth/login');
      expect(init.method).toBe('POST');
      expect(JSON.parse(init.body)).toEqual({
        email: 'owner@acme.example',
        password: 'correct horse',
        client: 'browser',
      });
      expect(JSON.parse(fetchImpl.mock.calls[1][1].body).code).toBe('123456');
    });

    it('a sign-in leaves both gates where they are: who-am-I decides them', async () => {
      appSignInRequired.set(true);
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(jsonResponse({ user: { ...user, mustChangePassword: true } }));
      await clientFor(fetchImpl).login({ email: 'owner@acme.example', password: 'x' });
      expect(appSignInRequired.get()).toBe(true);
      expect(appPasswordChangeRequired.get()).toBe(false);
    });

    it('tells a role refusal from any other 403', async () => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValueOnce(envelope('forbidden', 'No.', { reason: 'role', required: 'admin' }, 403))
        .mockResolvedValueOnce(envelope('forbidden', 'No.', { reason: 'origin_required' }, 403));
      const client = clientFor(fetchImpl);
      await expect(client.getStatus()).rejects.toMatchObject({ isRoleForbidden: true });
      await expect(client.getStatus()).rejects.toMatchObject({ isRoleForbidden: false });
    });

    it('a shared-mode 401 asks for sign-in, not for the token link', async () => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(envelope('unauthorized', 'Sign in.', { mode: 'shared' }, 401));
      await expect(clientFor(fetchImpl).getStatus()).rejects.toBeInstanceOf(ApiError);
      expect(appSignInRequired.get()).toBe(true);
      expect(appUnauthorized.get()).toBe(false);
    });

    it('a local-mode 401 is still the dead token session', async () => {
      const fetchImpl = vi.fn().mockResolvedValue(envelope('unauthorized', 'No session.', undefined, 401));
      await expect(clientFor(fetchImpl).getStatus()).rejects.toBeInstanceOf(ApiError);
      expect(appUnauthorized.get()).toBe(true);
      expect(appSignInRequired.get()).toBe(false);
    });

    it.each(['invalid_credentials', 'totp_required'])(
      'a %s answers the form and raises no signal',
      async (code) => {
        const fetchImpl = vi.fn().mockResolvedValue(envelope(code, 'No.', undefined, 401));
        await expect(
          clientFor(fetchImpl).login({ email: 'owner@acme.example', password: 'x' }),
        ).rejects.toMatchObject({ code });
        expect(appUnauthorized.get()).toBe(false);
        expect(appSignInRequired.get()).toBe(false);
      },
    );

    it('a password_change_required from any call raises its gate', async () => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(envelope('password_change_required', 'Change it.', undefined, 403));
      await expect(clientFor(fetchImpl).getAccounts()).rejects.toBeInstanceOf(ApiError);
      expect(appPasswordChangeRequired.get()).toBe(true);
    });

    it('a password change lowers it', async () => {
      appPasswordChangeRequired.set(true);
      const fetchImpl = vi.fn().mockResolvedValue(jsonResponse({ changed: true }));
      await clientFor(fetchImpl).changeOwnPassword({ currentPassword: 'a', newPassword: 'b' });
      const [url, init] = fetchImpl.mock.calls[0];
      expect(url).toBe('/api/account/password');
      expect(JSON.parse(init.body)).toEqual({ currentPassword: 'a', newPassword: 'b' });
      expect(appPasswordChangeRequired.get()).toBe(false);
    });

    it.each([
      [429, 'too_many_attempts'],
      [503, 'busy'],
    ])('reads how long a %i asks to wait', async (status, code) => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(envelope(code, 'Wait.', { retryAfterMs: 4000 }, status));
      const error = await clientFor(fetchImpl)
        .login({ email: 'owner@acme.example', password: 'x' })
        .catch((e: ApiError) => e);
      expect((error as ApiError).retryAfterMs).toBe(4000);
    });

    it('has no wait on other refusals', () => {
      const error = new ApiError({
        code: 'invalid_credentials',
        rawCode: 'invalid_credentials',
        message: 'No.',
        status: 401,
        details: { retryAfterMs: 4000 },
      });
      expect(error.retryAfterMs).toBeNull();
    });

    it('signs out and asks who is signed in on their own routes', async () => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValueOnce(jsonResponse({ loggedOut: true }))
        .mockResolvedValueOnce(jsonResponse({ mode: 'local', user: null, role: 'admin' }));
      const client = clientFor(fetchImpl);
      await client.logout();
      await expect(client.me()).resolves.toEqual({ mode: 'local', user: null, role: 'admin' });
      expect(fetchImpl.mock.calls.map(([url, init]) => [init.method, url])).toEqual([
        ['POST', '/api/auth/logout'],
        ['GET', '/api/auth/me'],
      ]);
    });
  });

  describe('requests', () => {
    it('calls /api by default and sends the session cookie', async () => {
      const fetchImpl = vi.fn().mockResolvedValue(jsonResponse({ ok: true, version: '1' }));
      await clientFor(fetchImpl).ping();

      const [url, init] = fetchImpl.mock.calls[0];
      expect(url).toBe('/api/ping');
      expect(init.credentials).toBe('same-origin');
      expect(init.method).toBe('GET');
    });

    it('honours a custom base url', async () => {
      const fetchImpl = vi.fn().mockResolvedValue(jsonResponse({ ok: true, version: '1' }));
      await new FetchApiClient({ fetchImpl, baseUrl: 'http://127.0.0.1:5731/api' }).ping();
      expect(fetchImpl.mock.calls[0][0]).toBe('http://127.0.0.1:5731/api/ping');
    });

    it('posts the password as a JSON body on unlock', async () => {
      const fetchImpl = vi.fn().mockResolvedValue(jsonResponse({ locked: false }));
      await clientFor(fetchImpl).unlock('hunter2');

      const [url, init] = fetchImpl.mock.calls[0];
      expect(url).toBe('/api/unlock');
      expect(init.method).toBe('POST');
      expect(JSON.parse(init.body)).toEqual({ password: 'hunter2' });
    });

    it('returns the parsed body', async () => {
      const status = {
        initialized: true,
        encrypted: false,
        locked: false,
        companyName: 'Bluepeak',
        version: '0.1.0',
        dataDir: '/home/x/Documents/nigel',
      };
      const result = await clientFor(
        vi.fn().mockResolvedValue(jsonResponse(status)),
      ).getStatus();
      expect(result).toEqual(status);
    });

    it('resolves undefined for an empty body', async () => {
      const fetchImpl = vi.fn().mockResolvedValue(new Response(null, { status: 204 }));
      await expect(clientFor(fetchImpl).ping()).resolves.toBeUndefined();
    });
  });

  describe('error normalization', () => {
    it('reads code, message and details out of the envelope', async () => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(envelope('not_found', 'no such account', { id: 4 }, 404));

      const error = await clientFor(fetchImpl).getStatus().catch((e) => e);

      expect(error).toBeInstanceOf(ApiError);
      expect(error.code).toBe('not_found');
      expect(error.status).toBe(404);
      expect(error.message).toBe('no such account');
      expect(error.details).toEqual({ id: 4 });
    });

    it('keeps an unrecognised code as unknown without losing the original', async () => {
      // A server newer than this client can name a code the client has never
      // heard of. That must not crash or be mistyped as one we do know — the
      // raw string stays reachable so a caller can still branch on it.
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(envelope('teapot_overheated', 'too hot', undefined, 418));

      const error = await clientFor(fetchImpl).getStatus().catch((e) => e);

      expect(error.code).toBe('unknown');
      expect(error.rawCode).toBe('teapot_overheated');
      expect(error.status).toBe(418);
    });

    it('derives a code from the status when the body is not an envelope', async () => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(new Response('<html>oops</html>', { status: 500 }));

      const error = await clientFor(fetchImpl).getStatus().catch((e) => e);

      expect(error.code).toBe('internal');
      expect(error.status).toBe(500);
    });

    it('reports a transport failure as status 0', async () => {
      const fetchImpl = vi.fn().mockRejectedValue(new TypeError('connection refused'));

      const error = await clientFor(fetchImpl).getStatus().catch((e) => e);

      expect(error).toBeInstanceOf(ApiError);
      expect(error.status).toBe(0);
      expect(error.message).toBe('Could not reach the nigel server.');
    });
  });

  describe('transport signals', () => {
    it('raises appLocked on a 423', async () => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(envelope('locked', 'database is locked', undefined, 423));

      await clientFor(fetchImpl).getStatus().catch(() => {});

      expect(appLocked.get()).toBe(true);
    });

    it('raises appUnauthorized on a session 401', async () => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(envelope('unauthorized', 'missing session', undefined, 401));

      await clientFor(fetchImpl).getStatus().catch(() => {});

      expect(appUnauthorized.get()).toBe(true);
    });

    it('leaves appUnauthorized alone for a wrong password', async () => {
      // invalid_password is also a 401. Treating it as a dead session would
      // throw the reauth banner in front of someone who just mistyped.
      const fetchImpl = vi.fn().mockResolvedValue(
        envelope(
          'invalid_password',
          'Wrong password.',
          { attemptsRemaining: 2, retryAfterMs: 1000 },
          401,
        ),
      );

      const error = await clientFor(fetchImpl).unlock('nope').catch((e) => e);

      expect(appUnauthorized.get()).toBe(false);
      expect(error.isUnauthorized).toBe(false);
      expect(error.invalidPasswordDetails()).toEqual({
        attemptsRemaining: 2,
        retryAfterMs: 1000,
      });
    });

    it('returns null details for a non-password error', async () => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(envelope('unauthorized', 'nope', undefined, 401));
      const error = await clientFor(fetchImpl).getStatus().catch((e) => e);
      expect(error.invalidPasswordDetails()).toBeNull();
    });

    it('clears appUnauthorized after a successful call', async () => {
      appUnauthorized.set(true);
      const fetchImpl = vi.fn().mockResolvedValue(jsonResponse({ ok: true, version: '1' }));

      await clientFor(fetchImpl).ping();

      expect(appUnauthorized.get()).toBe(false);
    });

    it('lets getStatus drive appLocked in both directions', async () => {
      appLocked.set(true);
      const unlocked = {
        initialized: true,
        encrypted: true,
        locked: false,
        companyName: null,
        version: '0.1.0',
        dataDir: '/tmp',
      };

      await clientFor(vi.fn().mockResolvedValue(jsonResponse(unlocked))).getStatus();
      expect(appLocked.get()).toBe(false);

      await clientFor(
        vi.fn().mockResolvedValue(jsonResponse({ ...unlocked, locked: true })),
      ).getStatus();
      expect(appLocked.get()).toBe(true);
    });
  });

  describe('categorize', () => {
    it('posts an empty body and reads both counts back', async () => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(jsonResponse({ categorized: 12, stillFlagged: 3 }));
      const result = await clientFor(fetchImpl).categorize();

      const [url, init] = fetchImpl.mock.calls[0];
      expect(url).toBe('/api/categorize');
      expect(init.method).toBe('POST');
      expect(init.body).toBeUndefined();
      expect(result).toEqual({ categorized: 12, stillFlagged: 3 });
    });
  });

  describe('reports', () => {
    const wrapped = (report: unknown, granularity = 'monthAndYear') =>
      jsonResponse({ granularity, report });

    it('asks for a year of profit and loss', async () => {
      const fetchImpl = vi.fn().mockResolvedValue(wrapped({ net: 1 }));
      await clientFor(fetchImpl).getPnl({ year: 2026 });
      expect(fetchImpl.mock.calls[0][0]).toBe('/api/reports/pnl?year=2026');
    });

    it('omits parameters that were not given', async () => {
      // The server rejects a parameter a route does not support rather than
      // ignoring it, so a stray empty `month=` would be a 400.
      const fetchImpl = vi.fn().mockResolvedValue(wrapped({ net: 1 }));
      await clientFor(fetchImpl).getPnl();
      expect(fetchImpl.mock.calls[0][0]).toBe('/api/reports/pnl');
    });

    it('carries a from/to pair through', async () => {
      const fetchImpl = vi.fn().mockResolvedValue(wrapped({ net: 1 }));
      await clientFor(fetchImpl).getPnl({ from: '2026-01-01', to: '2026-03-31' });
      expect(fetchImpl.mock.calls[0][0]).toBe(
        '/api/reports/pnl?from=2026-01-01&to=2026-03-31',
      );
    });

    it('unwraps the envelope rather than handing screens the wrapper', async () => {
      const report = {
        income: [],
        expenses: [],
        totalIncome: 0,
        totalExpenses: 0,
        net: 0,
      };
      const fetchImpl = vi.fn().mockResolvedValue(wrapped(report));
      const answer = await clientFor(fetchImpl).getPnl({ year: 2026 });
      expect(answer.report).toEqual(report);
      expect(answer.granularity).toBe('monthAndYear');
    });

    it('takes no parameters for balance', async () => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(
          wrapped({ accounts: [], total: 0, ytdNetIncome: 0 }, 'none'),
        );
      await clientFor(fetchImpl).getBalance();
      expect(fetchImpl.mock.calls[0][0]).toBe('/api/reports/balance');
    });

    it('asks for cash flow unfiltered by default', async () => {
      const fetchImpl = vi.fn().mockResolvedValue(wrapped({ months: [] }));
      await clientFor(fetchImpl).getCashflow();
      expect(fetchImpl.mock.calls[0][0]).toBe('/api/reports/cashflow');
    });

    it('can narrow cash flow to a year', async () => {
      const fetchImpl = vi.fn().mockResolvedValue(wrapped({ months: [] }));
      await clientFor(fetchImpl).getCashflow({ year: 2025 });
      expect(fetchImpl.mock.calls[0][0]).toBe('/api/reports/cashflow?year=2025');
    });

    it('reads the flagged list out of its envelope', async () => {
      const rows = [
        { id: 1, date: '2026-01-01', description: 'X', amount: -5, accountName: 'A' },
      ];
      const fetchImpl = vi.fn().mockResolvedValue(wrapped(rows, 'none'));
      const answer = await clientFor(fetchImpl).getFlagged();
      expect(fetchImpl.mock.calls[0][0]).toBe('/api/reports/flagged');
      expect(answer.report).toEqual(rows);
    });

    it('asks for a month of expenses', async () => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(wrapped({ categories: [], total: 0, topVendors: [] }));
      await clientFor(fetchImpl).getExpenses({ month: '2025-03' });
      expect(fetchImpl.mock.calls[0][0]).toBe('/api/reports/expenses?month=2025-03');
    });

    it('asks for a year of tax summary', async () => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(wrapped({ lineItems: [] }, 'yearOnly'));
      const answer = await clientFor(fetchImpl).getTax({ year: 2025 });
      expect(fetchImpl.mock.calls[0][0]).toBe('/api/reports/tax?year=2025');
      expect(answer.granularity).toBe('yearOnly');
    });

    it('asks for a year of the K-1 worksheet', async () => {
      const fetchImpl = vi.fn().mockResolvedValue(wrapped({ grossReceipts: 0 }, 'yearOnly'));
      await clientFor(fetchImpl).getK1({ year: 2025 });
      expect(fetchImpl.mock.calls[0][0]).toBe('/api/reports/k1?year=2025');
    });

    it('raises the lock signal when a report is refused', async () => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(
          envelope('locked', 'Database is locked.', undefined, 423),
        );
      await expect(clientFor(fetchImpl).getBalance()).rejects.toBeInstanceOf(
        ApiError,
      );
      expect(appLocked.get()).toBe(true);
    });
  });

  describe('export urls', () => {
    // No fetch here on purpose: these are addresses handed to a download link,
    // and the point of building them in the client is that a screen never has
    // to know the shape.
    const client = new FetchApiClient({ fetchImpl: vi.fn() });

    it('names the report and the format', () => {
      expect(client.exportUrl('pnl', 'pdf')).toBe('/api/exports/pnl?format=pdf');
      expect(client.exportUrl('pnl', 'text')).toBe('/api/exports/pnl?format=text');
    });

    it('carries the period', () => {
      expect(client.exportUrl('k1', 'pdf', { year: 2025 })).toBe(
        '/api/exports/k1?format=pdf&year=2025',
      );
      expect(client.exportUrl('expenses', 'text', { month: '2025-03' })).toBe(
        '/api/exports/expenses?format=text&month=2025-03',
      );
    });

    it('encodes an account name with a space in it', () => {
      expect(
        client.exportUrl('register', 'text', { year: 2025, account: 'BofA Checking' }),
      ).toBe('/api/exports/register?format=text&year=2025&account=BofA+Checking');
    });

    it('sends nothing but the format for a report that takes no period', () => {
      expect(client.exportUrl('balance', 'text')).toBe('/api/exports/balance?format=text');
      expect(client.exportUrl('flagged', 'pdf')).toBe('/api/exports/flagged?format=pdf');
    });

    it('follows a custom base url, as a remote client would need', () => {
      const remote = new FetchApiClient({
        fetchImpl: vi.fn(),
        baseUrl: 'http://127.0.0.1:5731/api',
      });
      expect(remote.exportUrl('pnl', 'pdf', { year: 2025 })).toBe(
        'http://127.0.0.1:5731/api/exports/pnl?format=pdf&year=2025',
      );
    });
  });

  describe('exportTarget', () => {
    it('answers an href target pointing at the same address exportUrl builds', () => {
      const client = new FetchApiClient({ fetchImpl: vi.fn() });
      const target = client.exportTarget('pnl', 'pdf', { year: 2026 });

      expect(target).toEqual({
        kind: 'href',
        href: client.exportUrl('pnl', 'pdf', { year: 2026 }),
      });
    });

    it('answers an href target for an invoice preview pdf', () => {
      const client = new FetchApiClient({ fetchImpl: vi.fn() });
      const target = client.invoicePreviewTarget(41);

      expect(target).toEqual({
        kind: 'href',
        href: client.invoicePreviewUrl(41, 'pdf'),
      });
    });
  });

  describe('imports', () => {
    it('uploads the file as multipart, letting the browser set the boundary', async () => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(jsonResponse({ uploadId: 'a1', filename: 'x.csv', size: 9 }));
      const file = new File(['date,desc,amount'], 'april.csv');

      const answer = await clientFor(fetchImpl).uploadImport(file);

      const [url, init] = fetchImpl.mock.calls[0];
      expect(url).toBe('/api/imports/upload');
      expect(init.method).toBe('POST');
      expect(init.body).toBeInstanceOf(FormData);
      // jsdom's FormData re-wraps the blob, so identity is not preserved;
      // what matters is that the name the server records survives.
      const sent = (init.body as FormData).get('file') as File;
      expect(sent.name).toBe('april.csv');
      // Naming the content type here would omit the multipart boundary, which
      // only the browser can generate, and the server could not parse the body.
      expect(init.headers).toBeUndefined();
      expect(answer.uploadId).toBe('a1');
    });

    it('still sends the JSON content type for every other call', async () => {
      const fetchImpl = jsonPost();
      await clientFor(fetchImpl).previewImport({ uploadId: 'a1', account: 'Checking' });

      const [url, init] = fetchImpl.mock.calls[0];
      expect(url).toBe('/api/imports/preview');
      expect(init.headers).toEqual({ 'Content-Type': 'application/json' });
      expect(JSON.parse(init.body)).toEqual({ uploadId: 'a1', account: 'Checking' });
    });

    it('posts the confirm body including a profile to save', async () => {
      const fetchImpl = jsonPost();
      await clientFor(fetchImpl).confirmImport({
        uploadId: 'a1',
        account: 'Checking',
        mapping: { dateCol: 0, descCol: 1, amountCol: 2, dateFormat: '%m/%d/%Y' },
        saveProfile: 'chase',
      });

      expect(fetchImpl.mock.calls[0][0]).toBe('/api/imports/confirm');
      expect(JSON.parse(fetchImpl.mock.calls[0][1].body).saveProfile).toBe('chase');
    });

    it('reads the format and profile lists', async () => {
      const formats = [{ key: 'bofa_checking', name: 'BofA', accountTypes: ['checking'] }];
      const fetchImpl = vi.fn().mockResolvedValue(jsonResponse(formats));
      expect(await clientFor(fetchImpl).getImportFormats()).toEqual(formats);
      expect(fetchImpl.mock.calls[0][0]).toBe('/api/imports/formats');

      const profiles = vi.fn().mockResolvedValue(jsonResponse([]));
      await clientFor(profiles).getCsvProfiles();
      expect(profiles.mock.calls[0][0]).toBe('/api/csv-profiles');
    });

    it('normalizes a 413 to payload_too_large', async () => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(envelope('payload_too_large', 'Too big.', undefined, 413));

      const error = await clientFor(fetchImpl)
        .uploadImport(new File([''], 'x.csv'))
        .catch((e: unknown) => e as ApiError);

      expect(error).toBeInstanceOf(ApiError);
      expect((error as ApiError).code).toBe('payload_too_large');
      expect((error as ApiError).status).toBe(413);
    });

    it('recognizes an expired upload among other 404s', async () => {
      const expired = new ApiError({
        code: 'not_found',
        rawCode: 'not_found',
        message: 'gone',
        status: 404,
        details: { reason: 'upload_not_found' },
      });
      expect(expired.isUploadExpired).toBe(true);

      const missingAccount = new ApiError({
        code: 'not_found',
        rawCode: 'not_found',
        message: 'no account',
        status: 404,
      });
      expect(missingAccount.isUploadExpired).toBe(false);

      const otherStatus = new ApiError({
        code: 'bad_request',
        rawCode: 'bad_request',
        message: 'no',
        status: 400,
        details: { reason: 'upload_not_found' },
      });
      expect(otherStatus.isUploadExpired).toBe(false);
    });
  });

  describe('reconcile and undo', () => {
    it('posts the three fields the route names', async () => {
      const fetchImpl = vi.fn().mockResolvedValue(
        jsonResponse({
          isReconciled: true,
          statementBalance: 4928.01,
          calculatedBalance: 4928.01,
          discrepancy: 0,
        }),
      );

      const result = await clientFor(fetchImpl).reconcile({
        account: 'BofA Checking',
        month: '2025-02',
        statementBalance: 4928.01,
      });

      const [url, init] = fetchImpl.mock.calls[0];
      expect(url).toBe('/api/reconcile');
      expect(init.method).toBe('POST');
      expect(JSON.parse(init.body)).toEqual({
        account: 'BofA Checking',
        month: '2025-02',
        statementBalance: 4928.01,
      });
      expect(result.isReconciled).toBe(true);
    });

    it('asks for the whole history, or one account by name', async () => {
      // A fresh Response per call: a body can only be read once.
      const fetchImpl = vi.fn().mockImplementation(async () => jsonResponse([]));
      const client = clientFor(fetchImpl);

      await client.getReconciliations();
      expect(fetchImpl.mock.calls[0][0]).toBe('/api/reconciliations');

      await client.getReconciliations({ account: 'BofA Checking' });
      expect(fetchImpl.mock.calls[1][0]).toBe(
        '/api/reconciliations?account=BofA+Checking',
      );
    });

    it('carries the 409 reason through for an empty month', async () => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(
          envelope(
            'conflict',
            'No transactions for BofA Checking in 2025-07',
            { reason: 'no_transactions', account: 'BofA Checking', month: '2025-07' },
            409,
          ),
        );

      const error = await clientFor(fetchImpl)
        .reconcile({ account: 'BofA Checking', month: '2025-07', statementBalance: 1 })
        .catch((thrown: unknown) => thrown);

      expect(error).toBeInstanceOf(ApiError);
      expect((error as ApiError).status).toBe(409);
      expect((error as ApiError).details).toMatchObject({ reason: 'no_transactions' });
    });

    it('lists imports and deletes one by id', async () => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValueOnce(jsonResponse([]))
        .mockResolvedValueOnce(jsonResponse({ id: 3, deletedTransactions: 42 }));
      const client = clientFor(fetchImpl);

      await client.getImports();
      expect(fetchImpl.mock.calls[0][0]).toBe('/api/imports');
      expect(fetchImpl.mock.calls[0][1].method).toBe('GET');

      const undone = await client.deleteImport(3);
      expect(fetchImpl.mock.calls[1][0]).toBe('/api/imports/3');
      expect(fetchImpl.mock.calls[1][1].method).toBe('DELETE');
      expect(undone).toEqual({ id: 3, deletedTransactions: 42 });
    });
  });
  describe('invoicing', () => {
    it('reaches each client route with the method it belongs to', async () => {
      const fetchImpl = vi.fn().mockImplementation(async () => jsonResponse({}));
      const client = clientFor(fetchImpl);

      await client.getClients();
      await client.getClient(3);
      await client.createClient({ name: 'Acme Co' });
      await client.updateClient(3, { email: null });
      await client.deleteClient(3);

      expect(
        fetchImpl.mock.calls.map(([url, init]) => `${init.method} ${url}`),
      ).toEqual([
        'GET /api/clients',
        'GET /api/clients/3',
        'POST /api/clients',
        'PATCH /api/clients/3',
        'DELETE /api/clients/3',
      ]);
      // An explicit null has to survive as a null: it is what clears a column.
      expect(JSON.parse(fetchImpl.mock.calls[3][1].body)).toEqual({ email: null });
    });

    it('omits an absent invoice filter rather than sending it empty', async () => {
      const fetchImpl = vi.fn().mockImplementation(async () => jsonResponse([]));
      const client = clientFor(fetchImpl);

      await client.getInvoices();
      await client.getInvoices({ status: 'open' });
      await client.getInvoices({ status: 'open', clientId: 3 });

      expect(fetchImpl.mock.calls.map(([url]) => url)).toEqual([
        '/api/invoices',
        '/api/invoices?status=open',
        '/api/invoices?status=open&clientId=3',
      ]);
    });

    it('addresses an invoice by number, and aging by as-of date', async () => {
      const fetchImpl = vi.fn().mockImplementation(async () => jsonResponse({}));
      const client = clientFor(fetchImpl);

      await client.getInvoice(1248);
      await client.getAging();
      await client.getAging({ asOf: '2026-03-15' });
      await client.getNextInvoiceNumber();

      expect(fetchImpl.mock.calls.map(([url]) => url)).toEqual([
        '/api/invoices/1248',
        '/api/invoices/aging',
        '/api/invoices/aging?asOf=2026-03-15',
        '/api/invoices/next-number',
      ]);
    });

    it('posts every invoice write to its own route', async () => {
      const fetchImpl = vi.fn().mockImplementation(async () => jsonResponse({}));
      const client = clientFor(fetchImpl);

      await client.createInvoice({
        clientId: 1,
        issueDate: '2026-03-01',
        items: [{ description: 'Consulting', quantity: 1, unitAmount: 100 }],
      });
      await client.updateInvoice(1248, { dueDate: null });
      await client.voidInvoice(1248);
      await client.payInvoice(1248, { date: '2026-03-02' });
      await client.setInvoiceReminders(1248, false);
      await client.syncInvoices();

      expect(
        fetchImpl.mock.calls.map(([url, init]) => `${init.method} ${url}`),
      ).toEqual([
        'POST /api/invoices',
        'PATCH /api/invoices/1248',
        'POST /api/invoices/1248/void',
        'POST /api/invoices/1248/pay',
        'PUT /api/invoices/1248/reminders',
        'POST /api/invoices/sync',
      ]);
      expect(JSON.parse(fetchImpl.mock.calls[4][1].body)).toEqual({ enabled: false });
    });

    it('always sends the confirmation flag on a send', async () => {
      // The flag is the wire contract, not a parameter: `sendInvoice` takes no
      // argument for it, so an unconfirmed send is unrepresentable here.
      const fetchImpl = vi.fn().mockResolvedValue(jsonResponse({}));
      await clientFor(fetchImpl).sendInvoice(1251);

      const [url, init] = fetchImpl.mock.calls[0];
      expect(url).toBe('/api/invoices/1251/send');
      expect(init.method).toBe('POST');
      expect(JSON.parse(init.body)).toEqual({ confirm: true });
    });

    it('carries the greeting on a send only when one is given, an empty one included', async () => {
      const fetchImpl = vi.fn().mockImplementation(async () => jsonResponse({}));
      const client = clientFor(fetchImpl);
      await client.sendInvoice(1251, { greeting: 'Thanks, Acme.' });
      await client.sendInvoice(1251, { greeting: '' });
      await client.sendInvoice(1251, {});

      expect(fetchImpl.mock.calls.map(([, init]) => JSON.parse(init.body))).toEqual([
        { confirm: true, greeting: 'Thanks, Acme.' },
        { confirm: true, greeting: '' },
        { confirm: true },
      ]);
    });

    it('asks for the invoice email preview with the draft greeting', async () => {
      const preview = {
        emails: [
          {
            role: 'client',
            to: 'Acme <ap@acme.test>',
            subject: 'Invoice #1251',
            body: 'Thanks.',
            attachments: ['Invoice-1251.pdf'],
          },
        ],
        linkPlaceholders: ['[pay link created when sent]'],
      };
      const fetchImpl = vi.fn().mockImplementation(async () => jsonResponse(preview));
      const client = clientFor(fetchImpl);

      expect(await client.invoiceEmailPreview(1251, { greeting: '' })).toEqual(preview);
      await client.invoiceEmailPreview(1251);

      const [url, init] = fetchImpl.mock.calls[0];
      expect(url).toBe('/api/invoices/1251/email-preview');
      expect(init.method).toBe('POST');
      expect(JSON.parse(init.body)).toEqual({ greeting: '' });
      expect(JSON.parse(fetchImpl.mock.calls[1][1].body)).toEqual({});
    });

    it('builds both preview addresses without fetching them', () => {
      const client = clientFor(vi.fn());
      expect(client.invoicePreviewUrl(1248, 'html')).toBe('/api/invoices/1248/preview');
      expect(client.invoicePreviewUrl(1248, 'pdf')).toBe('/api/invoices/1248/preview.pdf');
    });

    it('fetches the rendered invoice page as text', async () => {
      const fetchImpl = vi.fn().mockResolvedValue(
        new Response('<h1>Invoice #1248</h1>', {
          status: 200,
          headers: { 'Content-Type': 'text/html' },
        }),
      );

      const html = await clientFor(fetchImpl).invoicePreviewHtml(1248);

      expect(html).toBe('<h1>Invoice #1248</h1>');
      // The same address `invoicePreviewUrl` spells — one literal, one seam.
      expect(fetchImpl.mock.calls[0][0]).toBe('/api/invoices/1248/preview');
    });

    it('raises the server’s sentence when the page cannot be rendered', async () => {
      // A broken custom template. The dialog has to be able to print this;
      // framing the envelope would render JSON in a box.
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(
          envelope('bad_request', 'Invoice template /books/templates/invoice.html is empty.'),
        );

      await expect(clientFor(fetchImpl).invoicePreviewHtml(1248)).rejects.toMatchObject({
        message: 'Invoice template /books/templates/invoice.html is empty.',
      });
    });

    it('normalizes a 502 to upstream_failed and keeps the step details', async () => {
      // Without `upstream_failed` in API_ERROR_CODES the client would flatten a
      // gateway failure to `unknown`, and the send dialog could not tell an R2
      // outage from a database write that failed.
      const fetchImpl = vi.fn().mockResolvedValue(
        envelope(
          'upstream_failed',
          'r2 403: SignatureDoesNotMatch',
          {
            reason: 'send_failed',
            step: 'publish',
            service: 'r2',
            completed: ['config', 'load', 'precheck', 'payment_link', 'render'],
            emailSent: false,
            invoiceStatus: 'draft',
          },
          502,
        ),
      );

      const error = (await clientFor(fetchImpl)
        .sendInvoice(1251)
        .catch((thrown: unknown) => thrown)) as ApiError;

      expect(error.code).toBe('upstream_failed');
      expect(error.status).toBe(502);
      expect(error.details).toMatchObject({ step: 'publish', service: 'r2' });
    });

    it('keeps greeting_invalid and its details on a refused greeting', async () => {
      const fetchImpl = vi.fn().mockResolvedValue(
        envelope('greeting_invalid', 'The greeting names ${nickname}, which is not a placeholder.', {
          placeholder: 'nickname',
        }),
      );

      const error = (await clientFor(fetchImpl)
        .invoiceEmailPreview(1251, { greeting: 'Hi ${nickname}' })
        .catch((thrown: unknown) => thrown)) as ApiError;

      expect(error.code).toBe('greeting_invalid');
      expect(error.status).toBe(400);
      expect(error.details).toEqual({ placeholder: 'nickname' });
    });

    it('falls back to upstream_failed for a 502 with no envelope', async () => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(new Response('nope', { status: 502, statusText: 'Bad Gateway' }));

      const error = (await clientFor(fetchImpl)
        .syncInvoices()
        .catch((thrown: unknown) => thrown)) as ApiError;

      expect(error.code).toBe('upstream_failed');
    });
  });

  describe('documents', () => {
    it('createDocument posts FormData with clientId kind title and file', async () => {
      const fetchImpl = vi.fn().mockResolvedValue(jsonResponse({}, 201));
      const file = new File(['%PDF-1.7'], 'proposal.pdf', { type: 'application/pdf' });

      await clientFor(fetchImpl).createDocument({
        clientId: 3,
        kind: 'Proposal',
        title: 'Website rebuild',
        file,
      });

      const [url, init] = fetchImpl.mock.calls[0];
      expect(url).toBe('/api/documents');
      expect(init.method).toBe('POST');
      expect(init.body).toBeInstanceOf(FormData);
      const form = init.body as FormData;
      expect(form.get('clientId')).toBe('3');
      expect(form.get('kind')).toBe('Proposal');
      expect(form.get('title')).toBe('Website rebuild');
      expect((form.get('file') as File).name).toBe('proposal.pdf');
      expect(init.headers).toBeUndefined();
    });

    it('reviseDocument posts the file alone as multipart', async () => {
      const fetchImpl = vi.fn().mockResolvedValue(jsonResponse({}));
      const file = new File(['%PDF-1.7'], 'proposal-v2.pdf', { type: 'application/pdf' });

      await clientFor(fetchImpl).reviseDocument(7, file);

      const [url, init] = fetchImpl.mock.calls[0];
      expect(url).toBe('/api/documents/7/revise');
      expect(init.method).toBe('POST');
      const form = init.body as FormData;
      expect((form.get('file') as File).name).toBe('proposal-v2.pdf');
      expect([...form.keys()]).toEqual(['file']);
      expect(init.headers).toBeUndefined();
    });

    it('sendDocument carries the greeting beside the recipients when one is given', async () => {
      const fetchImpl = vi.fn().mockImplementation(async () => jsonResponse({}));
      const signer = { name: 'Pat Example', email: 'pat@cedar.test' };
      await clientFor(fetchImpl).sendDocument(7, { signer, collaborators: [], greeting: '' });

      expect(JSON.parse(fetchImpl.mock.calls[0][1].body)).toEqual({
        confirm: true,
        signer,
        collaborators: [],
        greeting: '',
      });
    });

    it('asks for the document email preview with the recipients and the greeting', async () => {
      const fetchImpl = vi.fn().mockImplementation(async () =>
        jsonResponse({ emails: [], linkPlaceholders: [] }),
      );
      const client = clientFor(fetchImpl);
      const signer = { name: 'Pat Example', email: 'pat@cedar.test' };
      await client.documentEmailPreview(7, {
        signer,
        collaborators: [{ name: 'Sam Example', email: 'sam@cedar.test' }],
        greeting: 'Here it is.',
      });
      await client.documentEmailPreview(7, { collaborators: [] });

      const [url, init] = fetchImpl.mock.calls[0];
      expect(url).toBe('/api/documents/7/email-preview');
      expect(init.method).toBe('POST');
      expect(JSON.parse(init.body)).toEqual({
        signer,
        collaborators: [{ name: 'Sam Example', email: 'sam@cedar.test' }],
        greeting: 'Here it is.',
      });
      expect(JSON.parse(fetchImpl.mock.calls[1][1].body)).toEqual({ collaborators: [] });
    });

    it('sendDocument always carries confirm true', async () => {
      const fetchImpl = vi.fn().mockResolvedValue(jsonResponse({}));
      await clientFor(fetchImpl).sendDocument(7, {
        signer: { name: 'Pat Example', email: 'pat@example.com' },
        collaborators: [{ name: 'Sam Example', email: 'sam@example.com' }],
      });

      const [url, init] = fetchImpl.mock.calls[0];
      expect(url).toBe('/api/documents/7/send');
      expect(init.method).toBe('POST');
      expect(JSON.parse(init.body)).toEqual({
        confirm: true,
        signer: { name: 'Pat Example', email: 'pat@example.com' },
        collaborators: [{ name: 'Sam Example', email: 'sam@example.com' }],
      });
    });

    it('getDocuments omits absent filters', async () => {
      const fetchImpl = vi.fn().mockImplementation(async () => jsonResponse([]));
      const client = clientFor(fetchImpl);

      await client.getDocuments();
      await client.getDocuments({ status: 'sent' });
      await client.getDocuments({ clientId: 3, kind: 'Proposal' });

      expect(fetchImpl.mock.calls.map(([url]) => url)).toEqual([
        '/api/documents',
        '/api/documents?status=sent',
        '/api/documents?clientId=3&kind=Proposal',
      ]);
    });

    it('reaches each document route with the method it belongs to', async () => {
      const fetchImpl = vi.fn().mockImplementation(async () => jsonResponse({}));
      const client = clientFor(fetchImpl);

      await client.getDocument(7);
      await client.getDocumentKinds();
      await client.getDocumentKinds(true);
      await client.reactivateDocumentKind(4);
      await client.updateDocument(7, { title: 'Website rebuild, phase two' });
      await client.acceptDocument(7, { name: 'Pat Example', date: '2026-10-01' });
      await client.requestDocumentChanges(7, { name: 'Pat Example', note: 'Split phase two.' });
      await client.declineDocument(7, {});
      await client.countersignDocument(7, { name: 'Sam Example' });
      await client.withdrawDocument(7);
      await client.syncDocuments();

      expect(
        fetchImpl.mock.calls.map(([url, init]) => `${init.method} ${url}`),
      ).toEqual([
        'GET /api/documents/7',
        'GET /api/document-kinds',
        'GET /api/document-kinds?includeInactive=true',
        'POST /api/document-kinds/4/reactivate',
        'PATCH /api/documents/7',
        'POST /api/documents/7/accept',
        'POST /api/documents/7/request-changes',
        'POST /api/documents/7/decline',
        'POST /api/documents/7/countersign',
        'POST /api/documents/7/withdraw',
        'POST /api/documents/sync',
      ]);
      expect(JSON.parse(fetchImpl.mock.calls[9][1].body)).toEqual({});
    });

    it('builds both document preview addresses and fetches the page as text', async () => {
      const fetchImpl = vi.fn().mockResolvedValue(
        new Response('<h1>Website rebuild</h1>', {
          status: 200,
          headers: { 'Content-Type': 'text/html' },
        }),
      );
      const client = clientFor(fetchImpl);

      expect(client.documentPreviewUrl(7, 'html')).toBe('/api/documents/7/preview');
      expect(client.documentPreviewUrl(7, 'pdf')).toBe('/api/documents/7/preview.pdf');
      expect(client.documentPreviewTarget(7)).toEqual({
        kind: 'href',
        href: '/api/documents/7/preview.pdf',
      });
      expect(client.documentSigningRecordTarget(7)).toEqual({
        kind: 'href',
        href: '/api/documents/7/signing-record.pdf',
      });
      expect(await client.documentPreviewHtml(7)).toBe('<h1>Website rebuild</h1>');
      expect(fetchImpl.mock.calls[0][0]).toBe('/api/documents/7/preview');
    });

    it('downloads the executed copy through a blob link', async () => {
      const fetchImpl = vi.fn().mockResolvedValue(
        new Response('%PDF-1.7', {
          status: 200,
          headers: {
            'Content-Type': 'application/pdf',
            'Content-Disposition': 'attachment; filename="proposal-v2-executed.pdf"',
          },
        }),
      );
      const blobUrls = URL as unknown as Record<string, unknown>;
      blobUrls.createObjectURL = vi.fn().mockReturnValue('blob:executed');
      blobUrls.revokeObjectURL = vi.fn();
      const clicked: HTMLAnchorElement[] = [];
      const click = vi
        .spyOn(HTMLAnchorElement.prototype, 'click')
        .mockImplementation(function (this: HTMLAnchorElement) {
          clicked.push(this);
        });

      const target = clientFor(fetchImpl).documentExecutedCopyTarget(7);
      expect(target.kind).toBe('action');
      if (target.kind !== 'action') return;
      await target.run();

      expect(fetchImpl.mock.calls[0][0]).toBe('/api/documents/7/executed.pdf');
      expect(clicked).toHaveLength(1);
      expect(clicked[0].href).toBe('blob:executed');
      expect(clicked[0].download).toBe('proposal-v2-executed.pdf');
      expect(clicked[0].isConnected).toBe(false);
      await new Promise((resolve) => setTimeout(resolve, 0));
      expect(blobUrls.revokeObjectURL).toHaveBeenCalledWith('blob:executed');
      click.mockRestore();
      delete blobUrls.createObjectURL;
      delete blobUrls.revokeObjectURL;
    });

    it('raises the server’s refusal instead of saving it as the executed copy', async () => {
      const fetchImpl = vi
        .fn()
        .mockResolvedValue(
          envelope(
            'executed_copy_unavailable',
            'The signed PDF is encrypted, so no executed copy can be made.',
            undefined,
            409,
          ),
        );
      const click = vi.spyOn(HTMLAnchorElement.prototype, 'click');

      const target = clientFor(fetchImpl).documentExecutedCopyTarget(7);
      if (target.kind !== 'action') throw new Error('expected an action');
      const error = await target.run().catch((e) => e);

      expect(error).toBeInstanceOf(ApiError);
      expect(error.status).toBe(409);
      expect(error.rawCode).toBe('executed_copy_unavailable');
      expect(error.message).toBe('The signed PDF is encrypted, so no executed copy can be made.');
      expect(click).not.toHaveBeenCalled();
      click.mockRestore();
    });
  });
});

describe('importSource', () => {
  it('answers browser, because a browser has no path to hand over', () => {
    const client = new FetchApiClient({ fetchImpl: vi.fn() });
    expect(client.importSource()).toEqual({ kind: 'browser' });
  });
});
