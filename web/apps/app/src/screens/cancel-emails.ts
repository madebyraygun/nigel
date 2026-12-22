import { ApiError } from '../api/client.js';
import type { CancelAddressee, CancellationEmails, CancelRequest } from '../api/types.js';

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
    ...emails.notEmailed.map((missed) =>
      missed.unconfirmed
        ? `It is not confirmed that ${address(missed)} was emailed (${missed.reason}). Mailgun's log says whether it went; if it did not, let them know yourself.`
        : `${address(missed)} was not emailed (${missed.reason}). Let them know yourself.`,
    ),
    ...emails.notes,
  ];
  return { emailed, warnings };
}

/**
 * The request for what the operator chose in the confirmation. It always
 * sends the list it showed, so a list that has changed since, including a
 * draft sent while the dialog was open, is refused rather than emailed. When
 * it listed nobody it says nothing about email, so a draft is not reported as
 * skipped "as asked".
 */
export function cancelRequest(
  choice: { email: boolean; note: string },
  shown: CancelAddressee[],
): CancelRequest {
  const note = choice.note ? { note: choice.note } : {};
  if (shown.length === 0) return { expected: [], ...note };
  if (!choice.email) return { email: false };
  return { email: true, expected: shown.map((person) => person.email), ...note };
}

/** A withdrawal refused because its online responses could not be checked. */
/** The responses a refused withdrawal found but could not record. */
export function unrecordedResponses(error: unknown): string[] {
  if (!responsesUnchecked(error)) return [];
  const unrecorded = ((error as ApiError).details as { unrecorded?: unknown }).unrecorded;
  return Array.isArray(unrecorded) ? unrecorded.filter((l) => typeof l === 'string') : [];
}

export function responsesUnchecked(error: unknown): boolean {
  return (
    error instanceof ApiError &&
    error.status === 409 &&
    (error.details as { reason?: unknown } | undefined)?.reason === 'document_responses_unchecked'
  );
}
