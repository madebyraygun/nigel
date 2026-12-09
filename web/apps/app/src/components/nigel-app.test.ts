import { describe, it, expect, afterEach, beforeEach, vi } from 'vitest';
import './nigel-app.js';
import type { NigelApp } from './nigel-app.js';
import {
  appLocked,
  appPasswordChangeRequired,
  appSignInRequired,
  appUnauthorized,
  ApiError,
  FetchApiClient,
} from '../api/index.js';
import { BUSY_MESSAGE } from '../state/session.js';
import { ACCOUNT_UNREADABLE } from '../screens/sign-in.js';
import { resetAppStore } from '../state/app-store.js';
import { setUnsavedChanges, unsavedChanges } from '../state/unsaved.js';
import { consumeMenuIntent, requestMenuIntent, resetMenuIntent } from '../state/menu-intent.js';
import type { ApiClient, MenuCommand } from '../api/index.js';
import { readSidebarCollapsed } from '../shell-preferences.js';
import {
  ACME_ADMIN,
  FakeApiClient,
  LOCKED_STATUS,
  UNINITIALIZED_STATUS,
  sharedMe,
} from '../__mocks__/fake-api-client.js';

/**
 * The whole app driven by FakeApiClient — which is itself the point: if the
 * root container can run on an ApiClient that never opens a socket, the seam
 * really is swappable for Tauri or a remote server.
 */
async function mount(client: ApiClient = new FakeApiClient()): Promise<NigelApp> {
  const el = document.createElement('nigel-app');
  el.client = client;
  document.body.appendChild(el);
  await el.updateComplete;
  // One more turn for the status promise to settle and re-render.
  await new Promise((r) => setTimeout(r, 0));
  await el.updateComplete;
  return el;
}

const shell = (el: NigelApp) => el.shadowRoot?.querySelector('wc-app-shell');
const sidebar = (el: NigelApp) => el.shadowRoot?.querySelector('wc-nav-sidebar');

/** jsdom's matchMedia answers false to everything, which is a wide viewport. */
function matchMediaReturning(matches: boolean): void {
  window.matchMedia = ((query: string) => ({
    matches,
    media: query,
    addEventListener: () => {},
    removeEventListener: () => {},
  })) as unknown as typeof window.matchMedia;
}

const phoneScreen = () => matchMediaReturning(true);
const widescreen = () => matchMediaReturning(false);

