import type { EmailTemplate } from '../api/types.js';

const shared = [
  { name: 'greeting', description: 'Your greeting from Letterhead.', required: false, inSubject: false },
  { name: 'signOff', description: 'Your email sign-off from Letterhead.', required: false, inSubject: false },
  { name: 'firstName', description: "The recipient's first name.", required: false, inSubject: true },
  { name: 'companyName', description: 'Your business name.', required: false, inSubject: true },
];

/** Two of the emails `GET /api/settings/emails` lists, both at their defaults. */
export function emailTemplatesFixture(): EmailTemplate[] {
  return [
    {
      key: 'invoice',
      label: 'Invoice',
      description: 'Carries each invoice, sent by hand or on a schedule, with the PDF attached.',
      edited: false,
      subject: 'Invoice #${invoiceNumber} from ${companyName}',
      body: '${greeting}\n\n${subject}\n\nPay now: ${payLink}\n\n${signOff}',
      defaultSubject: 'Invoice #${invoiceNumber} from ${companyName}',
      defaultBody: '${greeting}\n\n${subject}\n\nPay now: ${payLink}\n\n${signOff}',
      placeholders: [
        ...shared,
        { name: 'invoiceNumber', description: 'The invoice number.', required: false, inSubject: true },
        { name: 'payLink', description: 'The link to the invoice page.', required: true, inSubject: true },
      ],
    },
    {
      key: 'reminder',
      label: 'Payment reminder',
      description: 'Reminds a client of an unpaid invoice, before the due date or after it.',
      edited: false,
      subject: 'Reminder: invoice ${invoiceNumber}',
      body: '${greeting}\n\n${dueSummary}\n\nPay now: ${payLink}\n\n${signOff}',
      defaultSubject: 'Reminder: invoice ${invoiceNumber}',
      defaultBody: '${greeting}\n\n${dueSummary}\n\nPay now: ${payLink}\n\n${signOff}',
      placeholders: [
        ...shared,
        { name: 'dueStatus', description: '“due in 3 days” or “2 days overdue”.', required: false, inSubject: true },
        { name: 'payLink', description: 'The link to the invoice page.', required: true, inSubject: true },
      ],
    },
  ];
}
