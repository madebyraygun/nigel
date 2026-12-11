import { describe, it, expect, afterEach } from 'vitest';
import './wc-invoice-reminders.js';
import {
  reminderOffsetLabel,
  reminderStatusLine,
  type NcRemindersChangeDetail,
  type PendingReminderRow,
  type ReminderHistoryRow,
  type WcInvoiceReminders,
} from './wc-invoice-reminders.js';
import type { WcSwitchRow } from './wc-switch-row.js';
import { describePreviewA11y } from '../../preview/axe-suite.js';
import preview from './wc-invoice-reminders.preview.js';

const HISTORY: ReminderHistoryRow[] = [
  { offsetDays: -3, decidedOn: '2026-08-11', outcome: 'sent' },
  { offsetDays: 1, decidedOn: '2026-08-22', outcome: 'superseded' },
  { offsetDays: 7, decidedOn: '2026-08-22', outcome: 'sent' },
];

const PENDING: PendingReminderRow[] = [
  { offsetDays: 14, dueOn: '2026-08-28' },
  { offsetDays: 30, dueOn: '2026-09-13' },
];

async function mount(props: Partial<WcInvoiceReminders> = {}): Promise<WcInvoiceReminders> {
  const el = document.createElement('wc-invoice-reminders');
  Object.assign(el, { enabled: true, asOf: '2026-08-23' }, props);
  document.body.appendChild(el);
  await el.updateComplete;
  return el;
}

const switchRow = (el: WcInvoiceReminders) =>
  el.shadowRoot?.querySelector('wc-switch-row') as WcSwitchRow;

const cells = (el: WcInvoiceReminders, selector: string) =>
  [...(el.shadowRoot?.querySelectorAll(selector) ?? [])].map((row) =>
    [...row.querySelectorAll('td')].map((cell) => cell.textContent?.trim()),
  );

describe('reminderOffsetLabel', () => {
  it('reads an offset as a distance from the due date', () => {
    expect(reminderOffsetLabel(-3)).toBe('3 days before due');
    expect(reminderOffsetLabel(-1)).toBe('1 day before due');
    expect(reminderOffsetLabel(0)).toBe('On the due date');
    expect(reminderOffsetLabel(1)).toBe('1 day after due');
    expect(reminderOffsetLabel(30)).toBe('30 days after due');
  });
});

describe('reminderStatusLine', () => {
  it('names the next reminder when one is scheduled', () => {
    expect(reminderStatusLine(null, PENDING, '2026-08-23')).toBe(
      'The next reminder goes out Aug 28, 2026.',
    );
  });

  it('says the next run sends one that has come due', () => {
    expect(reminderStatusLine(null, PENDING, '2026-08-28')).toBe(
      'The next reminder goes out on the next run.',
    );
  });

  it('says so when the cadence is finished', () => {
    expect(reminderStatusLine(null, [], '2026-10-01')).toBe(
      'Every reminder in the cadence has been dealt with.',
    );
  });

  it('has a sentence for every reason the server stops reminders', () => {
    for (const reason of [
      'void',
      'paid',
      'draft',
      'no_due_date',
      'no_payment_link',
      'invoice_off',
      'global_off',
      'finished',
    ]) {
      const line = reminderStatusLine(reason, PENDING, '2026-08-23');
      expect(line, reason).not.toContain('Reminders are stopped (');
      expect(line, reason).not.toContain('next reminder');
    }
    expect(reminderStatusLine('global_off', [], '', true)).toContain('Settings → Reminders');
    expect(reminderStatusLine('global_off', [], '', true)).not.toContain('nigel');
  });

  it('says turning a finished invoice back on restarts it from the next step', () => {
    const line = reminderStatusLine('finished', [], '2026-12-12');
    expect(line).toContain('Turning its reminders on restarts them from the next step');
    expect(line).toContain('passed over');
  });

  it('tells only someone who can turn reminders on where to do it', async () => {
    expect(reminderStatusLine('global_off', [], '')).toBe('Reminders are off for these books.');
    const el = await mount({ stopped: 'global_off', canTurnOn: true });
    expect(switchRow(el).description).toContain('Turn them on in Settings → Reminders.');
  });

  it('shows a reason it does not know rather than hiding that reminders stopped', () => {
    expect(reminderStatusLine('on_hold', [], '')).toBe('Reminders are stopped (on_hold).');
  });
});

