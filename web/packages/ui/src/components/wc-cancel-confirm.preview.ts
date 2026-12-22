import { html } from 'lit';
import './wc-cancel-confirm.js';
import type { CancelRecipient } from './wc-cancel-confirm.js';
import type { Preview } from '../../preview/types.js';

const document: CancelRecipient[] = [
  { name: 'Pat Example', email: 'pat@cedar.test', role: 'signer' },
  { name: 'Sam Example', email: 'sam@cedar.test', role: 'collaborator' },
  { name: 'Lee Example', email: 'lee@cedar.test', role: 'cc' },
];

const invoice: CancelRecipient[] = [
  { name: 'Pat Example', email: 'pat@acme.test', role: 'to' },
  { name: null, email: 'accounts-payable@acme.test', role: 'cc' },
];

const preview: Preview = {
  id: 'wc-cancel-confirm',
  title: 'Cancel confirm',
  group: 'Overlays',
  description:
    'The confirmation for a withdraw or a void: names everyone who will be emailed, takes an optional line for the email, and puts cancelling without email one button away.',
  layout: 'stack',
  states: [
    {
      name: 'withdraw',
      render: () =>
        html`<wc-cancel-confirm
          open
          heading="Withdraw document #4?"
          message="Its pages are replaced with a withdrawn notice. This cannot be undone."
          .recipients=${document}
          opening="Hi <their first name>,"
          confirm-label="Withdraw and email"
          without-email-label="Withdraw without email"
          alone-label="Withdraw document"
        ></wc-cancel-confirm>`,
    },
    {
      name: 'void-guessed',
      render: () =>
        html`<wc-cancel-confirm
          open
          heading="Void invoice #1248?"
          message="Void is permanent. A void invoice can never be sent or paid."
          .recipients=${invoice}
          caution="Nigel has no record of who this invoice was emailed to, because it was sent before Nigel kept one. These are the client's contacts today: check them before you confirm, or skip the email."
          confirm-label="Void and email"
          without-email-label="Void without email"
          alone-label="Void invoice"
        ></wc-cancel-confirm>`,
    },
    {
      name: 'void-unchecked-payments',
      render: () =>
        html`<wc-cancel-confirm
          open
          heading="Void invoice #1250?"
          message="Void is permanent. A void invoice can never be sent or paid."
          .recipients=${invoice.slice(0, 1)}
          .cautions=${[
            'Stripe could not be checked for a payment against this invoice (stripe_secret_key is not configured). If the client has already paid, voiding it leaves that payment unrecorded, and the email will not say that nothing is owed.',
          ]}
          opening="Hi <their first name>,"
          note-caution="Your saved “Invoice voided” email has no \${note}, so the note will not be in it. Add it in Settings → Emails or with \`nigel email set\`."
          confirm-label="Void and email"
          without-email-label="Void without email"
          alone-label="Void invoice"
        ></wc-cancel-confirm>`,
    },
    {
      name: 'nobody',
      render: () =>
        html`<wc-cancel-confirm
          open
          heading="Void invoice #1249?"
          message="Void is permanent. A void invoice can never be sent or paid."
          nobody="Nobody will be emailed: it was never sent."
          confirm-label="Void and email"
          without-email-label="Void without email"
          alone-label="Void invoice"
        ></wc-cancel-confirm>`,
    },
  ],
};

export default preview;
