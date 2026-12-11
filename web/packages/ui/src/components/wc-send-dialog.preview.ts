import { html } from 'lit';
import './wc-send-dialog.js';
import './wc-recipient-editor.js';
import './wc-email-preview.js';
import type { EmailPreviewView } from './wc-email-preview.js';
import type { SendStepView } from './wc-send-dialog.js';
import type { Preview } from '../../preview/types.js';
import type { RecipientEditorValue } from './wc-recipient-editor.js';

const LABELS: Record<string, string> = {
  config: 'Reading the invoicing settings',
  load: 'Loading the invoice',
  precheck: 'Checking the invoice can be sent',
  payment_link: 'Creating the Stripe payment link',
  render: 'Rendering the invoice',
  publish: 'Publishing to R2',
  email: 'Emailing the client',
  record: 'Recording the send',
};

const ORDER = Object.keys(LABELS);

function trace(done: string[], running?: string, failed?: string): SendStepView[] {
  return ORDER.map((step) => ({
    step,
    label: LABELS[step],
    state:
      step === failed
        ? 'failed'
        : step === running
          ? 'running'
          : done.includes(step)
            ? step === 'payment_link'
              ? 'reused'
              : 'ok'
            : 'pending',
  }));
}

const DOC_LABELS: Record<string, string> = {
  config: 'Reading the invoicing settings',
  load: 'Loading the document',
  render: 'Rendering the pages',
  freeze: 'Freezing the version',
  publish: 'Publishing the PDF and pages',
  manifest: 'Writing the manifest',
  email: 'Emailing each recipient',
  record: 'Marking it sent',
  cc: 'Emailing the people copied',
};

function docTrace(done: string[], running?: string, failed?: string): SendStepView[] {
  return Object.keys(DOC_LABELS).map((step) => ({
    step,
    label: DOC_LABELS[step],
    state:
      step === failed
        ? 'failed'
        : step === running
          ? 'running'
          : done.includes(step)
            ? 'ok'
            : 'pending',
  }));
}

const DOC_STEPS = Object.keys(DOC_LABELS);

const DOC_RECIPIENTS: RecipientEditorValue = {
  signer: { name: 'Pat Example', email: 'pat@cedar.test' },
  collaborators: [{ name: 'Sam Example', email: 'sam@cedar.test' }],
  cc: [],
};

const base = html`
  <wc-send-dialog
    open
    .number=${1251}
    .total=${1850}
    .recipient=${'ap@acme.test'}
    .publishHost=${'billing.example.com'}
    .subject=${'Invoice #1251 from Bluepeak'}
  ></wc-send-dialog>
`;

const PREVIEW_PAGE =
  '<h1>Invoice #1251</h1><p>Billed to: Acme Co</p><p><strong>Total: USD 1850.00</strong></p>';

const GREETING =
  'Thanks again for a great quarter. This covers the March retainer and the extra workshop day.';
const PAY = '[pay link created when sent]';
const LINK = '[link created when sent]';

const INVOICE_EMAIL: EmailPreviewView = {
  role: 'client',
  to: 'Acme Accounts <ap@acme.test>',
  subject: 'Invoice #1251 from Initech',
  body: [
    GREETING,
    'Invoice #1251 from Initech for USD 1850.00, due 2026-04-14.',
    `View and pay online: ${PAY}`,
    'The invoice PDF is attached.',
    'Thank you,\nInitech',
  ].join('\n\n'),
  attachments: ['Invoice-1251.pdf'],
};

function docEmail(role: 'signer' | 'collaborator', name: string, email: string): EmailPreviewView {
  return {
    role,
    to: `${name} <${email}>`,
    subject: 'Agreement: Cedar Systems services agreement from Initech',
    body: [
      `Hello ${name},`,
      'Here is the agreement we talked through on Tuesday.',
      'Initech has sent you \u201cCedar Systems services agreement\u201d to review.',
      `Your personal link: ${LINK}`,
      'The PDF is attached.',
    ].join('\n\n'),
    attachments: ['Cedar-Systems-services-agreement-v1.pdf'],
  };
}