describe('nigel-app', () => {
  beforeEach(() => {
    resetAppStore();
    appLocked.set(false);
    appUnauthorized.set(false);
    appSignInRequired.set(false);
    appPasswordChangeRequired.set(false);
    window.location.hash = '';
  });

  afterEach(() => {
    document.body.innerHTML = '';
  });

  it('shows a spinner until status arrives', async () => {
    const el = document.createElement('nigel-app');
    el.client = new FakeApiClient();
    document.body.appendChild(el);
    await el.updateComplete;

    expect(el.shadowRoot?.querySelector('wc-spinner')).toBeTruthy();
    expect(shell(el)).toBeNull();
  });

  it('renders the shell and sidebar once status arrives', async () => {
    const el = await mount();
    expect(shell(el)).toBeTruthy();
    expect(sidebar(el)).toBeTruthy();
  });

  it('seeds the hash so a reload lands on the same screen', async () => {
    await mount();
    expect(window.location.hash).toBe('#/dashboard');
  });

  it('renders the screen named by the hash', async () => {
    window.location.hash = '#/register';
    const el = await mount();
    expect(shell(el)?.getAttribute('screen-title')).toBe('Register');
  });

  it('draws no shell heading over a screen that has its own', async () => {
    window.location.hash = '#/settings';
    const el = await mount();
    expect(shell(el)?.getAttribute('screen-title')).toBe('');
    expect(shell(el)?.trail.map((item) => item.label)).toEqual(['Settings']);
    expect(document.title).toBe('Settings · Test Consultancy');
  });

  it('keeps the register heading for assistive technology only', async () => {
    window.location.hash = '#/register';
    const el = await mount();
    expect(shell(el)?.hasAttribute('title-hidden')).toBe(true);

    window.location.hash = '#/reports';
    window.dispatchEvent(new HashChangeEvent('hashchange'));
    await el.updateComplete;
    expect(shell(el)?.hasAttribute('title-hidden')).toBe(false);
  });

  it('swaps screens on hashchange', async () => {
    const el = await mount();
    expect(shell(el)?.getAttribute('screen-title')).toBe('Dashboard');

    window.location.hash = '#/reports';
    window.dispatchEvent(new HashChangeEvent('hashchange'));
    await el.updateComplete;

    expect(shell(el)?.getAttribute('screen-title')).toBe('Reports');
  });

  it('navigates by writing the hash, so back works', async () => {
    // The hash is the single writer of route state; a nav click only sets it.
    const el = await mount();
    sidebar(el)?.dispatchEvent(
      new CustomEvent('nc-navigate', {
        detail: { id: 'review' },
        bubbles: true,
        composed: true,
      }),
    );
    expect(window.location.hash).toBe('#/review');
  });

  it('falls back to the dashboard for an unknown hash', async () => {
    window.location.hash = '#/nonsense';
    const el = await mount();
    expect(shell(el)?.getAttribute('screen-title')).toBe('Dashboard');
  });

  it('titles the document with the screen and company', async () => {
    const el = await mount();
    expect(document.title).toBe('Dashboard · Test Consultancy');
    expect(el).toBeTruthy();
  });

  it('draws no shell heading over a screen that draws its own', async () => {
    window.location.hash = '#/invoices';
    const el = await mount();
    expect(shell(el)?.getAttribute('screen-title')).toBe('');
  });

  it('titles an open invoice innermost first', async () => {
    window.location.hash = '#/invoices/1254';
    await mount();
    expect(document.title).toBe('#1254 · Invoices · Test Consultancy');
  });

  describe('the top bar', () => {
    it('puts the book and the screen in the breadcrumb', async () => {
      window.location.hash = '#/register';
      const el = await mount();
      expect(shell(el)?.bookName).toBe('Test Consultancy');
      expect(shell(el)?.bookKey).toBe('/tmp/nigel');
      expect(shell(el)?.trail).toEqual([{ label: 'Register' }]);
    });

    it('adds the invoice level on an open invoice', async () => {
      window.location.hash = '#/invoices/1254';
      const el = await mount();
      expect(shell(el)?.trail).toEqual([
        { label: 'Invoices', id: 'invoices' },
        { label: '#1254' },
      ]);
    });

    it('goes back to the invoice list from the breadcrumb', async () => {
      window.location.hash = '#/invoices/1254';
      const el = await mount();
      const crumb = shell(el)?.shadowRoot?.querySelector('wc-breadcrumb');
      crumb?.shadowRoot?.querySelector<HTMLButtonElement>('[data-level="invoices"]')?.click();
      expect(window.location.hash).toBe('#/invoices');
    });

    it('lets the palette request out of the app for the palette to answer', async () => {
      const el = await mount();
      const scopes: string[] = [];
      const listen = (event: Event) =>
        scopes.push((event as CustomEvent<{ scope: string }>).detail.scope);
      document.addEventListener('nc-palette-open', listen);
      const crumb = shell(el)?.shadowRoot?.querySelector('wc-breadcrumb');
      crumb?.shadowRoot?.querySelector<HTMLButtonElement>('.book')?.click();
      const pill = shell(el)?.shadowRoot?.querySelector('wc-search-pill');
      pill?.shadowRoot?.querySelector<HTMLButtonElement>('button')?.click();
      document.removeEventListener('nc-palette-open', listen);
      expect(scopes).toEqual(['books', 'all']);
    });

    it('changes the scroll key with the screen, so main goes back to the top', async () => {
      const el = await mount();
      const before = shell(el)?.scrollKey;
      window.location.hash = '#/reports';
      window.dispatchEvent(new HashChangeEvent('hashchange'));
      await el.updateComplete;
      expect(shell(el)?.scrollKey).not.toBe(before);
    });

    it('reloads the screen, the status and the count on refresh', async () => {
      const client = new FakeApiClient();
      const el = await mount(client);
      const screenBefore = shell(el)?.querySelector('nigel-dashboard-screen');
      const statusCalls = client.calls.filter((c) => c === 'getStatus').length;
      const queueCalls = client.calls.filter((c) => c === 'getReviewQueue').length;

      shell(el)?.dispatchEvent(new CustomEvent('nc-refresh', { bubbles: true, composed: true }));
      await el.updateComplete;
      await new Promise((r) => setTimeout(r, 0));

      expect(client.calls.filter((c) => c === 'getStatus').length).toBe(statusCalls + 1);
      expect(client.calls.filter((c) => c === 'getReviewQueue').length).toBe(queueCalls + 1);
      const screenAfter = shell(el)?.querySelector('nigel-dashboard-screen');
      expect(screenAfter).not.toBe(screenBefore);
    });
  });

  describe('unsaved changes', () => {
    const DRAFT = { heading: 'Discard unsaved letterhead changes?', message: 'Not saved.' };

    afterEach(() => {
      setUnsavedChanges(null);
      vi.restoreAllMocks();
    });

    async function onSettingsWithDraft(): Promise<NigelApp> {
      window.location.hash = '#/settings';
      const el = await mount();
      setUnsavedChanges(DRAFT);
      return el;
    }

    async function go(el: NigelApp, hash: string): Promise<void> {
      window.location.hash = hash;
      window.dispatchEvent(new HashChangeEvent('hashchange'));
      await new Promise((r) => setTimeout(r, 0));
      await el.updateComplete;
    }

    it('asks before leaving, and stays when told to keep editing', async () => {
      const ui = await import('@nigel/ui');
      const confirm = vi.spyOn(ui, 'confirmDialog').mockResolvedValue(false);
      const el = await onSettingsWithDraft();

      await go(el, '#/register');

      expect(confirm).toHaveBeenCalledWith(
        expect.objectContaining({ heading: 'Discard unsaved letterhead changes?' }),
      );
      expect(window.location.hash).toBe('#/settings');
      expect(shell(el)?.trail.map((item) => item.label)).toEqual(['Settings']);
      expect(unsavedChanges()).toEqual(DRAFT);
    });

    it('goes once the edits are discarded', async () => {
      const ui = await import('@nigel/ui');
      vi.spyOn(ui, 'confirmDialog').mockResolvedValue(true);
      const el = await onSettingsWithDraft();

      await go(el, '#/register');
      // The confirmed leave sets the hash again, which is its own hashchange.
      window.dispatchEvent(new HashChangeEvent('hashchange'));
      await el.updateComplete;

      expect(window.location.hash).toBe('#/register');
      expect(shell(el)?.getAttribute('screen-title')).toBe('Register');
      expect(unsavedChanges()).toBeNull();
    });

    it('asks nothing when there is nothing unsaved', async () => {
      const ui = await import('@nigel/ui');
      const confirm = vi.spyOn(ui, 'confirmDialog');
      window.location.hash = '#/settings';
      const el = await mount();

      await go(el, '#/register');
      expect(confirm).not.toHaveBeenCalled();
      expect(shell(el)?.getAttribute('screen-title')).toBe('Register');
    });

    it('keeps the screen when Refresh is refused', async () => {
      const ui = await import('@nigel/ui');
      vi.spyOn(ui, 'confirmDialog').mockResolvedValue(false);
      const client = new FakeApiClient();
      window.location.hash = '#/settings';
      const el = await mount(client);
      setUnsavedChanges(DRAFT);
      const before = shell(el)?.querySelector('nigel-settings-screen');
      const statusCalls = client.calls.filter((c) => c === 'getStatus').length;

      shell(el)?.dispatchEvent(new CustomEvent('nc-refresh', { bubbles: true, composed: true }));
      await new Promise((r) => setTimeout(r, 0));
      await el.updateComplete;

      expect(shell(el)?.querySelector('nigel-settings-screen')).toBe(before);
      expect(client.calls.filter((c) => c === 'getStatus').length).toBe(statusCalls);
    });
  });

  describe('the dashboard title row', () => {
    const queued = (n: number) =>
      Array.from({ length: n }, (_, i) => ({
        id: i + 1,
        date: '2026-01-04',
        description: 'Acme',
        amount: -12,
        accountName: 'Harbor Checking',
      }));
    const pill = (el: NigelApp) =>
      el.shadowRoot?.querySelector<HTMLElement>('wc-review-pill');

    it('carries the review pill with the count, in the shell title row', async () => {
      const client = new FakeApiClient();
      client.reviewQueue = queued(2);
      const el = await mount(client);
      await vi.waitFor(() => expect(pill(el)).not.toBeNull());
      expect(pill(el)?.getAttribute('slot')).toBe('page-actions');
      expect((pill(el) as unknown as { count: number }).count).toBe(2);
    });

    it('has no pill when nothing needs review', async () => {
      const el = await mount();
      expect(pill(el)).toBeNull();
    });

    it('has no pill when the review count cannot be fetched', async () => {
      const client = new FakeApiClient();
      client.reviewQueue = queued(2);
      client.queueError = new Error('queue is down');
      const el = await mount(client);
      await vi.waitFor(() =>
        expect(client.calls).toContain('getReviewQueue'),
      );
      await el.updateComplete;
      expect(pill(el)).toBeNull();
    });

    it('drops the pill when a refresh finds the queue empty', async () => {
      const client = new FakeApiClient();
      client.reviewQueue = queued(1);
      const el = await mount(client);
      await vi.waitFor(() => expect(pill(el)).not.toBeNull());

      client.reviewQueue = [];
      shell(el)?.dispatchEvent(
        new CustomEvent('nc-refresh', { bubbles: true, composed: true }),
      );
      await vi.waitFor(() => expect(pill(el)).toBeNull());
    });

    it('has no pill on other screens', async () => {
      window.location.hash = '#/register';
      const client = new FakeApiClient();
      client.reviewQueue = queued(2);
      const el = await mount(client);
      expect(pill(el)).toBeNull();
    });
  });

  describe('the status line', () => {
    it('shows the folder, lock state and version from the status', async () => {
      const el = await mount();
      expect(shell(el)?.statusLine).toEqual({
        path: '/tmp/nigel',
        fullPath: '/tmp/nigel',
        encrypted: false,
        version: '0.0.0-test',
        distribution: undefined,
      });
    });

    it('is handed the review count the sidebar shows', async () => {
      const el = await mount();
      await vi.waitFor(() => {
        const count = sidebar(el)?.items.find((item) => item.id === 'review')?.count;
        expect(count).toBeTypeOf('number');
        expect(shell(el)?.reviewCount).toBe(count);
      });
    });
  });

  describe('hosted by the native shell', () => {
    beforeEach(() => {
      history.replaceState(null, '', '/?shell=native');
    });

    afterEach(() => {
      history.replaceState(null, '', '/');
    });

    it('renders no status line', async () => {
      const el = await mount();
      expect(shell(el)?.shadowRoot?.querySelector('wc-status-line')).toBeNull();
    });

    it('renders no sidebar and tells the shell there is none', async () => {
      const el = await mount();
      expect(sidebar(el)).toBeNull();
      expect(shell(el)?.hasAttribute('hide-sidebar')).toBe(true);
    });

    it('takes the flag from the hash route too, and keeps it from the screen', async () => {
      history.replaceState(null, '', '/');
      window.location.hash = '#/settings?shell=native';
      const el = await mount();
      expect(sidebar(el)).toBeNull();
      expect(shell(el)?.hasAttribute('hide-sidebar')).toBe(true);
      expect(shell(el)?.trail.map((item) => item.label)).toEqual(['Settings']);
    });

    it('keeps the breadcrumb top bar', async () => {
      const el = await mount();
      expect(shell(el)?.bookName).toBe('Test Consultancy');
      expect(shell(el)?.shadowRoot?.querySelector('header wc-breadcrumb')).toBeTruthy();
    });

    it('leaves the palette and its chord to the native shell', async () => {
      const el = await mount();
      const chord = new KeyboardEvent('keydown', {
        key: 'k',
        ctrlKey: true,
        bubbles: true,
        cancelable: true,
      });
      window.dispatchEvent(chord);
      await el.updateComplete;
      expect(chord.defaultPrevented).toBe(false);
      expect(el.shadowRoot?.querySelector('wc-command-palette')).toBeNull();
    });
  });

  describe('the palette', () => {
    const palette = (el: NigelApp) => el.shadowRoot!.querySelector('wc-command-palette')!;

    // jsdom reports no platform, which is not an Apple one: the chord is Ctrl+K.
    const chord = (init: KeyboardEventInit = { ctrlKey: true }) => {
      const event = new KeyboardEvent('keydown', {
        key: 'k',
        bubbles: true,
        composed: true,
        cancelable: true,
        ...init,
      });
      window.dispatchEvent(event);
      return event;
    };

    it('is shut until it is asked for', async () => {
      const el = await mount();
      expect(palette(el).open).toBe(false);
    });

    const onPlatform = (platform: string) =>
      Object.defineProperty(navigator, 'platform', { value: platform, configurable: true });

    afterEach(() => {
      onPlatform('');
    });

    it.each([
      ['Ctrl+K off Apple platforms', 'Linux x86_64', { ctrlKey: true }, { metaKey: true }],
      ['Cmd+K on Apple platforms', 'MacIntel', { metaKey: true }, { ctrlKey: true }],
    ])('toggles on %s, and only that chord', async (_name, platform, init, other) => {
      onPlatform(platform);
      const el = await mount();
      const wrong = chord(other);
      await el.updateComplete;
      expect(wrong.defaultPrevented).toBe(false);
      expect(palette(el).open).toBe(false);

      const event = chord(init);
      await el.updateComplete;
      expect(event.defaultPrevented).toBe(true);
      expect(palette(el).open).toBe(true);
      expect(palette(el).scope).toBe('all');
      expect(shell(el)?.hasAttribute('inert')).toBe(true);

      chord(init);
      await el.updateComplete;
      expect(palette(el).open).toBe(false);
      expect(shell(el)?.hasAttribute('inert')).toBe(false);
    });

    it('ignores a K with another modifier, or none, a held key and an IME composition', async () => {
      const el = await mount();
      chord({});
      chord({ ctrlKey: true, shiftKey: true });
      chord({ ctrlKey: true, repeat: true });
      chord({ ctrlKey: true, isComposing: true });
      await el.updateComplete;
      expect(palette(el).open).toBe(false);
    });

    it('stays shut over another dialog, but still closes itself', async () => {
      const el = await mount();
      const dialog = document.createElement('dialog');
      dialog.setAttribute('open', '');
      document.body.appendChild(dialog);
      const blocked = chord();
      await el.updateComplete;
      expect(blocked.defaultPrevented).toBe(false);
      expect(palette(el).open).toBe(false);
      dialog.remove();

      chord();
      await el.updateComplete;
      expect(palette(el).open).toBe(true);
      // Its own panel is a modal too; the chord still toggles it shut.
      chord();
      await el.updateComplete;
      expect(palette(el).open).toBe(false);
    });

    it('hands focus back to the control that asked, even one a click did not focus', async () => {
      const el = await mount();
      const pill = shell(el)?.shadowRoot?.querySelector('wc-search-pill');
      const button = pill?.shadowRoot?.querySelector<HTMLButtonElement>('button');
      // As WebKit does: the click opens the palette without focusing the button.
      button?.click();
      await el.updateComplete;
      expect(palette(el).opener).toBe(button);

      palette(el).dispatchEvent(new CustomEvent('nc-palette-close', { bubbles: true }));
      await el.updateComplete;
      await palette(el).updateComplete;
      expect(pill?.shadowRoot?.activeElement).toBe(button);
    });

    it.each([
      ['book', 'books'],
      ['hint', 'all'],
    ])('opens from the status line %s and hands focus back to it', async (part, scope) => {
      const el = await mount();
      const line = shell(el)?.shadowRoot?.querySelector('wc-status-line');
      await line?.updateComplete;
      const button = line?.shadowRoot?.querySelector<HTMLButtonElement>(`button.${part}`);
      expect(button).toBeTruthy();
      button?.click();
      await el.updateComplete;
      expect(palette(el).open).toBe(true);
      expect(palette(el).scope).toBe(scope);
      expect(palette(el).opener).toBe(button);

      palette(el).dispatchEvent(new CustomEvent('nc-palette-close', { bubbles: true }));
      await el.updateComplete;
      await palette(el).updateComplete;
      expect(line?.shadowRoot?.activeElement).toBe(button);
    });

    it('gives focus to the shell when the screen holding the opener is swapped out', async () => {
      const el = await mount();
      const field = document.createElement('input');
      shell(el)?.appendChild(field);
      field.focus();
      chord();
      await el.updateComplete;
      expect(palette(el).opener).toBe(field);

      palette(el).dispatchEvent(
        new CustomEvent('nc-palette-select', { detail: { kind: 'screen', id: 'reports' } }),
      );
      await el.updateComplete;
      field.remove();
      window.dispatchEvent(new HashChangeEvent('hashchange'));
      await el.updateComplete;
      await new Promise((r) => setTimeout(r, 0));
      expect(el.shadowRoot?.activeElement).toBe(shell(el));
    });

    it('opens from every screen', async () => {
      window.location.hash = '#/undo';
      const el = await mount();
      chord();
      await el.updateComplete;
      expect(palette(el).open).toBe(true);
    });

    it('opens scoped to books from the breadcrumb and unscoped from the pill', async () => {
      const el = await mount();
      const crumb = shell(el)?.shadowRoot?.querySelector('wc-breadcrumb');
      crumb?.shadowRoot?.querySelector<HTMLButtonElement>('.book')?.click();
      await el.updateComplete;
      expect(palette(el).open).toBe(true);
      expect(palette(el).scope).toBe('books');

      palette(el).dispatchEvent(new CustomEvent('nc-palette-close', { bubbles: true }));
      await el.updateComplete;
      const pill = shell(el)?.shadowRoot?.querySelector('wc-search-pill');
      pill?.shadowRoot?.querySelector<HTMLButtonElement>('button')?.click();
      await el.updateComplete;
      expect(palette(el).scope).toBe('all');
    });

    it('lists the open book from status and every screen in the sidebar', async () => {
      const el = await mount();
      expect(palette(el).books).toEqual([
        {
          id: '/tmp/nigel',
          name: 'Test Consultancy',
          kind: 'Business',
          path: '/tmp/nigel',
          encrypted: false,
          open: true,
        },
      ]);
      const labels = palette(el).screens.map((s) => s.label);
      expect(labels).toHaveLength(14);
      expect(labels).toContain('Undo last import');
    });

    it('navigates to a chosen screen and closes', async () => {
      const el = await mount();
      chord();
      await el.updateComplete;
      palette(el).dispatchEvent(
        new CustomEvent('nc-palette-select', { detail: { kind: 'screen', id: 'reports' } }),
      );
      await el.updateComplete;
      expect(window.location.hash).toBe('#/reports');
      expect(palette(el).open).toBe(false);
    });

    it('just closes when the open book is chosen', async () => {
      const el = await mount();
      chord();
      await el.updateComplete;
      palette(el).dispatchEvent(
        new CustomEvent('nc-palette-select', { detail: { kind: 'book', id: '/tmp/nigel' } }),
      );
      await el.updateComplete;
      expect(window.location.hash).toBe('#/dashboard');
      expect(palette(el).open).toBe(false);
    });

    it('stays shut while the database is locked', async () => {
      const client = new FakeApiClient();
      client.status = LOCKED_STATUS;
      const el = await mount(client);
      chord();
      await el.updateComplete;
      expect(el.shadowRoot?.querySelector('wc-command-palette')).toBeNull();
    });
  });

  describe('needs setup', () => {
    const freshClient = () => {
      const client = new FakeApiClient();
      client.status = UNINITIALIZED_STATUS;
      return client;
    };

    it('shows the setup gate instead of the app', async () => {
      const el = await mount(freshClient());
      expect(el.shadowRoot?.querySelector('nigel-setup-screen')).toBeTruthy();
    });

    it('renders no shell and no sidebar before the books exist', async () => {
      // The locked gate's reasoning, for the other empty state: with no shell
      // there is no screen element, so nothing can query a database that has
      // not been created yet.
      const el = await mount(freshClient());
      expect(shell(el)).toBeNull();
      expect(sidebar(el)).toBeNull();
    });

    it('fetches nothing but status before the books exist', async () => {
      // The whole acceptance criterion in one assertion.
      const client = freshClient();
      await mount(client);
      expect(client.calls).toEqual(['me', 'getStatus']);
    });
  });

  describe('locked', () => {
    const lockedClient = () => {
      const client = new FakeApiClient();
      client.status = LOCKED_STATUS;
      return client;
    };

    it('shows the unlock gate instead of the app', async () => {
      const el = await mount(lockedClient());
      expect(el.shadowRoot?.querySelector('nigel-unlock-screen')).toBeTruthy();
    });

    it('renders no shell and no sidebar while locked', async () => {
      // Structural, not cosmetic: with no shell there is no screen element, so
      // there is nothing that could fetch data before the password arrives.
      const el = await mount(lockedClient());
      expect(shell(el)).toBeNull();
      expect(sidebar(el)).toBeNull();
    });

    it('leaves the hash alone so unlocking returns the user where they were', async () => {
      window.location.hash = '#/reports';
      await mount(lockedClient());
      expect(window.location.hash).toBe('#/reports');
    });

    it('fetches nothing but status before the database is unlocked', async () => {
      // The whole acceptance criterion in one assertion: the only call the app
      // makes while locked is the one that told it it was locked.
      const client = lockedClient();
      await mount(client);
      expect(client.calls).toEqual(['me', 'getStatus']);
    });

    it('enters the app once the password lands', async () => {
      const client = lockedClient();
      const el = await mount(client);

      el.shadowRoot
        ?.querySelector('nigel-unlock-screen')
        ?.shadowRoot?.querySelector('wc-unlock-card')
        ?.dispatchEvent(
          new CustomEvent('nc-unlock', {
            detail: { password: 'hunter2' },
            bubbles: true,
            composed: true,
          }),
        );
      await new Promise((r) => setTimeout(r, 0));
      await el.updateComplete;

      // A prefix rather than the whole log: once the shell exists the screen
      // behind it starts loading its own data, and pinning the exact tail here
      // would fail for every screen that ever fetches anything. What this test
      // is about is the order of the first three — nothing before the unlock.
      expect(client.calls.slice(0, 4)).toEqual([
        'me',
        'getStatus',
        'unlock:hunter2',
        'getStatus',
      ]);
      expect(shell(el)).toBeTruthy();
    });

    it('returns to the gate when any later call reports a locked database', async () => {
      const el = await mount();
      expect(shell(el)).toBeTruthy();

      appLocked.set(true);
      await el.updateComplete;

      expect(shell(el)).toBeNull();
      expect(el.shadowRoot?.querySelector('nigel-unlock-screen')).toBeTruthy();
    });
  });

  describe('shared mode', () => {
    const signedOut = () =>
      new ApiError({
        code: 'unauthorized',
        rawCode: 'unauthorized',
        message: 'Sign in to continue.',
        status: 401,
        details: { mode: 'shared' },
      });

    /** A client for a shared server this browser holds no session for. */
    const sharedClient = () => {
      const client = new FakeApiClient();
      client.meError = signedOut();
      return client;
    };

    /** The shell as the user sees it: mounted, and not held hidden behind a gate. */
    const visibleShell = (el: NigelApp) => {
      const found = shell(el);
      return found && !found.hidden ? found : null;
    };

    /** A write that finds the session gone, raising the gate the way the transport does. */
    const expireOn = <K extends keyof FakeApiClient>(client: FakeApiClient, method: K) => {
      (client as unknown as Record<K, () => Promise<never>>)[method] = async () => {
        appSignInRequired.set(true);
        throw signedOut();
      };
    };

    const signInScreen = (el: NigelApp) =>
      el.shadowRoot?.querySelector('nigel-sign-in-screen') ?? null;
    const loginCard = (el: NigelApp) =>
      signInScreen(el)?.shadowRoot?.querySelector('wc-login-card') ?? null;

    async function settle(el: NigelApp): Promise<void> {
      for (let i = 0; i < 4; i += 1) {
        await new Promise((r) => setTimeout(r, 0));
        await el.updateComplete;
        await signInScreen(el)?.updateComplete;
      }
    }

    function fire(el: NigelApp, type: string, detail: unknown): void {
      loginCard(el)?.dispatchEvent(new CustomEvent(type, { detail, bubbles: true, composed: true }));
    }

    it('shows the sign-in gate, and nothing else, without a session', async () => {
      const client = sharedClient();
      const el = await mount(client);
      expect(signInScreen(el)).toBeTruthy();
      expect(shell(el)).toBeNull();
      expect(client.calls).toEqual(['me']);
    });

    it('names nothing about the books in the window title', async () => {
      await mount(sharedClient());
      expect(document.title).toBe('Sign in · Nigel');
    });

    it('signs in and lands on the screen the hash names', async () => {
      window.location.hash = '#/reports';
      const client = sharedClient();
      const el = await mount(client);
      client.meError = null;

      fire(el, 'nc-sign-in', { email: 'owner@acme.example', password: 'correct horse' });
      await settle(el);

      expect(client.calls.slice(0, 4)).toEqual(['me', 'login:owner@acme.example', 'me', 'getStatus']);
      expect(shell(el)).toBeTruthy();
      expect(window.location.hash).toBe('#/reports');
    });

    it('asks for the code, then sends it with the email and password again', async () => {
      const client = sharedClient();
      client.loginErrors = [
        new ApiError({
          code: 'totp_required',
          rawCode: 'totp_required',
          message: 'Enter the code.',
          status: 401,
        }),
      ];
      const el = await mount(client);
      client.meError = null;

      fire(el, 'nc-sign-in', { email: 'owner@acme.example', password: 'correct horse' });
      await settle(el);
      expect(loginCard(el)?.step).toBe('code');
      expect(appUnauthorized.get()).toBe(false);

      fire(el, 'nc-sign-in-code', { code: '123456' });
      await settle(el);
      expect(client.calls).toContain('login:owner@acme.example:123456');
      expect(shell(el)).toBeTruthy();
    });

    it("shows the server's message for wrong credentials and stays put", async () => {
      const client = sharedClient();
      client.loginErrors = [
        new ApiError({
          code: 'invalid_credentials',
          rawCode: 'invalid_credentials',
          message: "That email and password don't match.",
          status: 401,
        }),
      ];
      const el = await mount(client);
      fire(el, 'nc-sign-in', { email: 'owner@acme.example', password: 'wrong' });
      await settle(el);
      expect(loginCard(el)?.error).toBe("That email and password don't match.");
      expect(loginCard(el)?.step).toBe('credentials');
      expect(shell(el)).toBeNull();
    });

    it('holds the form shut while a rate limit runs, by the clock', async () => {
      vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'Date'] });
      try {
        const client = sharedClient();
        client.loginErrors = [
          new ApiError({
            code: 'too_many_attempts',
            rawCode: 'too_many_attempts',
            message: 'Sign-in is temporarily unavailable. Try again later.',
            status: 429,
            details: { retryAfterMs: 90_000 },
          }),
        ];
        const el = await mount(client);
        fire(el, 'nc-sign-in', { email: 'owner@acme.example', password: 'x' });
        await settle(el);
        expect(loginCard(el)?.waitSeconds).toBe(90);
        // The laptop sleeps for a minute: the clock moves and no tick runs.
        vi.setSystemTime(Date.now() + 60_000);
        vi.advanceTimersByTime(1000);
        await settle(el);
        expect(loginCard(el)?.waitSeconds).toBe(29);
        vi.advanceTimersByTime(29_000);
        await settle(el);
        expect(loginCard(el)?.waitSeconds).toBe(0);
      } finally {
        vi.useRealTimers();
      }
    });

    it('says the server is busy on a 503, and waits as asked', async () => {
      const client = sharedClient();
      client.loginErrors = [
        new ApiError({
          code: 'busy',
          rawCode: 'busy',
          message: 'Server busy.',
          status: 503,
          details: { retryAfterMs: 1000 },
        }),
      ];
      const el = await mount(client);
      fire(el, 'nc-sign-in', { email: 'owner@acme.example', password: 'x' });
      await settle(el);
      expect(loginCard(el)?.error).toBe(BUSY_MESSAGE);
      expect(loginCard(el)?.waitSeconds).toBe(1);
    });

    it('makes a temporary password be replaced before anything else', async () => {
      const client = sharedClient();
      client.signInAs = { ...ACME_ADMIN, mustChangePassword: true };
      const el = await mount(client);
      client.meError = null;

      fire(el, 'nc-sign-in', { email: 'owner@acme.example', password: 'K7QXM-2RTPA-W9HCN-4FJDE' });
      await settle(el);
      expect(shell(el)).toBeNull();
      expect(loginCard(el)?.step).toBe('change-password');
      // It was just typed; asking for it again would be asking twice.
      expect(loginCard(el)?.needsCurrent).toBe(false);

      fire(el, 'nc-change-password', { newPassword: 'a much longer passphrase' });
      await settle(el);
      expect(client.calls).toContain(
        'changeOwnPassword:K7QXM-2RTPA-W9HCN-4FJDE:a much longer passphrase',
      );
      expect(shell(el)).toBeTruthy();
    });

    it('asks for the temporary password when the page was reloaded before the change', async () => {
      const client = new FakeApiClient();
      client.meResponse = sharedMe({ ...ACME_ADMIN, mustChangePassword: true });
      const el = await mount(client);
      await settle(el);
      expect(loginCard(el)?.step).toBe('change-password');
      expect(loginCard(el)?.needsCurrent).toBe(true);
    });

    it('goes to the change-password gate when any call says one is due', async () => {
      const client = new FakeApiClient();
      client.meResponse = sharedMe(ACME_ADMIN);
      const el = await mount(client);
      expect(visibleShell(el)).toBeTruthy();
      appPasswordChangeRequired.set(true);
      await settle(el);
      expect(visibleShell(el)).toBeNull();
      expect(loginCard(el)?.step).toBe('change-password');
    });

    it('shows who is signed in, with their role, in the top bar', async () => {
      const client = new FakeApiClient();
      client.meResponse = sharedMe({ ...ACME_ADMIN, role: 'bookkeeper' });
      const el = await mount(client);
      const menu = shell(el)?.querySelector('wc-account-menu');
      expect(menu?.getAttribute('slot')).toBe('account');
      expect(menu?.displayName).toBe('Ada Acme');
      expect(menu?.email).toBe('owner@acme.example');
      expect(menu?.roleName).toBe('bookkeeper');
    });

    it('shows no account in local mode', async () => {
      const el = await mount();
      expect(shell(el)?.querySelector('wc-account-menu')).toBeNull();
    });

    it('signs out and starts over', async () => {
      const client = new FakeApiClient();
      client.meResponse = sharedMe(ACME_ADMIN);
      const el = document.createElement('nigel-app');
      el.client = client;
      el.reload = vi.fn();
      document.body.appendChild(el);
      await settle(el);

      shell(el)
        ?.querySelector('wc-account-menu')
        ?.dispatchEvent(new CustomEvent('nc-sign-out', { bubbles: true, composed: true }));
      await settle(el);
      expect(client.calls).toContain('logout');
      expect(el.reload).toHaveBeenCalledOnce();
    });

    it('asks before signing out over unsaved edits, and stays when told to', async () => {
      const ui = await import('@nigel/ui');
      const confirm = vi.spyOn(ui, 'confirmDialog').mockResolvedValue(false);
      const client = new FakeApiClient();
      client.meResponse = sharedMe(ACME_ADMIN);
      const el = await mount(client);
      setUnsavedChanges({ heading: 'Discard unsaved letterhead changes?', message: 'Not saved.' });
      try {
        shell(el)
          ?.querySelector('wc-account-menu')
          ?.dispatchEvent(new CustomEvent('nc-sign-out', { bubbles: true, composed: true }));
        await settle(el);
        expect(confirm).toHaveBeenCalled();
        expect(client.calls).not.toContain('logout');
      } finally {
        setUnsavedChanges(null);
        vi.restoreAllMocks();
      }
    });

    it('returns to sign-in when the session expires mid-use, keeping the place', async () => {
      window.location.hash = '#/reports';
      const client = new FakeApiClient();
      client.meResponse = sharedMe(ACME_ADMIN);
      const el = await mount(client);
      expect(shell(el)).toBeTruthy();

      appSignInRequired.set(true);
      await settle(el);

      expect(visibleShell(el)).toBeNull();
      expect(shell(el)?.hasAttribute('inert')).toBe(true);
      expect(signInScreen(el)).toBeTruthy();
      expect(document.title).toBe('Sign in · Nigel');
      expect(window.location.hash).toBe('#/reports');
      expect(appUnauthorized.get()).toBe(false);
      // The person who was signed in does not type their email again.
      expect(loginCard(el)?.email).toBe('owner@acme.example');
    });

    it('keeps a change the session ended under, and its error, for the same user', async () => {
      window.location.hash = '#/settings';
      const client = new FakeApiClient();
      client.meResponse = sharedMe(ACME_ADMIN);
      const el = await mount(client);
      await settle(el);
      type Letterhead = HTMLElement & {
        updateComplete: Promise<boolean>;
        editCompany(field: string, value: string): void;
        saveCompany(): Promise<void>;
        company: { name: string } | null;
        companyError: string;
      };
      const settings = shell(el)?.querySelector('nigel-settings-screen') as unknown as Letterhead;
      settings.editCompany('name', 'Acme Two');
      await settings.updateComplete;
      expect(unsavedChanges()).not.toBeNull();

      expireOn(client, 'setCompany');
      await settings.saveCompany();
      await settle(el);
      expect(signInScreen(el)).toBeTruthy();
      // Unmounting the form would have dropped the draft without asking.
      expect(unsavedChanges()).not.toBeNull();

      fire(el, 'nc-sign-in', { email: 'owner@acme.example', password: 'correct horse' });
      await settle(el);
      expect(visibleShell(el)).toBeTruthy();
      expect(shell(el)?.hasAttribute('inert')).toBe(false);
      expect(shell(el)?.querySelector('nigel-settings-screen')).toBe(settings);
      expect(settings.company?.name).toBe('Acme Two');
      expect(settings.companyError).toBe('Sign in to continue.');
      setUnsavedChanges(null);
    });

    it('starts over when someone else signs in behind an expired session', async () => {
      const client = new FakeApiClient();
      client.meResponse = sharedMe(ACME_ADMIN);
      const el = document.createElement('nigel-app');
      el.client = client;
      el.reload = vi.fn();
      document.body.appendChild(el);
      await settle(el);

      appSignInRequired.set(true);
      await settle(el);
      client.signInAs = { ...ACME_ADMIN, id: 2, email: 'sam@acme.example', displayName: 'Sam Cedar' };
      fire(el, 'nc-sign-in', { email: 'sam@acme.example', password: 'correct horse' });
      await settle(el);

      expect(el.reload).toHaveBeenCalledOnce();
      expect(visibleShell(el)).toBeNull();
    });

    it('says so when the browser did not keep the session it signed in with', async () => {
      const client = sharedClient();
      const el = await mount(client);
      fire(el, 'nc-sign-in', { email: 'owner@acme.example', password: 'correct horse' });
      await settle(el);
      expect(client.calls.slice(0, 3)).toEqual(['me', 'login:owner@acme.example', 'me']);
      expect(shell(el)).toBeNull();
      expect(loginCard(el)?.step).toBe('credentials');
      expect(loginCard(el)?.error).toContain("didn't keep the session");
    });

    it('says the account could not be loaded, not that the cookie was refused', async () => {
      const client = sharedClient();
      const el = await mount(client);
      client.meError = new ApiError({
        code: 'internal',
        rawCode: 'internal',
        message: 'database is on fire',
        status: 500,
      });
      fire(el, 'nc-sign-in', { email: 'owner@acme.example', password: 'correct horse' });
      await settle(el);
      expect(loginCard(el)?.error).toBe(`${ACCOUNT_UNREADABLE} database is on fire`);
    });

    it('puts the gate in the top layer in front of a kept shell, and in place before one', async () => {
      const client = sharedClient();
      const el = await mount(client);
      expect(el.shadowRoot?.querySelector('wc-modal-gate')).toBeNull();
      client.meError = null;
      fire(el, 'nc-sign-in', { email: 'owner@acme.example', password: 'correct horse' });
      await settle(el);
      expect(visibleShell(el)).toBeTruthy();

      appSignInRequired.set(true);
      await settle(el);
      const gate = el.shadowRoot?.querySelector('wc-modal-gate');
      expect(gate?.label).toBe('Sign in');
      expect(gate?.shadowRoot?.querySelector('dialog')?.open).toBe(true);
      expect(gate?.querySelector('nigel-sign-in-screen')).toBeTruthy();
    });

    it('signs out from the change-password card', async () => {
      const client = new FakeApiClient();
      client.meResponse = sharedMe({ ...ACME_ADMIN, mustChangePassword: true });
      const el = document.createElement('nigel-app');
      el.client = client;
      el.reload = vi.fn();
      document.body.appendChild(el);
      await settle(el);
      expect(loginCard(el)?.step).toBe('change-password');

      fire(el, 'nc-sign-out', undefined);
      await settle(el);
      expect(client.calls).toContain('logout');
      expect(el.reload).toHaveBeenCalledOnce();
    });

    it('holds the change-password form shut while the server asks to wait', async () => {
      const client = new FakeApiClient();
      client.meResponse = sharedMe({ ...ACME_ADMIN, mustChangePassword: true });
      client.changeOwnPasswordError = new ApiError({
        code: 'busy',
        rawCode: 'busy',
        message: 'Server busy.',
        status: 503,
        details: { retryAfterMs: 5000 },
      });
      const el = await mount(client);
      await settle(el);
      fire(el, 'nc-change-password', {
        currentPassword: 'K7QXM-2RTPA-W9HCN-4FJDE',
        newPassword: 'a much longer passphrase',
      });
      await settle(el);
      expect(loginCard(el)?.error).toBe(BUSY_MESSAGE);
      expect(loginCard(el)?.waitSeconds).toBe(5);
    });

    it('drops the password after a refusal, so a code step cannot reuse it', async () => {
      const client = sharedClient();
      client.loginErrors = [
        new ApiError({
          code: 'invalid_credentials',
          rawCode: 'invalid_credentials',
          message: "That email and password don't match.",
          status: 401,
        }),
      ];
      const el = await mount(client);
      fire(el, 'nc-sign-in', { email: 'owner@acme.example', password: 'wrong' });
      await settle(el);
      const screen = signInScreen(el) as unknown as { heldPassword: string | null };
      expect(screen.heldPassword).toBeNull();
    });

    it('gives a user the role check refuses a gate of their own, with Sign out', async () => {
      const client = new FakeApiClient();
      client.meResponse = sharedMe({ ...ACME_ADMIN, email: 'sam@acme.example', role: 'read_only' });
      client.statusError = new ApiError({
        code: 'forbidden',
        rawCode: 'forbidden',
        message: 'Your role cannot do that.',
        status: 403,
        details: { reason: 'role', required: 'admin' },
      });
      const el = await mount(client);
      await settle(el);
      expect(shell(el)).toBeNull();
      expect(loginCard(el)?.step).toBe('no-access');
      expect(loginCard(el)?.email).toBe('sam@acme.example');
      expect(document.title).toBe('No access · Nigel');
    });

    it('keeps the account menu when who-am-I fails briefly, and says so', async () => {
      const client = new FakeApiClient();
      client.meResponse = sharedMe(ACME_ADMIN);
      const el = await mount(client);
      client.meError = new ApiError({
        code: 'unknown',
        rawCode: 'network_error',
        message: 'Could not reach the nigel server.',
        status: 0,
      });
      await (el as unknown as { store: { start(): Promise<void> } }).store.start();
      await settle(el);
      expect(shell(el)?.querySelector('wc-account-menu')).toBeTruthy();
      expect(el.shadowRoot?.querySelector('[slot="banner"]')?.textContent).toContain(
        'Could not load your account',
      );
    });

    it('goes to sign-in from a real transport answer, not only a raised flag', async () => {
      const fetchImpl = vi.fn(async (url: string) =>
        url.endsWith('/auth/me')
          ? new Response(
              JSON.stringify({
                error: { code: 'unauthorized', message: 'Sign in.', details: { mode: 'shared' } },
              }),
              { status: 401, headers: { 'Content-Type': 'application/json' } },
            )
          : new Response('{}', { status: 500 }),
      );
      const el = await mount(new FetchApiClient({ fetchImpl: fetchImpl as unknown as typeof fetch }));
      await settle(el);
      expect(signInScreen(el)).toBeTruthy();
      expect(shell(el)).toBeNull();
      // Who-am-I, and nothing after it: status would be refused the same way.
      expect(fetchImpl).toHaveBeenCalledOnce();
    });
  });

  describe('banners', () => {
    it('explains a dead session, since the SPA cannot mint a token', async () => {
      const el = await mount();
      appUnauthorized.set(true);
      await el.updateComplete;

      const banner = el.shadowRoot?.querySelector('[slot="banner"]');
      expect(banner?.textContent).toContain('Session expired');
      expect(banner?.textContent).toContain('nigel serve');
    });

    it('offers a retry when status could not be loaded', async () => {
      const client = new FakeApiClient();
      client.statusError = new ApiError({
        code: 'internal',
        rawCode: 'internal',
        message: 'database is on fire',
        status: 500,
      });
      const el = await mount(client);

      const banner = el.shadowRoot?.querySelector('[slot="banner"]');
      expect(banner?.textContent).toContain('database is on fire');
      expect(banner?.querySelector('wa-button')).toBeTruthy();
    });

    it('retries the status call when asked', async () => {
      const client = new FakeApiClient();
      client.statusError = new ApiError({
        code: 'internal',
        rawCode: 'internal',
        message: 'boom',
        status: 500,
      });
      const el = await mount(client);

      client.statusError = null;
      el.shadowRoot?.querySelector<HTMLButtonElement>('[slot="banner"] wa-button')?.click();
      await new Promise((r) => setTimeout(r, 0));
      await el.updateComplete;

      expect(shell(el)?.getAttribute('screen-title')).toBe('Dashboard');
    });

    it('shows no banner when everything is fine', async () => {
      const el = await mount();
      expect(el.shadowRoot?.querySelector('[slot="banner"]')).toBeNull();
    });
  });

  /**
   * The one shortcut in the app, and the one nothing on screen advertises.
   * What is worth testing is mostly the refusals: a letter key bound at the
   * window is a bug in every context except the one it is meant for.
   */
  describe('the Snake easter egg', () => {
    const snake = (el: NigelApp) => el.shadowRoot?.querySelector('wc-snake');

    const typeS = (target: EventTarget = document.body, init: KeyboardEventInit = {}) =>
      target.dispatchEvent(
        new KeyboardEvent('keydown', {
          key: 's',
          bubbles: true,
          composed: true,
          cancelable: true,
          ...init,
        }),
      );

    it('is not on screen until it is asked for', async () => {
      const el = await mount();
      expect(snake(el)).toBeNull();
    });

    it('is nowhere in the visible UI', async () => {
      const el = await mount();
      const shellText = shell(el)?.textContent ?? '';
      const navText = sidebar(el)?.textContent ?? '';
      expect(`${shellText} ${navText}`.toLowerCase()).not.toContain('snake');
    });

    it('opens on s from the dashboard', async () => {
      const el = await mount();
      typeS();
      await el.updateComplete;

      expect(snake(el)).toBeTruthy();
      expect(snake(el)?.hasAttribute('fullscreen')).toBe(true);
    });

    it('makes the screen underneath inert while it is up', async () => {
      const el = await mount();
      expect(shell(el)?.hasAttribute('inert')).toBe(false);

      typeS();
      await el.updateComplete;
      expect(shell(el)?.hasAttribute('inert')).toBe(true);

      snake(el)?.dispatchEvent(
        new CustomEvent('nc-snake-exit', { bubbles: true, composed: true }),
      );
      await el.updateComplete;
      expect(shell(el)?.hasAttribute('inert')).toBe(false);
    });

    it('stays shut on any screen but the dashboard', async () => {
      const el = await mount();
      window.location.hash = '#/register';
      window.dispatchEvent(new HashChangeEvent('hashchange'));
      await el.updateComplete;

      typeS();
      await el.updateComplete;

      expect(snake(el)).toBeNull();
    });

    it('stays shut while the database is locked', async () => {
      const client = new FakeApiClient();
      client.status = LOCKED_STATUS;
      const el = await mount(client);

      typeS();
      await el.updateComplete;

      expect(snake(el)).toBeNull();
    });

    it('stays shut over the boot-failure screen', async () => {
      const client = new FakeApiClient();
      client.statusError = new ApiError({
        code: 'internal',
        rawCode: 'internal',
        message: 'database is on fire',
        status: 500,
      });
      const el = await mount(client);

      typeS();
      await el.updateComplete;

      expect(snake(el)).toBeNull();
    });

    /**
     * Every way out goes through the same close. A render branch that simply
     * stops rendering the overlay would leave the open flag and the captured
     * focus behind, and the next time that branch came back so would a game.
     */
    describe('closing', () => {
      it('closes when the route changes underneath it', async () => {
        const el = await mount();
        typeS();
        await el.updateComplete;
        expect(snake(el)).toBeTruthy();

        // The back button: the hash is the only writer of route state.
        window.location.hash = '#/register';
        window.dispatchEvent(new HashChangeEvent('hashchange'));
        await el.updateComplete;

        expect(snake(el)).toBeNull();
        expect(shell(el)?.hasAttribute('inert')).toBe(false);
      });

      it('closes when the database locks under it', async () => {
        const el = await mount();
        typeS();
        await el.updateComplete;
        expect(snake(el)).toBeTruthy();

        appLocked.set(true);
        await el.updateComplete;
        expect(snake(el)).toBeNull();

        // And unlocking returns the app, not a game nobody asked for twice.
        appLocked.set(false);
        await el.updateComplete;
        expect(snake(el)).toBeNull();
      });

      it('falls back to the shell when the element it captured is gone', async () => {
        const el = await mount();
        const link = document.createElement('a');
        link.href = '#/review';
        document.body.appendChild(link);
        link.focus();

        typeS(link);
        await el.updateComplete;

        // Whatever the route change unmounted, it took the link with it.
        link.remove();
        window.location.hash = '#/register';
        window.dispatchEvent(new HashChangeEvent('hashchange'));
        await el.updateComplete;
        await el.updateComplete;

        expect(el.shadowRoot?.activeElement).toBe(shell(el));
      });
    });

    it('stays shut when the keystroke belongs to a field', async () => {
      const el = await mount();
      const field = document.createElement('input');
      document.body.appendChild(field);
      field.focus();

      typeS(field);
      await el.updateComplete;

      expect(snake(el)).toBeNull();
      field.remove();
    });

    it('closes on the game asking to exit', async () => {
      const el = await mount();
      typeS();
      await el.updateComplete;

      snake(el)?.dispatchEvent(
        new CustomEvent('nc-snake-exit', { bubbles: true, composed: true }),
      );
      await el.updateComplete;

      expect(snake(el)).toBeNull();
    });

    it('gives the keyboard back to whatever had it', async () => {
      const el = await mount();
      const link = document.createElement('a');
      link.href = '#/review';
      document.body.appendChild(link);
      link.focus();
      expect(document.activeElement).toBe(link);

      typeS(link);
      await el.updateComplete;
      expect(document.activeElement).toBe(el);

      snake(el)?.dispatchEvent(
        new CustomEvent('nc-snake-exit', { bubbles: true, composed: true }),
      );
      await el.updateComplete;
      await el.updateComplete;

      expect(document.activeElement).toBe(link);
      link.remove();
    });
  });

  describe('the sidebar it owns', () => {
    // The sidebar is nigel-app's slotted child, so only nigel-app can pass
    // `collapsed` down; the shell asks by event and the answer comes back as a
    // property on both.
    afterEach(() => {
      widescreen();
    });

    it('shows the sidebar on a wide viewport', async () => {
      const el = await mount();
      expect(sidebar(el)?.hasAttribute('collapsed')).toBe(false);
      expect(shell(el)?.hasAttribute('sidebar-collapsed')).toBe(false);
    });

    it('starts with the sidebar away on a phone', async () => {
      // 232px of a 390px viewport, before a screen has drawn anything.
      phoneScreen();
      const el = await mount();
      expect(sidebar(el)?.hasAttribute('collapsed')).toBe(true);
      expect(shell(el)?.hasAttribute('sidebar-collapsed')).toBe(true);
    });

    it('puts the sidebar away when the shell asks', async () => {
      const el = await mount();

      shell(el)?.dispatchEvent(
        new CustomEvent('nc-sidebar-toggle', {
          detail: { collapsed: true },
          bubbles: true,
          composed: true,
        }),
      );
      await el.updateComplete;

      expect(sidebar(el)?.hasAttribute('collapsed')).toBe(true);
      expect(shell(el)?.hasAttribute('sidebar-collapsed')).toBe(true);
    });

    it('remembers the rail across a reload', async () => {
      localStorage.clear();
      const el = await mount();
      shell(el)?.dispatchEvent(
        new CustomEvent('nc-sidebar-toggle', {
          detail: { collapsed: true },
          bubbles: true,
          composed: true,
        }),
      );
      await el.updateComplete;
      el.remove();
      resetAppStore();

      const again = await mount();
      expect(sidebar(again)?.hasAttribute('collapsed')).toBe(true);
      localStorage.clear();
    });

    it('does not remember a drawer shut on a phone as a folded rail', async () => {
      localStorage.clear();
      phoneScreen();
      const el = await mount();
      shell(el)?.dispatchEvent(
        new CustomEvent('nc-sidebar-toggle', {
          detail: { collapsed: true },
          bubbles: true,
          composed: true,
        }),
      );
      await el.updateComplete;
      expect(localStorage.getItem('nigel.sidebar-collapsed')).toBeNull();
    });

    it('lets the sidebar hamburger fold it to the rail', async () => {
      const el = await mount();
      sidebar(el)
        ?.shadowRoot?.querySelector<HTMLButtonElement>('.hamburger')
        ?.click();
      await el.updateComplete;
      expect(sidebar(el)?.hasAttribute('collapsed')).toBe(true);
      localStorage.clear();
    });

    it('shows the review queue as the Review count', async () => {
      const client = new FakeApiClient();
      client.reviewQueue = [{ id: 1 }, { id: 2 }, { id: 3 }] as typeof client.reviewQueue;
      const el = await mount(client);
      await new Promise((r) => setTimeout(r, 0));
      await el.updateComplete;
      const review = sidebar(el)?.items.find((item) => item.id === 'review');
      expect(review?.count).toBe(3);
    });

    it('brings the sidebar back when the shell asks', async () => {
      phoneScreen();
      const el = await mount();

      shell(el)?.dispatchEvent(
        new CustomEvent('nc-sidebar-toggle', {
          detail: { collapsed: false },
          bubbles: true,
          composed: true,
        }),
      );
      await el.updateComplete;

      expect(sidebar(el)?.hasAttribute('collapsed')).toBe(false);
    });
  });
});

