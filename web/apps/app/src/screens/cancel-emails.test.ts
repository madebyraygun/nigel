import { describe, it, expect } from 'vitest';
import { cancellationReport } from './cancel-emails.js';

describe('cancellationReport', () => {
  it('names who was emailed and warns for who was not', () => {
    expect(
      cancellationReport({
        emailed: [{ role: 'signer', name: 'Pat Example', email: 'pat@cedar.test' }],
        notEmailed: [
          { role: 'cc', name: null, email: 'ops@cedar.test', reason: 'mailgun 500' },
        ],
        skipped: false,
        notes: [],
      }),
    ).toEqual({
      emailed: 'Emailed Pat Example <pat@cedar.test>.',
      warnings: ['ops@cedar.test was not emailed (mailgun 500). Let them know yourself.'],
    });
  });

  it('says a skipped email was skipped, and a report with nobody says nothing', () => {
    expect(
      cancellationReport({ emailed: [], notEmailed: [], skipped: true, notes: [] }).emailed,
    ).toBe('No email was sent, as asked.');
    expect(
      cancellationReport({ emailed: [], notEmailed: [], skipped: false, notes: [] }),
    ).toEqual({ emailed: null, warnings: [] });
    expect(cancellationReport(undefined)).toEqual({ emailed: null, warnings: [] });
  });
});
