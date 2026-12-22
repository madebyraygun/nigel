import { describe, it, expect } from 'vitest';
import { cancellationReport, cancelRequest } from './cancel-emails.js';

describe('cancellationReport', () => {
  it('names who was emailed and warns for who was not', () => {
    expect(
      cancellationReport({
        emailed: [{ role: 'signer', name: 'Pat Example', email: 'pat@cedar.test' }],
        notEmailed: [
          { role: 'cc', name: null, email: 'ops@cedar.test', reason: 'mailgun 500', unconfirmed: false },
          {
            role: 'cc',
            name: 'Lee Example',
            email: 'lee@cedar.test',
            reason: 'operation timed out',
            unconfirmed: true,
          },
        ],
        skipped: false,
        notes: [],
      }),
    ).toEqual({
      emailed: 'Emailed Pat Example <pat@cedar.test>.',
      warnings: [
        'ops@cedar.test was not emailed (mailgun 500). Let them know yourself.',
        "It is not confirmed that Lee Example <lee@cedar.test> was emailed (operation timed out). Mailgun's log says whether it went; if it did not, let them know yourself.",
      ],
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

describe('cancelRequest', () => {
  const pat = { role: 'to', name: 'Pat Example', email: 'pat@acme.test' };

  it('emails the list it showed, by name, with the note', () => {
    expect(cancelRequest({ email: true, note: 'A corrected invoice will follow.' }, [pat])).toEqual({
      email: true,
      expected: ['pat@acme.test'],
      note: 'A corrected invoice will follow.',
    });
  });

  it('asks for no email when told to', () => {
    expect(cancelRequest({ email: false, note: '' }, [pat])).toEqual({ email: false });
  });

  it('says nothing about email when it showed nobody, but still sends that it showed nobody', () => {
    expect(cancelRequest({ email: false, note: '' }, [])).toEqual({ expected: [] });
    expect(cancelRequest({ email: false, note: 'x' }, [])).toEqual({ expected: [], note: 'x' });
  });
});