describe('wc-invoice-reminders', () => {
  afterEach(() => {
    document.body.innerHTML = '';
  });

  it('lists what was sent, then what is still to come', async () => {
    const el = await mount({ history: HISTORY, pending: PENDING });
    expect(cells(el, 'tr[data-history]')).toEqual([
      ['Aug 11, 2026', '3 days before due', 'Sent'],
      ['Aug 22, 2026', '1 day after due', 'Passed over'],
      ['Aug 22, 2026', '7 days after due', 'Sent'],
    ]);
    expect(cells(el, 'tr[data-pending]')).toEqual([
      ['Aug 28, 2026', '14 days after due', 'Scheduled'],
      ['Sep 13, 2026', '30 days after due', 'Scheduled'],
    ]);
  });

  it('says a reminder whose send was never confirmed is unconfirmed', async () => {
    const el = await mount({
      history: [{ offsetDays: 1, decidedOn: '2026-08-15', outcome: 'sending' }],
    });
    expect(cells(el, 'tr[data-history]')).toEqual([
      ['Aug 15, 2026', '1 day after due', 'Unconfirmed'],
    ]);
  });

  it('marks a pending reminder that has come due as going on the next run', async () => {
    const el = await mount({ pending: PENDING, asOf: '2026-08-28' });
    expect(cells(el, 'tr[data-pending]').map((row) => row[2])).toEqual(['Next run', 'Scheduled']);
  });

  it('says there are none when nothing was sent and nothing is pending', async () => {
    const el = await mount({ stopped: 'draft' });
    expect(el.shadowRoot?.querySelector('[data-empty]')?.textContent).toContain(
      'No reminders have been sent.',
    );
    expect(el.shadowRoot?.querySelector('table')).toBeNull();
  });

  it('keeps the history on show when the switch is off', async () => {
    const el = await mount({ enabled: false, stopped: 'invoice_off', history: HISTORY });
    expect(switchRow(el).checked).toBe(false);
    expect(switchRow(el).description).toContain(
      'Reminders are off for this invoice. It will not be chased.',
    );
    expect(switchRow(el).description).toContain('passed over');
    expect(cells(el, 'tr[data-history]')).toHaveLength(3);
  });

  it('asks for the flipped value under its own event and moves only when told', async () => {
    const el = await mount({ pending: PENDING });
    const seen: boolean[] = [];
    const leaked: Event[] = [];
    el.addEventListener('nc-reminders-change', (e) =>
      seen.push((e as CustomEvent<NcRemindersChangeDetail>).detail.enabled),
    );
    el.addEventListener('nc-switch-change', (e) => leaked.push(e));

    switchRow(el).dispatchEvent(
      new CustomEvent('nc-switch-change', {
        detail: { checked: false },
        bubbles: true,
        composed: true,
      }),
    );
    await el.updateComplete;

    expect(seen).toEqual([false]);
    expect(leaked).toEqual([]);
    expect(switchRow(el).checked).toBe(true);

    el.enabled = false;
    await el.updateComplete;
    expect(switchRow(el).checked).toBe(false);
  });

  it('says how a repeating cadence goes on after the rows it lists', async () => {
    const el = await mount({ pending: PENDING, then: 'every week until paid' });
    expect(cells(el, 'tr[data-then]')).toEqual([['', 'Then every week until paid']]);
    el.pending = [];
    await el.updateComplete;
    expect(el.shadowRoot?.querySelector('tr[data-then]')).toBeNull();
  });

  it('holds the switch while a write is in flight', async () => {
    const el = await mount({ busy: true });
    expect(switchRow(el).disabled).toBe(true);
  });
});

describePreviewA11y(preview);
