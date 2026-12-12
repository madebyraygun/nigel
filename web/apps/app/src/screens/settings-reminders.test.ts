import { describe, it, expect, afterEach, vi } from 'vitest';
import './settings-reminders.js';
import {
  firstRunMessage,
  savedMessage,
  PREVIEW_DEBOUNCE_MS,
  type NcRemindersDirtyDetail,
  type NigelSettingsReminders,
} from './settings-reminders.js';
import type { WcReminderSettings, CadenceDraft } from '@nigel/ui';
import { ApiError } from '../api/index.js';
import { FakeApiClient } from '../__mocks__/fake-api-client.js';

async function settle(el: HTMLElement & { updateComplete: Promise<boolean> }): Promise<void> {
  for (let i = 0; i < 3; i += 1) {
    await new Promise((r) => setTimeout(r, 0));
    await el.updateComplete;
  }
}

async function mount(
  client = new FakeApiClient(),
  props: Partial<NigelSettingsReminders> = {},
): Promise<{
  el: NigelSettingsReminders;
  client: FakeApiClient;
  dirty: boolean[];
}> {
  const el = document.createElement('nigel-settings-reminders');
  el.client = client;
  Object.assign(el, props);
  const dirty: boolean[] = [];
  el.addEventListener('nc-reminders-dirty', (e) =>
    dirty.push((e as CustomEvent<NcRemindersDirtyDetail>).detail.dirty),
  );
  document.body.appendChild(el);
  await settle(el);
  return { el, client, dirty };
}

const view = (el: NigelSettingsReminders) =>
  el.shadowRoot?.querySelector('wc-reminder-settings') as WcReminderSettings;

async function edit(el: NigelSettingsReminders, patch: Partial<CadenceDraft>): Promise<void> {
  const settings = view(el);
  settings.dispatchEvent(
    new CustomEvent('nc-cadence-draft', {
      detail: { draft: { ...settings.draft, ...patch } },
      bubbles: true,
      composed: true,
    }),
  );
  await new Promise((r) => setTimeout(r, PREVIEW_DEBOUNCE_MS + 20));
  await settle(el);
}

function fire(el: NigelSettingsReminders, name: string, detail?: unknown): void {
  view(el).dispatchEvent(new CustomEvent(name, { detail, bubbles: true, composed: true }));
}

afterEach(() => {
  document.body.innerHTML = '';
  vi.restoreAllMocks();
});

