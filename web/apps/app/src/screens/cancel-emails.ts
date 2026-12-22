import type { CancelAddressee, CancellationEmails } from '../api/types.js';

function address(person: CancelAddressee): string {
  return person.name ? `${person.name} <${person.email}>` : person.email;
}

/**
 * What a void or a withdrawal says about its emails: who was emailed, as a
 * sentence for a toast, and a warning for each person who was not, worded as
 * `nigel` prints them.
 */
export function cancellationReport(emails: CancellationEmails | undefined): {
  emailed: string | null;
  warnings: string[];
} {
  if (!emails) return { emailed: null, warnings: [] };
  if (emails.skipped) return { emailed: 'No email was sent, as asked.', warnings: [] };
  const emailed =
    emails.emailed.length > 0 ? `Emailed ${emails.emailed.map(address).join(', ')}.` : null;
  const warnings = [
    ...emails.notEmailed.map(
      (missed) =>
        `${address(missed)} was not emailed (${missed.reason}). Let them know yourself.`,
    ),
    ...emails.notes,
  ];
  return { emailed, warnings };
}
