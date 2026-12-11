import { html } from 'lit';
import './wc-invoice-reminders.js';
import type { PendingReminderRow, ReminderHistoryRow } from './wc-invoice-reminders.js';
import type { Preview } from '../../preview/types.js';

const width = 'width:min(560px, calc(100vw - 32px));';

// An invoice due 2026-08-14 on a cadence that does not repeat.
const allPending: PendingReminderRow[] = [
  { offsetDays: -3, dueOn: '2026-08-11' },
  { offsetDays: 1, dueOn: '2026-08-15' },
  { offsetDays: 7, dueOn: '2026-08-21' },
  { offsetDays: 14, dueOn: '2026-08-28' },
  { offsetDays: 30, dueOn: '2026-09-13' },
];

// The same invoice on the default cadence: the next few repeats, then a line.
const weekly: PendingReminderRow[] = [
  { offsetDays: 14, dueOn: '2026-08-28' },
  { offsetDays: 21, dueOn: '2026-09-04' },
  { offsetDays: 28, dueOn: '2026-09-11' },
];

const sentSoFar: ReminderHistoryRow[] = [
  { offsetDays: -3, decidedOn: '2026-08-11', outcome: 'sent' },
  { offsetDays: 1, decidedOn: '2026-08-22', outcome: 'superseded' },
  { offsetDays: 7, decidedOn: '2026-08-22', outcome: 'sent' },
];

const complete: ReminderHistoryRow[] = [
  ...sentSoFar,
  { offsetDays: 14, decidedOn: '2026-08-28', outcome: 'sent' },
  { offsetDays: 30, decidedOn: '2026-09-13', outcome: 'sent' },
];

const preview: Preview = {
  id: 'wc-invoice-reminders',
  title: 'Invoice reminders',
  group: 'Invoicing',
  description:
    'One invoice’s payment reminders: the switch that takes it out of the cadence, what has been sent and what is still to come.',
  layout: 'stack',
  states: [
    {
      name: 'none-sent-yet',
      render: () =>
        html`<div style=${width}>
          <wc-invoice-reminders
            enabled
            as-of="2026-08-01"
            .pending=${allPending}
          ></wc-invoice-reminders>
        </div>`,
    },
    {
      name: 'repeating',
      render: () =>
        html`<div style=${width}>
          <wc-invoice-reminders
            enabled
            as-of="2026-08-23"
            .history=${sentSoFar.filter((row) => row.offsetDays !== 1)}
            .pending=${weekly}
            .then=${'every week until paid'}
          ></wc-invoice-reminders>
        </div>`,
    },
    {
      name: 'sent-and-pending',
      render: () =>
        html`<div style=${width}>
          <wc-invoice-reminders
            enabled
            as-of="2026-08-23"
            .history=${sentSoFar}
            .pending=${allPending.slice(3)}
          ></wc-invoice-reminders>
        </div>`,
    },
    {
      name: 'due-on-next-run',
      render: () =>
        html`<div style=${width}>
          <wc-invoice-reminders
            enabled
            as-of="2026-08-29"
            .history=${sentSoFar}
            .pending=${allPending.slice(3)}
          ></wc-invoice-reminders>
        </div>`,
    },
    {
      name: 'cadence-complete',
      render: () =>
        html`<div style=${width}>
          <wc-invoice-reminders
            enabled
            as-of="2026-10-01"
            .history=${complete}
          ></wc-invoice-reminders>
        </div>`,
    },
    {
      name: 'switch-off',
      render: () =>
        html`<div style=${width}>
          <wc-invoice-reminders
            as-of="2026-08-23"
            .stopped=${'invoice_off'}
            .history=${sentSoFar}
          ></wc-invoice-reminders>
        </div>`,
    },
    {
      name: 'no-reminders',
      render: () =>
        html`<div style=${width}>
          <wc-invoice-reminders
            enabled
            as-of="2026-08-01"
            .stopped=${'draft'}
          ></wc-invoice-reminders>
        </div>`,
    },
    {
      name: 'off-for-the-installation',
      render: () =>
        html`<div style=${width}>
          <wc-invoice-reminders
            enabled
            as-of="2026-08-23"
            can-turn-on
            .stopped=${'global_off'}
          ></wc-invoice-reminders>
        </div>`,
    },
    {
      name: 'finished',
      render: () =>
        html`<div style=${width}>
          <wc-invoice-reminders
            enabled
            as-of="2026-12-12"
            .history=${sentSoFar}
            .stopped=${'finished'}
          ></wc-invoice-reminders>
        </div>`,
    },
    {
      name: 'paid',
      render: () =>
        html`<div style=${width}>
          <wc-invoice-reminders
            enabled
            as-of="2026-08-23"
            .stopped=${'paid'}
            .history=${sentSoFar}
          ></wc-invoice-reminders>
        </div>`,
    },
    {
      name: 'not-sent-from-nigel',
      render: () =>
        html`<div style=${width}>
          <wc-invoice-reminders
            enabled
            as-of="2026-08-23"
            .stopped=${'no_payment_link'}
          ></wc-invoice-reminders>
        </div>`,
    },
    {
      name: 'saving',
      render: () =>
        html`<div style=${width}>
          <wc-invoice-reminders
            enabled
            busy
            as-of="2026-08-23"
            .history=${sentSoFar}
            .pending=${allPending.slice(3)}
          ></wc-invoice-reminders>
        </div>`,
    },
  ],
};

export default preview;
