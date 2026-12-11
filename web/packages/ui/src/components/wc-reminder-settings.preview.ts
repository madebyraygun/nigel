import { html } from 'lit';
import './wc-reminder-settings.js';
import type { Preview } from '../../preview/types.js';
import type { CadenceDraft, CadenceSample } from './reminder-cadence.js';

const width = 'width:min(720px, calc(100vw - 32px));';

const WEEKLY: CadenceDraft = {
  before: '3',
  after: '7',
  repeat: true,
  every: '7',
  stop: 'paid',
  stopAfterDays: '',
};

const WEEKLY_SAMPLE: CadenceSample = {
  due: '2027-01-15',
  dates: [
    { offsetDays: -3, date: '2027-01-12' },
    { offsetDays: 7, date: '2027-01-22' },
    { offsetDays: 14, date: '2027-01-29' },
    { offsetDays: 21, date: '2027-02-05' },
    { offsetDays: 28, date: '2027-02-12' },
  ],
  then: 'every week until paid',
};

const CAPPED: CadenceDraft = {
  before: '7, 3',
  after: '1, 7',
  repeat: true,
  every: '14',
  stop: 'days',
  stopAfterDays: '60',
};

const CAPPED_SAMPLE: CadenceSample = {
  due: '2027-01-15',
  dates: [
    { offsetDays: -7, date: '2027-01-08' },
    { offsetDays: -3, date: '2027-01-12' },
    { offsetDays: 1, date: '2027-01-16' },
    { offsetDays: 7, date: '2027-01-22' },
    { offsetDays: 21, date: '2027-02-05' },
    { offsetDays: 35, date: '2027-02-19' },
    { offsetDays: 49, date: '2027-03-05' },
  ],
  then: null,
};

const DEFAULT_SUMMARY = '3 days before, 7 days after, then every week until paid';

const preview: Preview = {
  id: 'wc-reminder-settings',
  title: 'Reminder Settings',
  group: 'Forms',
  description:
    "Settings → Reminders: the books' switch for payment reminders, the cadence editor, and the dates a sample invoice would be reminded on. Controlled: the screen owns the draft and every call.",
  layout: 'stack',
  states: [
    {
      name: 'default cadence, off',
      render: () =>
        html`<div style=${width}>
          <wc-reminder-settings
            .draft=${WEEKLY}
            summary=${DEFAULT_SUMMARY}
            .sample=${WEEKLY_SAMPLE}
            sample-due="2027-01-15"
            source="default"
            is-default
          ></wc-reminder-settings>
        </div>`,
    },
    {
      name: 'on, edited with a stop',
      render: () =>
        html`<div style=${width}>
          <wc-reminder-settings
            enabled
            dirty
            .draft=${CAPPED}
            summary="7 and 3 days before, 1 and 7 days after, then every 2 weeks until 60 days overdue"
            .sample=${CAPPED_SAMPLE}
            sample-due="2027-01-15"
          ></wc-reminder-settings>
        </div>`,
    },
    {
      name: 'refused',
      render: () =>
        html`<div style=${width}>
          <wc-reminder-settings
            enabled
            dirty
            .draft=${{ ...WEEKLY, after: '7, 7' }}
            sample-due="2027-01-15"
            error="7 days after the due date is listed twice."
            error-field="after"
          ></wc-reminder-settings>
        </div>`,
    },
    {
      name: 'from settings.json',
      render: () =>
        html`<div style=${width}>
          <wc-reminder-settings
            enabled
            .draft=${{ ...WEEKLY, before: '5', after: '10', repeat: false }}
            summary="5 days before and 10 days after, and no more after that"
            .sample=${{
              due: '2027-01-15',
              dates: [
                { offsetDays: -5, date: '2027-01-10' },
                { offsetDays: 10, date: '2027-01-25' },
              ],
              then: null,
            }}
            sample-due="2027-01-15"
            source="settings"
          ></wc-reminder-settings>
        </div>`,
    },
    {
      name: 'saving',
      render: () =>
        html`<div style=${width}>
          <wc-reminder-settings
            enabled
            dirty
            busy="save"
            .draft=${WEEKLY}
            summary=${DEFAULT_SUMMARY}
            .sample=${WEEKLY_SAMPLE}
            sample-due="2027-01-15"
          ></wc-reminder-settings>
        </div>`,
    },
    {
      name: 'read-only',
      render: () =>
        html`<div style=${width}>
          <wc-reminder-settings
            enabled
            readonly
            .draft=${WEEKLY}
            summary=${DEFAULT_SUMMARY}
            .sample=${WEEKLY_SAMPLE}
            sample-due="2027-01-15"
          ></wc-reminder-settings>
        </div>`,
    },
  ],
};

export default preview;