describe('firstRunMessage', () => {
  const reminder = (number: number, clientName: string) => ({
    number,
    clientName,
    dueDate: '2026-11-01',
    balance: 100,
    currency: 'USD',
    offsetDays: 7,
  });

  it('names the invoices and the cadence', () => {
    expect(
      firstRunMessage({
        enabled: false,
        summary: '3 days before, 7 days after, then every week until paid',
        reminders: [reminder(1251, 'Acme Co'), reminder(1252, 'Globex')],
        skipped: [],
        finished: [],
      }, '2026-11-08'),
    ).toBe(
      'The first run would send 2 reminders, going by the payments recorded so far: #1251 Acme Co and #1252 Globex. They follow: 3 days before, 7 days after, then every week until paid.',
    );
  });

  it('counts past the first five, and says when nothing is due', () => {
    const many = [1, 2, 3, 4, 5, 6, 7].map((n) => reminder(1000 + n, 'Initech'));
    expect(
      firstRunMessage({
        enabled: false,
        summary: '',
        reminders: many,
        skipped: [],
        finished: [],
      }),
    ).toContain('#1005 Initech and 2 more.');
    expect(
      firstRunMessage({
        enabled: false,
        summary: '',
        reminders: [],
        skipped: [],
        finished: [],
      }),
    ).toBe('Nothing is due yet, going by the payments recorded so far.');
  });

  it('says how long overdue the oldest are, and where to stop the repeats', () => {
    const reminders = [10, 220, 95, 5].map((days, i) => ({
      number: 1240 + i,
      clientName: ['Acme', 'Globex', 'Initech', 'Cedar Systems'][i],
      dueDate: new Date(Date.UTC(2026, 11, 11) - days * 86_400_000).toISOString().slice(0, 10),
      balance: 100,
      currency: 'USD',
      offsetDays: 7,
    }));
    const message = firstRunMessage(
      { enabled: false, summary: '', reminders, skipped: [], finished: [] },
      '2026-12-11',
      true,
    );
    expect(message).toContain(
      '2 of them are more than 30 days overdue, the oldest #1241 Globex at 220 days.',
    );
    expect(message).toContain('set a stop in the cadence');
    expect(
      firstRunMessage(
        { enabled: false, summary: '', reminders: reminders.slice(3), skipped: [], finished: [] },
        '2026-12-11',
        true,
      ),
    ).not.toContain('overdue');
  });

  it('lists what the save that adopted marked finished', () => {
    const settings = {
      enabled: false,
      cadence: { before: [3], after: [7], every: 7, stopAfterDays: null },
      source: 'books' as const,
      defaultCadence: { before: [3], after: [7], every: 7, stopAfterDays: null },
      summary: '',
      sample: { due: '2027-01-15', dates: [], then: null },
    };
    expect(savedMessage(settings)).toBe('Cadence saved.');
    expect(
      savedMessage({ ...settings, finished: [{ number: 1240, clientName: 'Initech' }] }),
    ).toContain('#1240 Initech was past the last reminder');
  });

  it('names the invoices the cadence does not restart', () => {
    expect(
      firstRunMessage({
        enabled: false,
        summary: '',
        reminders: [],
        skipped: [],
        finished: [{ number: 1240, clientName: 'Initech', reason: 'finished' }],
      }),
    ).toBe(
      "Nothing is due yet, going by the payments recorded so far. #1240 Initech is past the last reminder of the cadence these books used before, so it is marked finished and not chased. Turning an invoice's own reminders on keeps it chased.",
    );
  });

  it('never names a command', () => {
    expect(
      firstRunMessage({
        enabled: false,
        summary: 'x',
        reminders: [],
        skipped: [],
        finished: [],
      }),
    ).not.toContain('nigel');
  });
});

