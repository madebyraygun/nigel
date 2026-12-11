import { describe, it, expect, afterEach } from 'vitest';
import './wc-reminder-settings.js';
import {
  asSentence,
  type NcCadenceDraftDetail,
  type NcCadenceSampleDueDetail,
  type NcRemindersSwitchDetail,
  type WcReminderSettings,
} from './wc-reminder-settings.js';
import {
  cadenceOfDraft,
  draftOfCadence,
  sameDraft,
  type CadenceDraft,
  type CadenceSample,
} from './reminder-cadence.js';
import type { WcSwitchRow } from './wc-switch-row.js';
import { describePreviewA11y } from '../../preview/axe-suite.js';
import preview from './wc-reminder-settings.preview.js';

const WEEKLY: CadenceDraft = {
  before: '3',
  after: '7',
  repeat: true,
  every: '7',
  stop: 'paid',
  stopAfterDays: '',
};

const SAMPLE: CadenceSample = {
  due: '2027-01-15',
  dates: [
    { offsetDays: -3, date: '2027-01-12' },
    { offsetDays: 7, date: '2027-01-22' },
    { offsetDays: 14, date: '2027-01-29' },
  ],
  then: 'every week until paid',
};

async function mount(props: Partial<WcReminderSettings> = {}): Promise<WcReminderSettings> {
  const el = document.createElement('wc-reminder-settings');
  Object.assign(
    el,
    {
      draft: WEEKLY,
      summary: '3 days before, 7 days after, then every week until paid',
      sample: SAMPLE,
      sampleDue: '2027-01-15',
    },
    props,
  );
  document.body.appendChild(el);
  await el.updateComplete;
  return el;
}

function events<T>(el: HTMLElement, name: string): T[] {
  const seen: T[] = [];
  el.addEventListener(name, (event) => seen.push((event as CustomEvent<T>).detail));
  return seen;
}

const q = <T extends Element = HTMLElement>(el: WcReminderSettings, selector: string) =>
  el.shadowRoot?.querySelector(selector) as T | null;

afterEach(() => {
  document.body.innerHTML = '';
});

describe('the cadence draft', () => {
  it('reads a stored cadence as text, before days largest first', () => {
    expect(
      draftOfCadence({
        before: [3, 7],
        after: [1, 7],
        every: 14,
        stopAfterDays: 60,
      }),
    ).toEqual({
      before: '7, 3',
      after: '1, 7',
      repeat: true,
      every: '14',
      stop: 'days',
      stopAfterDays: '60',
    });
    expect(
      draftOfCadence({
        before: [],
        after: [7],
        every: null,
        stopAfterDays: null,
      }),
    ).toEqual({
      before: '',
      after: '7',
      repeat: false,
      every: '7',
      stop: 'paid',
      stopAfterDays: '',
    });
  });

  it('turns text back into a cadence', () => {
    expect(cadenceOfDraft({ ...WEEKLY, before: '7, 3', after: '1 7,14' })).toEqual({
      ok: true,
      cadence: {
        before: [7, 3],
        after: [1, 7, 14],
        every: 7,
        stopAfterDays: null,
      },
    });
    expect(
      cadenceOfDraft({
        ...WEEKLY,
        repeat: false,
        stop: 'days',
        stopAfterDays: 'x',
      }),
    ).toEqual({
      ok: true,
      cadence: { before: [3], after: [7], every: null, stopAfterDays: null },
    });
    expect(cadenceOfDraft({ ...WEEKLY, stop: 'days', stopAfterDays: '60' })).toMatchObject({
      ok: true,
      cadence: { stopAfterDays: 60 },
    });
  });

  it('names the field whose text is not whole days', () => {
    expect(cadenceOfDraft({ ...WEEKLY, after: '7, -1' })).toMatchObject({
      ok: false,
      field: 'after',
    });
    expect(cadenceOfDraft({ ...WEEKLY, before: 'three' })).toMatchObject({
      ok: false,
      field: 'before',
    });
    expect(cadenceOfDraft({ ...WEEKLY, every: '' })).toMatchObject({
      ok: false,
      field: 'every',
    });
    expect(cadenceOfDraft({ ...WEEKLY, stop: 'days', stopAfterDays: '' })).toMatchObject({
      ok: false,
      field: 'stopAfterDays',
    });
  });

  it('treats the same days in another order or spacing as unchanged', () => {
    expect(sameDraft({ ...WEEKLY, before: '7, 3' }, { ...WEEKLY, before: '3,7' })).toBe(true);
    expect(sameDraft(WEEKLY, { ...WEEKLY, every: '14' })).toBe(false);
    expect(sameDraft(WEEKLY, { ...WEEKLY, repeat: false })).toBe(false);
  });

  it('reads a summary as a sentence', () => {
    expect(asSentence('3 days before, then every week until paid')).toBe(
      '3 days before, then every week until paid.',
    );
    expect(asSentence('')).toBe('');
  });
});

