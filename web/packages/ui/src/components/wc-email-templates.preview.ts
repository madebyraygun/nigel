import { html } from 'lit';
import './wc-email-templates.js';
import {
  EMAIL_TEMPLATES,
  EMAIL_TEMPLATES_BROKEN,
  REMINDER_PREVIEW,
} from './wc-email-templates.fixtures.js';
import type { Preview } from '../../preview/types.js';

const width = 'width:min(720px, calc(100vw - 32px));';
const reminder = EMAIL_TEMPLATES[1]!;
const draft = { subject: reminder.subject, body: reminder.body };
const LINK = ['[link created when sent]'];

const preview: Preview = {
  id: 'wc-email-templates',
  title: 'Email templates',
  group: 'Settings',
  description:
    'Settings → Emails: every email a client receives, marked Default or Edited, and the editor for one with its placeholders and a live preview.',
  layout: 'stack',
  states: [
    {
      name: 'list',
      render: () =>
        html`<div style=${width}>
          <wc-email-templates .emails=${EMAIL_TEMPLATES}></wc-email-templates>
        </div>`,
    },
    {
      name: 'editing',
      render: () =>
        html`<div style=${width}>
          <wc-email-templates
            .emails=${EMAIL_TEMPLATES}
            selected="reminder"
            .draft=${draft}
            .preview=${REMINDER_PREVIEW}
            .linkPlaceholders=${LINK}
          ></wc-email-templates>
        </div>`,
    },
    {
      name: 'refused',
      render: () =>
        html`<div style=${width}>
          <wc-email-templates
            .emails=${EMAIL_TEMPLATES}
            selected="reminder"
            .draft=${{ subject: draft.subject, body: 'Hi ${frstName}' }}
            preview-error="Unknown placeholder \${frstName}."
            error="The payment reminder body must include \${payLink}, or the email would go out without its link."
            error-field="body"
          ></wc-email-templates>
        </div>`,
    },
    {
      name: 'test-sent',
      render: () =>
        html`<div style=${width}>
          <wc-email-templates
            .emails=${EMAIL_TEMPLATES}
            selected="reminder"
            .draft=${draft}
            .preview=${REMINDER_PREVIEW}
            .linkPlaceholders=${LINK}
            notice="Test sent to owner@initech.example. No client received it."
          ></wc-email-templates>
        </div>`,
    },
    {
      name: 'saving',
      render: () =>
        html`<div style=${width}>
          <wc-email-templates
            .emails=${EMAIL_TEMPLATES}
            selected="reminder"
            .draft=${{ ...draft, subject: 'Overdue: ${invoiceNumber}' }}
            .preview=${REMINDER_PREVIEW}
            .linkPlaceholders=${LINK}
            preview-loading
            busy="save"
          ></wc-email-templates>
        </div>`,
    },
    {
      name: 'needs-attention',
      render: () =>
        html`<div style=${width}>
          <wc-email-templates .emails=${EMAIL_TEMPLATES_BROKEN}></wc-email-templates>
        </div>`,
    },
    {
      name: 'needs-attention-editing',
      render: () =>
        html`<div style=${width}>
          <wc-email-templates
            .emails=${EMAIL_TEMPLATES_BROKEN}
            selected="reminder"
            .draft=${{ subject: reminder.subject, body: 'Please pay ${amountDue}.' }}
            preview-error="The payment reminder body must include \${payLink}."
          ></wc-email-templates>
        </div>`,
    },
    {
      name: 'read-only',
      render: () =>
        html`<div style=${width}>
          <wc-email-templates
            readonly
            .emails=${EMAIL_TEMPLATES}
            selected="reminder"
            .draft=${draft}
          ></wc-email-templates>
        </div>`,
    },
  ],
};

export default preview;