describe('the menu bar', () => {
  let send: (command: MenuCommand) => void;
  let unsubscribed: number;

  function shellClient(): FakeApiClient {
    const fake = new FakeApiClient();
    unsubscribed = 0;
    fake.menuSourceValue = {
      kind: 'native',
      onCommand: (handler) => {
        send = handler;
        return () => {
          unsubscribed += 1;
        };
      },
    };
    return fake;
  }

  async function settled(el: NigelApp): Promise<void> {
    await new Promise((r) => setTimeout(r, 0));
    await el.updateComplete;
  }

  beforeEach(() => {
    resetAppStore();
    appLocked.set(false);
    resetMenuIntent();
    window.location.hash = '#/dashboard';
  });

  afterEach(() => {
    document.body.innerHTML = '';
    setUnsavedChanges(null);
    history.replaceState(null, '', '/');
    localStorage.clear();
    vi.restoreAllMocks();
  });

  it('navigates on a navigate command and drops a screen it has never heard of', async () => {
    const el = await mount(shellClient());

    send({ kind: 'navigate', screen: 'register' });
    await settled(el);
    expect(window.location.hash).toBe('#/register');

    send({ kind: 'navigate', screen: 'a-screen-from-the-future' });
    await settled(el);
    expect(window.location.hash).toBe('#/register');
  });

  it('refuses the gate screens, which are not in the sidebar', async () => {
    const el = await mount(shellClient());

    send({ kind: 'navigate', screen: 'setup' });
    send({ kind: 'navigate', screen: 'unlock' });
    await settled(el);

    expect(window.location.hash).toBe('#/dashboard');
  });

  it('remembers a sidebar the menu folded, as a click on the rail would', async () => {
    widescreen();
    const el = await mount(shellClient());

    send({ kind: 'toggle-sidebar' });
    await settled(el);

    expect(readSidebarCollapsed()).toBe(true);
  });

  it('opens the new-invoice view, the settings screen, and flips the sidebar', async () => {
    widescreen();
    const el = await mount(shellClient());

    send({ kind: 'new-invoice' });
    await settled(el);
    expect(window.location.hash).toBe('#/invoices?new=1');

    // Settings is a menu item of its own, but its id is the navigation one:
    // opening it is exactly what a View selection of it does.
    send({ kind: 'navigate', screen: 'settings' });
    await settled(el);
    expect(window.location.hash).toBe('#/settings');

    expect(shell(el)?.hasAttribute('sidebar-collapsed')).toBe(false);
    send({ kind: 'toggle-sidebar' });
    await settled(el);
    expect(shell(el)?.hasAttribute('sidebar-collapsed')).toBe(true);
  });

  it('lands import on its screen as a one-shot intent', async () => {
    const el = await mount(shellClient());

    // Consumed synchronously here, before the screen can: this test owns the
    // translation; the import screen tests own the delivery.
    send({ kind: 'import' });
    expect(consumeMenuIntent('pick-import')).toBe(true);
    await settled(el);
    expect(window.location.hash).toBe('#/import');
  });

  it('ignores find anywhere but the register', async () => {
    window.location.hash = '#/invoices?new=1';
    const el = await mount(shellClient());

    send({ kind: 'find' });
    await settled(el);

    // Navigating away would discard the screen's state, a draft included.
    expect(window.location.hash).toBe('#/invoices?new=1');
    expect(consumeMenuIntent('find')).toBe(false);
  });

  it('drops a parked intent when the user leaves for another screen', async () => {
    window.location.hash = '#/reports';
    const el = await mount(shellClient());

    // What the import screen leaves behind when a busy import defers the pick.
    requestMenuIntent('pick-import');

    window.location.hash = '#/dashboard';
    await settled(el);
    expect(consumeMenuIntent('pick-import')).toBe(false);
  });

  it('leaves a filtered register alone when find fires on it', async () => {
    window.location.hash = '#/register?account=Checking&year=2025';
    const el = await mount(shellClient());

    send({ kind: 'find' });
    // Synchronously, before the mounted register screen can take it itself.
    expect(consumeMenuIntent('find')).toBe(true);
    await settled(el);

    // The chord focuses search; costing the screen its filters is not focus.
    expect(window.location.hash).toBe('#/register?account=Checking&year=2025');
  });

  it('drops selections whole while the app is locked', async () => {
    const client = shellClient();
    client.status = LOCKED_STATUS;
    window.location.hash = '#/reports';
    const el = await mount(client);

    send({ kind: 'navigate', screen: 'register' });
    send({ kind: 'import' });
    await settled(el);

    // The hash is what returns the user to where they were headed after
    // unlock, and a stored intent would fire on whatever mounts then.
    expect(window.location.hash).toBe('#/reports');
    expect(consumeMenuIntent('pick-import')).toBe(false);
  });

  it('drops selections while a dialog holds the top layer', async () => {
    const el = await mount(shellClient());
    const dialog = document.createElement('dialog');
    document.body.appendChild(dialog);
    dialog.setAttribute('open', '');

    send({ kind: 'navigate', screen: 'register' });
    send({ kind: 'import' });
    await settled(el);

    // The sidebar behind a modal is inert; the menu answers to the same rule.
    expect(window.location.hash).toBe('#/dashboard');
    expect(consumeMenuIntent('pick-import')).toBe(false);
  });

  it('drops the import intent when leaving unsaved edits is refused', async () => {
    const ui = await import('@nigel/ui');
    const confirm = vi.spyOn(ui, 'confirmDialog').mockResolvedValue(false);
    window.location.hash = '#/settings';
    const el = await mount(shellClient());
    setUnsavedChanges({ heading: 'Discard unsaved letterhead changes?', message: 'Not saved.' });

    send({ kind: 'import' });
    await settled(el);
    await settled(el);

    expect(confirm).toHaveBeenCalled();
    expect(window.location.hash).toBe('#/settings');
    expect(consumeMenuIntent('pick-import')).toBe(false);
  });

  it('leaves Toggle Sidebar to a hosting native window', async () => {
    widescreen();
    history.replaceState(null, '', '/?shell=native#/dashboard');
    const el = await mount(shellClient());

    send({ kind: 'toggle-sidebar' });
    await settled(el);

    expect(shell(el)?.hasAttribute('sidebar-collapsed')).toBe(false);
  });

  it('unsubscribes when it leaves the page', async () => {
    const el = await mount(shellClient());
    el.remove();
    expect(unsubscribed).toBe(1);
  });

  it('binds nothing in a browser', async () => {
    const fake = new FakeApiClient();
    await mount(fake);
    expect(fake.menuSourceValue.kind).toBe('none');
  });
});