const preview: Preview = {
  id: 'wc-send-dialog',
  title: 'Send dialog',
  group: 'Invoicing',
  description:
    'The confirmation, the step trace, and the outcome. The one dialog that survives its own request — a step trace has nowhere else to be rendered.',
  layout: 'stack',
  states: [
    { name: 'confirm', render: () => base },
    {
      name: 'document-confirm',
      render: () => html`
        <wc-send-dialog
          open
          mode="document"
          .documentTitle=${'Cedar Systems services agreement'}
          .recipientCount=${2}
          .publishHost=${'docs.example.com'}
        >
          <wc-recipient-editor
            slot="recipients"
            .value=${DOC_RECIPIENTS}
          ></wc-recipient-editor>
        </wc-send-dialog>
      `,
    },
    {
      name: 'document-confirm-single',
      render: () => html`
        <wc-send-dialog
          open
          mode="document"
          .documentTitle=${'Cedar Systems services agreement'}
          .recipientCount=${1}
          .publishHost=${'docs.example.com'}
        >
          <wc-recipient-editor
            slot="recipients"
            .value=${{ ...DOC_RECIPIENTS, collaborators: [] }}
          ></wc-recipient-editor>
        </wc-send-dialog>
      `,
    },
    {
      name: 'message-and-email-preview',
      render: () => html`
        <wc-send-dialog
          open
          number="1251"
          .total=${1850}
          .client=${'Acme Co'}
          .recipient=${'ap@acme.test'}
          .publishHost=${'billing.example.com'}
          .message=${GREETING}
        >
          <wc-email-preview
            slot="email-preview"
            .emails=${[INVOICE_EMAIL]}
            .linkPlaceholders=${[PAY]}
          ></wc-email-preview>
        </wc-send-dialog>
      `,
    },
    {
      name: 'message-loading',
      render: () => html`
        <wc-send-dialog
          open
          number="1251"
          .total=${1850}
          .client=${'Acme Co'}
          .recipient=${'ap@acme.test'}
          .messageLoading=${true}
        >
          <wc-email-preview slot="email-preview" loading></wc-email-preview>
        </wc-send-dialog>
      `,
    },
    {
      name: 'document-message-and-email-preview',
      render: () => html`
        <wc-send-dialog
          open
          mode="document"
          .documentTitle=${'Cedar Systems services agreement'}
          .recipientCount=${2}
          .publishHost=${'docs.example.com'}
          .message=${'Here is the agreement we talked through on Tuesday.'}
        >
          <wc-recipient-editor
            slot="recipients"
            .value=${DOC_RECIPIENTS}
          ></wc-recipient-editor>
          <wc-email-preview
            slot="email-preview"
            .emails=${[
              docEmail('signer', 'Pat Example', 'pat@cedar.test'),
              docEmail('collaborator', 'Sam Example', 'sam@cedar.test'),
            ]}
            .linkPlaceholders=${[LINK]}
          ></wc-email-preview>
        </wc-send-dialog>
      `,
    },
    {
      name: 'document-sending',
      render: () => html`
        <wc-send-dialog
          open
          mode="document"
          phase="sending"
          .documentTitle=${'Cedar Systems services agreement'}
          .recipientCount=${2}
          .steps=${docTrace(['config', 'load', 'render', 'freeze'], 'publish')}
        ></wc-send-dialog>
      `,
    },
    {
      name: 'document-sent',
      render: () => html`
        <wc-send-dialog
          open
          mode="document"
          phase="sent"
          .documentTitle=${'Cedar Systems services agreement'}
          .recipientCount=${2}
          .steps=${docTrace(DOC_STEPS)}
          .pageLinks=${[
            { label: 'Page 1', href: 'https://docs.example.com/d/abc123/1.html' },
            { label: 'Page 2', href: 'https://docs.example.com/d/abc123/2.html' },
          ]}
        ></wc-send-dialog>
      `,
    },
    {
      name: 'document-failed',
      render: () => html`
        <wc-send-dialog
          open
          mode="document"
          phase="failed"
          .documentTitle=${'Cedar Systems services agreement'}
          .recipientCount=${2}
          .steps=${docTrace(
            ['config', 'load', 'render', 'freeze', 'publish', 'manifest'],
            undefined,
            'email',
          )}
          .failure=${{
            headline: 'Not every recipient could be emailed.',
            message: 'mailgun 500: upstream timeout',
            note: 'The first recipient was already emailed. Check before sending again.',
            retryable: false,
          }}
        ></wc-send-dialog>
      `,
    },
    {
      name: 'confirm-with-preview',
      render: () => html`
        <wc-send-dialog
          open
          number="1251"
          .total=${1850}
          .client=${'Acme Co'}
          .recipient=${'ap@acme.test'}
          .publishHost=${'billing.example.com'}
          .subject=${'Invoice #1251 from Bluepeak LLC'}
          .pdfHref=${'#pdf'}
          .previewHtml=${PREVIEW_PAGE}
        ></wc-send-dialog>
      `,
    },
    {
      name: 'pdf as an action',
      render: () => html`
        <wc-send-dialog
          open
          number="1251"
          .total=${1850}
          .client=${'Acme Co'}
          .recipient=${'ap@acme.test'}
          .publishHost=${'billing.example.com'}
          .subject=${'Invoice #1251 from Bluepeak LLC'}
          .pdfTarget=${{ kind: 'action', run: async () => {} }}
          .previewHtml=${PREVIEW_PAGE}
        ></wc-send-dialog>
      `,
    },
    {
      name: 'preview-loading',
      render: () => html`
        <wc-send-dialog
          open
          number="1251"
          .total=${1850}
          .client=${'Acme Co'}
          .recipient=${'ap@acme.test'}
          .previewLoading=${true}
        ></wc-send-dialog>
      `,
    },
    {
      name: 'preview-failed',
      render: () => html`
        <wc-send-dialog
          open
          number="1251"
          .total=${1850}
          .client=${'Acme Co'}
          .recipient=${'ap@acme.test'}
          .previewError=${'Invoice template /books/templates/invoice.html is empty.'}
        ></wc-send-dialog>
      `,
    },
    {
      name: 'blocked-no-pdf',
      render: () => html`
        <wc-send-dialog
          open
          number="1251"
          .total=${1850}
          .client=${'Acme Co'}
          .recipient=${'ap@acme.test'}
          .previewHtml=${PREVIEW_PAGE}
          .pdfAvailable=${false}
          .blocked=${'This build cannot send — PDF support is not compiled in, and the invoice PDF is attached to the email.'}
        ></wc-send-dialog>
      `,
    },
    {
      name: 'config-caution',
      render: () => html`
        <wc-send-dialog
          open
          number="1251"
          .total=${1850}
          .client=${'Acme Co'}
          .recipient=${'ap@acme.test'}
          .previewHtml=${PREVIEW_PAGE}
          .configCautions=${[
            'public_base_url does not end in /i — Nigel writes objects under the i/ prefix, so published links will 404 unless that prefix is what this address serves.',
          ]}
        ></wc-send-dialog>
      `,
    },
    {
      name: 'blocked-no-email',
      render: () => html`
        <wc-send-dialog
          open
          .number=${1249}
          .total=${960}
          .recipient=${''}
          .blocked=${'Globex has no email address. Add one on the client before sending.'}
        ></wc-send-dialog>
      `,
    },
    {
      name: 'in-flight',
      render: () => html`
        <wc-send-dialog
          open
          phase="sending"
          .number=${1251}
          .total=${1850}
          .recipient=${'ap@acme.test'}
          .steps=${trace(['config', 'load', 'precheck', 'payment_link', 'render'], 'publish')}
        ></wc-send-dialog>
      `,
    },
    {
      // A step label wide enough to wrap in the dialog. The mark belongs on
      // the label's first line and in line with the single-line row above it.
      name: 'in-flight-wrapping-label',
      render: () => html`
        <wc-send-dialog
          open
          phase="sending"
          .number=${1251}
          .total=${1850}
          .recipient=${'ap@acme.test'}
          .steps=${[
            { step: 'config', label: LABELS.config, state: 'ok' },
            {
              step: 'publish',
              label:
                'Publishing the rendered invoice page and its PDF attachment to the configured R2 bucket',
              state: 'running',
            },
            { step: 'email', label: LABELS.email, state: 'pending' },
          ] satisfies SendStepView[]}
        ></wc-send-dialog>
      `,
    },
    {
      name: 'sent',
      render: () => html`
        <wc-send-dialog
          open
          phase="sent"
          .number=${1251}
          .total=${1850}
          .recipient=${'ap@acme.test'}
          .publicUrl=${'https://billing.example.com/i/aBc123XyZ/index.html'}
          .steps=${trace(ORDER)}
        ></wc-send-dialog>
      `,
    },
    {
      name: 'failed-at-publish',
      render: () => html`
        <wc-send-dialog
          open
          phase="failed"
          .number=${1251}
          .total=${1850}
          .recipient=${'ap@acme.test'}
          .steps=${trace(
            ['config', 'load', 'precheck', 'payment_link', 'render'],
            undefined,
            'publish',
          )}
          .failure=${{
            headline: 'Publishing the invoice page failed.',
            message: 'r2 403: SignatureDoesNotMatch',
            note: 'No email was sent, and invoice #1251 is still a draft.',
            retryable: true,
          }}
        ></wc-send-dialog>
      `,
    },
    {
      name: 'failed-not-configured',
      render: () => html`
        <wc-send-dialog
          open
          phase="failed"
          .number=${1251}
          .total=${1850}
          .recipient=${'ap@acme.test'}
          .steps=${trace([], undefined, 'config')}
          .failure=${{
            headline: 'Sending is not configured yet.',
            message: 'Sending needs r2_bucket, public_base_url, which are not set.',
            note: 'These are settings, not something this invoice can fix.',
            retryable: false,
            actionLabel: 'Open settings',
            actionHref: '#/settings',
          }}
        ></wc-send-dialog>
      `,
    },
    {
      name: 'failed-at-record',
      render: () => html`
        <wc-send-dialog
          open
          phase="failed"
          .number=${1251}
          .total=${1850}
          .recipient=${'ap@acme.test'}
          .steps=${trace(
            ['config', 'load', 'precheck', 'payment_link', 'render', 'publish', 'email'],
            undefined,
            'record',
          )}
          .failure=${{
            headline: 'The send could not be recorded.',
            message: 'database is locked',
            note: 'The invoice was emailed but Nigel could not record it. Run `nigel invoice show 1251` to check before sending again.',
            retryable: false,
          }}
        ></wc-send-dialog>
      `,
    },
  ],
};

export default preview;