describe('Settings → Reminders', () => {
  it('loads the default cadence with its sample, off', async () => {
    const { el, client } = await mount();
    const settings = view(el);
    expect(client.calls).toContain('getReminderSettings');
    expect(settings.enabled).toBe(false);
    expect(settings.source).toBe('default');
    expect(settings.draft).toMatchObject({
      before: '3',
      after: '7',
      repeat: true,
      every: '7',
    });
    expect(settings.summary).toBe('3 days before, 7 days after, then every week until paid');
    expect(settings.sample?.then).toBe('every week until paid');
    expect(settings.isDefault).toBe(true);
  });

  it('previews an edit from the server and saves it to the books', async () => {
    const { el, client, dirty } = await mount();

    await edit(el, {
      after: '1, 7',
      every: '14',
      stop: 'days',
      stopAfterDays: '60',
    });

    expect(client.calls).toContain(
      'previewReminderCadence:{"before":[3],"after":[1,7],"every":14,"stopAfterDays":60}',
    );
    expect(view(el).summary).toBe(
      '3 days before, 1 and 7 days after, then every 2 weeks until 60 days overdue',
    );
    expect(view(el).dirty).toBe(true);
    expect(dirty).toEqual([true]);

    fire(el, 'nc-cadence-save');
    await settle(el);

    expect(client.reminderCadence).toEqual({
      before: [3],
      after: [1, 7],
      every: 14,
      stopAfterDays: 60,
    });
    expect(view(el).source).toBe('books');
    expect(view(el).dirty).toBe(false);
    expect(dirty).toEqual([true, false]);
  });

  it('puts a field that is not whole days under that field, without asking the server', async () => {
    const { el, client } = await mount();
    client.calls.length = 0;

    await edit(el, { before: 'three' });

    expect(view(el).errorField).toBe('before');
    expect(view(el).error).toContain('“three” is not a whole number');
    expect(view(el).summary).toBe('');
    expect(client.calls.filter((c) => c.startsWith('previewReminderCadence'))).toEqual([]);
  });

  it("shows the server's refusal of a draft and saves nothing", async () => {
    const { el, client } = await mount();

    await edit(el, { after: '7, 7' });
    expect(view(el).error).toContain('listed twice');

    fire(el, 'nc-cadence-save');
    await settle(el);
    expect(client.reminderCadence).toBeNull();
    expect(view(el).error).toContain('listed twice');
  });

  it('discards a draft back to what is stored', async () => {
    const { el } = await mount();
    await edit(el, { after: '10' });
    expect(view(el).dirty).toBe(true);

    fire(el, 'nc-cadence-discard');
    await settle(el);

    expect(view(el).draft.after).toBe('7');
    expect(view(el).dirty).toBe(false);
  });

  it('goes back to the default cadence on request', async () => {
    const client = new FakeApiClient();
    client.reminderCadence = {
      before: [],
      after: [10],
      every: null,
      stopAfterDays: null,
    };
    const { el } = await mount(client);
    expect(view(el).isDefault).toBe(false);

    fire(el, 'nc-cadence-default');
    await settle(el);

    expect(view(el).draft).toMatchObject({
      before: '3',
      after: '7',
      repeat: true,
      every: '7',
    });
    expect(view(el).dirty).toBe(true);
  });

  it('works out the sample for another due date', async () => {
    const { el, client } = await mount();
    fire(el, 'nc-cadence-sample-due', { due: '2027-03-01' });
    await settle(el);
    expect(view(el).sampleDue).toBe('2027-03-01');
    expect(view(el).sample?.dates[0]).toEqual({
      offsetDays: -3,
      date: '2027-02-26',
    });
    expect(client.calls.at(-1)).toMatch(/^previewReminderCadence/);
  });

  it('turns reminders on only after showing what the first run would send', async () => {
    const ui = await import('@nigel/ui');
    const confirm = vi.spyOn(ui, 'confirmDialog').mockResolvedValue(false);
    const { el, client } = await mount();

    fire(el, 'nc-reminders-switch', { enabled: true });
    await settle(el);

    expect(client.calls).toContain('getReminderFirstRun');
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(confirm.mock.calls[0][0].message).toContain('#1251 Acme Co');
    expect(client.remindersEnabled).toBe(false);
    expect(view(el).enabled).toBe(false);

    confirm.mockResolvedValue(true);
    fire(el, 'nc-reminders-switch', { enabled: true });
    await settle(el);
    expect(client.remindersEnabled).toBe(true);
    expect(view(el).enabled).toBe(true);

    confirm.mockClear();
    fire(el, 'nc-reminders-switch', { enabled: false });
    await settle(el);
    expect(confirm).not.toHaveBeenCalled();
    expect(client.remindersEnabled).toBe(false);
    expect(view(el).enabled).toBe(false);
  });

  it('leaves the switch where it was when the write fails', async () => {
    const ui = await import('@nigel/ui');
    vi.spyOn(ui, 'confirmDialog').mockResolvedValue(true);
    const { el, client } = await mount();
    client.remindersError = new ApiError({
      code: 'forbidden',
      rawCode: 'forbidden',
      message: 'This needs an admin.',
      status: 403,
    });

    fire(el, 'nc-reminders-switch', { enabled: true });
    await settle(el);

    expect(view(el).enabled).toBe(false);
    expect(view(el).busy).toBe('');
  });

  it('is read-only for anyone but an admin, and still moves the sample date', async () => {
    const { el, client } = await mount(new FakeApiClient(), { readonly: true });
    expect(view(el).readonly).toBe(true);

    fire(el, 'nc-cadence-sample-due', { due: '2027-03-01' });
    await settle(el);

    expect(client.calls).toContain('getReminderSettings:2027-03-01');
    expect(client.calls.filter((c) => c.startsWith('previewReminderCadence'))).toEqual([]);
    expect(view(el).sample?.due).toBe('2027-03-01');
  });

  it('says so when reminders cannot be loaded, and retries', async () => {
    const client = new FakeApiClient();
    client.remindersError = new Error('down');
    const { el } = await mount(client);
    expect(el.shadowRoot?.textContent).toContain('Could not load reminders.');

    client.remindersError = null;
    (el.shadowRoot?.querySelector('wa-button') as HTMLElement).click();
    await settle(el);
    expect(view(el)).not.toBeNull();
  });
});