describe('wc-reminder-settings', () => {
  it('shows the summary and the sample dates, then how the cadence goes on', async () => {
    const el = await mount();
    expect(q(el, '[data-summary]')?.textContent?.trim()).toBe(
      '3 days before, 7 days after, then every week until paid.',
    );
    const rows = [...(el.shadowRoot?.querySelectorAll('[data-sample-dates] li') ?? [])].map((li) =>
      li.textContent?.replace(/\s+/g, ' ').trim(),
    );
    expect(rows).toEqual([
      'Jan 12, 2027 3 days before due',
      'Jan 22, 2027 7 days after due',
      'Jan 29, 2027 14 days after due',
      'Then every week until paid',
    ]);
  });

  it('reports a flip of the switch and stays where it is told', async () => {
    const el = await mount({ enabled: false });
    const seen = events<NcRemindersSwitchDetail>(el, 'nc-reminders-switch');
    const row = q<WcSwitchRow>(el, 'wc-switch-row')!;
    row.dispatchEvent(
      new CustomEvent('nc-switch-change', {
        detail: { checked: true },
        bubbles: true,
        composed: true,
      }),
    );
    await el.updateComplete;
    expect(seen).toEqual([{ enabled: true }]);
    expect(row.checked).toBe(false);
  });

  it('reports each edit as the whole draft', async () => {
    const el = await mount();
    const seen = events<NcCadenceDraftDetail>(el, 'nc-cadence-draft');
    const after = q<HTMLInputElement>(el, '[data-after]')!;
    after.value = '7, 14';
    after.dispatchEvent(new Event('input', { bubbles: true, composed: true }));
    expect(seen.at(-1)?.draft).toEqual({ ...WEEKLY, after: '7, 14' });

    const repeat = q<HTMLInputElement>(el, '[data-repeat]')!;
    repeat.checked = false;
    repeat.dispatchEvent(new Event('change', { bubbles: true, composed: true }));
    expect(seen.at(-1)?.draft.repeat).toBe(false);
  });

  it('asks for the stop days only when the stop is a number of days', async () => {
    const el = await mount();
    expect(q(el, '[data-stop-days]')).toBeNull();
    el.draft = { ...WEEKLY, stop: 'days', stopAfterDays: '60' };
    await el.updateComplete;
    expect(q<HTMLInputElement>(el, '[data-stop-days]')?.value).toBe('60');
    el.draft = { ...WEEKLY, repeat: false, stop: 'days' };
    await el.updateComplete;
    expect(q(el, '[data-every]')).toBeNull();
    expect(q(el, '[data-stop]')).toBeNull();
  });

  it('reports a new sample due date', async () => {
    const el = await mount();
    const seen = events<NcCadenceSampleDueDetail>(el, 'nc-cadence-sample-due');
    const due = q<HTMLInputElement>(el, '[data-sample-due]')!;
    due.value = '2027-03-01';
    due.dispatchEvent(new Event('change', { bubbles: true, composed: true }));
    expect(seen).toEqual([{ due: '2027-03-01' }]);
  });

  it('puts a refusal under the field it is about', async () => {
    const el = await mount({
      dirty: true,
      error: '7 days after the due date is listed twice.',
      errorField: 'after',
    });
    expect(q(el, '[data-field-error="after"]')?.textContent).toContain('listed twice');
    // In the field's hint, which the field's input is described by.
    const after = q(el, '[data-after]')!;
    expect(q(el, '[data-field-error="after"]')?.closest('[slot="hint"]')?.parentElement).toBe(
      after,
    );
    expect(q(el, '[data-error]')).toBeNull();
    expect(q<HTMLButtonElement>(el, '[data-save]')?.disabled).toBe(true);

    el.errorField = '';
    await el.updateComplete;
    expect(q(el, '[data-error]')?.textContent).toContain('listed twice');
  });

  it('offers save and discard for a change, and save for a cadence not yet in the books', async () => {
    const el = await mount({ source: 'books' });
    expect(q<HTMLButtonElement>(el, '[data-save]')?.disabled).toBe(true);
    expect(q(el, '[data-discard]')).toBeNull();

    el.dirty = true;
    await el.updateComplete;
    const saves = events(el, 'nc-cadence-save');
    const discards = events(el, 'nc-cadence-discard');
    q<HTMLButtonElement>(el, '[data-save]')!.click();
    q<HTMLButtonElement>(el, '[data-discard]')!.click();
    expect(saves).toHaveLength(1);
    expect(discards).toHaveLength(1);

    const fresh = await mount({ source: 'default', isDefault: true });
    expect(q<HTMLButtonElement>(fresh, '[data-save]')?.disabled).toBe(false);
    expect(q(fresh, '[data-default]')).toBeNull();
    expect(q(fresh, '[data-source="default"]')).not.toBeNull();
  });

  it('offers the default when the cadence is not it', async () => {
    const el = await mount({ isDefault: false });
    const seen = events(el, 'nc-cadence-default');
    q<HTMLButtonElement>(el, '[data-default]')!.click();
    expect(seen).toHaveLength(1);
  });

  it('shows everything and lets nothing change when read-only', async () => {
    const el = await mount({ readonly: true, enabled: true });
    expect(q(el, '[data-readonly]')?.textContent).toContain('Only an admin');
    expect(q<WcSwitchRow>(el, 'wc-switch-row')?.disabled).toBe(true);
    for (const selector of ['[data-before]', '[data-after]', '[data-every]', '[data-repeat]']) {
      expect((q(el, selector) as HTMLInputElement | null)?.disabled, selector).toBe(true);
    }
    expect(q(el, '[data-save]')).toBeNull();
    expect(q(el, '[data-sample-dates]')).not.toBeNull();
  });

  it('never tells anyone to run a command', async () => {
    for (const source of ['books', 'default', 'settings'] as const) {
      const el = await mount({ source });
      expect(el.shadowRoot?.textContent ?? '').not.toContain('nigel ');
    }
  });

  it('announces the summary as it changes without making the date field a live region', async () => {
    const el = await mount();
    expect(q(el, '[data-summary]')?.getAttribute('aria-live')).toBe('polite');
    expect(q(el, '[aria-live] wa-input')).toBeNull();
  });
});

describePreviewA11y(preview);
