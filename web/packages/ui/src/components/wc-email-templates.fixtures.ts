import type { EmailTemplateItem } from './wc-email-templates.js';
import type { EmailPreviewView } from './wc-email-preview.js';

const shared = [
  {
    name: 'greeting',
    description: 'Your greeting from Letterhead, or nothing when it is empty.',
    required: false,
    inSubject: false,
  },
  {
    name: 'signOff',
    description: 'Your email sign-off from Letterhead, or nothing when it is empty.',
    required: false,
    inSubject: false,
  },
  {
    name: 'firstName',
    description: "The recipient's first name, or the client's name when there is none.",
    required: false,
    inSubject: true,
  },
  { name: 'companyName', description: 'Your business name from Letterhead.', required: false, inSubject: true },
];

/** Three of the emails as `GET /api/settings/emails` lists them, one edited. */
export const EMAIL_TEMPLATES: EmailTemplateItem[] = [
  {
    key: 'invoice',
    label: 'Invoice',
    description: 'Carries each invoice, sent by hand or on a schedule, with the PDF attached.',
    edited: false,
    subject: 'Invoice #${invoiceNumber} from ${companyName}',
    body: '${greeting}\n\n${subject}\n\n${invoiceDetails}\n\n${lineItems}\n\n${totals}\n\nPay now: ${payLink}\n\nThe invoice is also attached as a PDF.\n\n${signOff}',
    defaultSubject: 'Invoice #${invoiceNumber} from ${companyName}',
    defaultBody:
      '${greeting}\n\n${subject}\n\n${invoiceDetails}\n\n${lineItems}\n\n${totals}\n\nPay now: ${payLink}\n\nThe invoice is also attached as a PDF.\n\n${signOff}',
    placeholders: [
      ...shared,
      { name: 'invoiceNumber', description: 'The invoice number.', required: false, inSubject: true },
      {
        name: 'payLink',
        description: 'The link to the invoice page, where the client pays.',
        required: true,
        inSubject: true,
      },
    ],
  },
  {
    key: 'reminder',
    label: 'Payment reminder',
    description: 'Reminds a client of an unpaid invoice, before the due date or after it.',
    edited: true,
    subject: 'Invoice ${invoiceNumber} is ${dueStatus}',
    body: 'Hi ${firstName}, a quick note that invoice ${invoiceNumber} is ${dueStatus}.\n\nPay: ${payLink}\n\n${signOff}',
    defaultSubject: 'Reminder: invoice ${invoiceNumber}',
    defaultBody:
      "${greeting}\n\n${dueSummary}\n\nAmount outstanding: ${amountDue}\n\nPay now: ${payLink}\n\nIf you've already paid, please ignore this.\n\n${signOff}",
    placeholders: [
      ...shared,
      {
        name: 'dueStatus',
        description: '“due in 3 days”, “due today” or “2 days overdue”.',
        required: false,
        inSubject: true,
      },
      {
        name: 'payLink',
        description: 'The link to the invoice page, where the client pays.',
        required: true,
        inSubject: true,
      },
    ],
  },
  {
    key: 'signed',
    label: 'Signed copy',
    description: 'Sends every recipient the signed copy once the document is fully signed.',
    edited: false,
    subject: 'Signed: ${documentTitle} for ${companyName}',
    body: '${greeting}\n\nThis document is now fully signed; ${attached}.\n\n${documentTitle} (version ${version})\n${signedBy}\n${documentLink}\n\n${signOff}',
    defaultSubject: 'Signed: ${documentTitle} for ${companyName}',
    defaultBody:
      '${greeting}\n\nThis document is now fully signed; ${attached}.\n\n${documentTitle} (version ${version})\n${signedBy}\n${documentLink}\n\n${signOff}',
    placeholders: shared,
  },
];

/** The edited reminder, filled from the sample record at both stages. */
export const REMINDER_PREVIEW: EmailPreviewView[] = [
  {
    label: '3 days before the due date',
    role: 'client',
    to: 'Pat Example <pat@cedar.example>',
    cc: [],
    subject: 'Invoice 1001 is due in 3 days',
    body: 'Hi Pat, a quick note that invoice 1001 is due in 3 days.\n\nPay: [link created when sent]\n\nThanks,\nInitech',
    attachments: [],
  },
  {
    label: '3 days overdue',
    role: 'client',
    to: 'Pat Example <pat@cedar.example>',
    cc: [],
    subject: 'Invoice 1001 is 3 days overdue',
    body: 'Hi Pat, a quick note that invoice 1001 is 3 days overdue.\n\nPay: [link created when sent]\n\nThanks,\nInitech',
    attachments: [],
  },
];

/** The list with the reminder's saved template broken. */
export const EMAIL_TEMPLATES_BROKEN: EmailTemplateItem[] = EMAIL_TEMPLATES.map((email) =>
  email.key === 'reminder'
    ? {
        ...email,
        edited: true,
        body: 'Please pay ${amountDue}.',
        problem:
          'The saved payment reminder email template: The payment reminder body must include ${payLink}, or the email would go out without its link. Until it is fixed or reset, no payment reminder is sent.',
      }
    : email,
);
