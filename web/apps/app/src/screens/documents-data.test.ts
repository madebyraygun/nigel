import { describe, it, expect } from 'vitest';

import {
  DOCUMENT_SEND_STEP_LABELS,
  DOCUMENT_STATUS_FILTERS,
  documentListParams,
  documentSendStepViews,
  documentTableRows,
  carriedOverCcs,
  latestSentVersion,
  recipientContacts,
  previewRequestFrom,
  previewRecipientNotes,
  isRecipientAddress,
  sendRequestFrom,
  timelineVersions,
} from './documents-data.js';
import { ApiError } from '../api/index.js';
import { DOCUMENT_SEND_STEPS } from '../api/types.js';
import type {
  ClientDetail,
  DocumentDetail,
  DocumentListRow,
  DocumentVersionDetail,
} from '../api/types.js';

function version(overrides: Partial<DocumentVersionDetail>): DocumentVersionDetail {
  return {
    id: 1,
    documentId: 7,
    number: 1,
    checksum: `sha256:${'a'.repeat(64)}`,
    sentAt: null,
    createdAt: '2026-10-01T09:00:00Z',
    recipients: [],
    signatures: [],
    changeRequests: [],
    fileMissing: false,
    executedChecksum: null,
    executedPublicChecksum: null,
    emailGreeting: null,
    ...overrides,
  };
}

function detail(versions: DocumentVersionDetail[]): DocumentDetail {
  return {
    id: 7,
    clientId: 2,
    kindId: 1,
    kind: 'Proposal',
    title: 'Website refresh',
    declinedAt: null,
    declineNote: null,
    withdrawnAt: null,
    createdAt: '2026-10-01T09:00:00Z',
    updatedAt: '2026-10-02T09:00:00Z',
    status: 'sent',
    clientName: 'Cedar Systems',
    versions,
    canEdit: false,
    canReplace: false,
    canSend: false,
    canRevise: true,
    canAccept: true,
    canRequestChanges: true,
    canDecline: true,
    canCountersign: false,
    canWithdraw: true,
    canRepublishSigningRecord: false,
  };
}

describe('DOCUMENT_STATUS_FILTERS', () => {
  it('offers all and the seven statuses', () => {
    expect(DOCUMENT_STATUS_FILTERS.map((f) => f.value)).toEqual([
      'all',
      'draft',
      'sent',
      'changes_requested',
      'accepted',
      'declined',
      'executed',
      'withdrawn',
    ]);
    expect(DOCUMENT_STATUS_FILTERS[3]?.label).toBe('Changes requested');
  });
});

describe('documentListParams', () => {
  it('omits an absent or all filter', () => {
    expect(documentListParams(new URLSearchParams('status=all'))).toEqual({});
    expect(documentListParams(new URLSearchParams(''))).toEqual({});
  });

  it('passes a known status, a client id and a kind', () => {
    expect(
      documentListParams(new URLSearchParams('status=sent&clientId=4&kind=Proposal')),
    ).toEqual({ status: 'sent', clientId: 4, kind: 'Proposal' });
  });

  it('drops an unknown status and a bad client id', () => {
    expect(documentListParams(new URLSearchParams('status=bogus&clientId=x'))).toEqual({});
  });
});

describe('documentTableRows', () => {
  it('maps a list row and links to the detail route', () => {
    const row: DocumentListRow = {
      id: 7,
      title: 'Website refresh',
      kind: 'Proposal',
      clientId: 2,
      clientName: null,
      status: 'draft',
      latestVersion: 3,
      sentAt: null,
      updatedAt: '2026-10-02T09:00:00Z',
    };
    expect(documentTableRows([row])).toEqual([
      {
        id: 7,
        title: 'Website refresh',
        kind: 'Proposal',
        status: 'draft',
        clientName: null,
        version: 3,
        updatedAt: '2026-10-02T09:00:00Z',
        href: '#/documents?id=7',
      },
    ]);
  });
});

describe('timelineVersions', () => {
  const signer = { id: 1, versionId: 2, role: 'signer' as const, name: 'Pat Example', email: 'pat@cedar.test', position: 0, pageUrl: null };

  it('puts each reminder in the history with who it went to', () => {
    const v1 = version({
      id: 1,
      number: 1,
      sentAt: '2026-10-05',
      recipients: [signer],
      reminders: [
        { id: 1, versionId: 1, role: 'signer', name: 'Pat Example', email: 'pat@cedar.test', sentAt: '2026-10-12' },
        { id: 2, versionId: 1, role: 'cc', name: 'Lee Example', email: 'lee@cedar.test', sentAt: '2026-10-12' },
      ],
    });
    const [timeline] = timelineVersions(detail([v1]));
    expect(timeline.events).toEqual([
      expect.objectContaining({
        kind: 'reminder',
        recipientRole: 'signer',
        name: 'Pat Example',
        at: '2026-10-12',
      }),
      expect.objectContaining({
        kind: 'reminder',
        recipientRole: 'cc',
        name: 'Lee Example',
        at: '2026-10-12',
      }),
    ]);
  });

  it('reads a version with no reminders field, from an older server, as none', () => {
    const v1 = version({ id: 1, number: 1, recipients: [signer] });
    delete (v1 as { reminders?: unknown }).reminders;
    const [timeline] = timelineVersions(detail([v1]));
    expect(timeline.events).toEqual([]);
  });

  it('lists versions newest first with events in time order', () => {
    const v2 = version({
      id: 2,
      number: 2,
      sentAt: '2026-10-03T09:00:00Z',
      recipients: [signer],
      changeRequests: [
        {
          id: 1,
          versionId: 2,
          recipientId: 1,
          name: 'Pat Example',
          email: 'pat@cedar.test',
          method: 'online',
          requestedAt: '2026-10-04T09:00:00Z',
          note: 'Please swap <b>section 2</b> & 3',
          ip: '203.0.113.9',
          userAgent: 'TestAgent',
          checksum: 'sha256:x',
        },
      ],
      signatures: [
        {
          id: 1,
          versionId: 2,
          recipientId: null,
          role: 'countersign',
          name: 'Sam Example',
          email: null,
          method: 'manual',
          signedAt: '2026-10-06T09:00:00Z',
          typedName: 'Sam Example',
          title: null,
          ip: null,
          userAgent: null,
          checksum: 'sha256:x',
        },
        {
          id: 2,
          versionId: 2,
          recipientId: 1,
          role: 'client',
          name: 'Pat Example',
          email: 'pat@cedar.test',
          method: 'online',
          signedAt: '2026-10-05T09:00:00Z',
          typedName: 'Pat Example',
          title: null,
          ip: '203.0.113.9',
          userAgent: 'TestAgent',
          checksum: 'sha256:x',
        },
      ],
    });
    const views = timelineVersions(detail([version({ id: 1, number: 1 }), v2]));

    expect(views.map((v) => v.number)).toEqual([2, 1]);
    expect(views[0]?.recipients).toEqual([
      { role: 'signer', name: 'Pat Example', email: 'pat@cedar.test' },
    ]);
    expect(views[0]?.events.map((e) => [e.kind, e.role, e.at])).toEqual([
      ['change_request', null, '2026-10-04T09:00:00Z'],
      ['signature', 'client', '2026-10-05T09:00:00Z'],
      ['signature', 'countersign', '2026-10-06T09:00:00Z'],
    ]);
    expect(views[0]?.events[0]?.note).toBe('Please swap <b>section 2</b> & 3');
    expect(views[0]?.events[1]?.typedName).toBe('Pat Example');
    expect(views[0]?.events[1]?.note).toBeNull();
  });
});

describe('recipientContacts', () => {
  it('keeps name, email and billing flag', () => {
    const client = {
      contacts: [
        { id: 1, clientId: 2, name: 'Pat Example', email: 'pat@cedar.test', title: 'CEO', isBilling: true, position: 0 },
        { id: 2, clientId: 2, name: null, email: 'ops@cedar.test', title: null, isBilling: false, position: 1 },
      ],
    } as ClientDetail;
    expect(recipientContacts(client)).toEqual([
      { name: 'Pat Example', email: 'pat@cedar.test', isBilling: true },
      { name: null, email: 'ops@cedar.test', isBilling: false },
    ]);
  });
});

describe('sendRequestFrom', () => {
  it('trims every name and address', () => {
    expect(
      sendRequestFrom({
        signer: { name: ' Pat Example ', email: ' pat@cedar.test ' },
        collaborators: [{ name: ' Sam Example', email: 'sam@cedar.test ' }],
        cc: [{ name: ' Alex Example ', email: ' alex@cedar.test' }],
      }),
    ).toEqual({
      signer: { name: 'Pat Example', email: 'pat@cedar.test' },
      collaborators: [{ name: 'Sam Example', email: 'sam@cedar.test' }],
      cc: [{ name: 'Alex Example', email: 'alex@cedar.test' }],
    });
  });
});

describe('documentSendStepViews', () => {
  it('labels every step in order', () => {
    expect(Object.keys(DOCUMENT_SEND_STEP_LABELS)).toEqual([...DOCUMENT_SEND_STEPS]);
  });

  it('shows the first step running and the rest pending while sending', () => {
    const views = documentSendStepViews({ running: true });
    expect(views.map((v) => v.state)).toEqual([
      'running',
      ...Array(DOCUMENT_SEND_STEPS.length - 1).fill('pending'),
    ]);
    expect(views[0]).toMatchObject({ step: 'config', label: DOCUMENT_SEND_STEP_LABELS.config });
  });

  it('marks a result’s steps with their outcome', () => {
    const views = documentSendStepViews({
      running: false,
      result: {
        document: detail([]),
        steps: DOCUMENT_SEND_STEPS.map((step) => ({ step, outcome: 'ok' as const })),
        links: [],
        configWarnings: [],
        warnings: [],
      },
    });
    expect(views.every((v) => v.state === 'ok')).toBe(true);
  });

  it('marks completed steps ok and the failed one failed', () => {
    const error = new ApiError({
      code: 'upstream_failed',
      rawCode: 'upstream_failed',
      message: 'mailgun 500',
      status: 502,
      details: { step: 'email', completed: ['config', 'load', 'render', 'freeze', 'publish', 'manifest'] },
    });
    const states = documentSendStepViews({ running: false, error }).map((v) => v.state);
    expect(states).toEqual(['ok', 'ok', 'ok', 'ok', 'ok', 'ok', 'failed', 'pending', 'pending']);
  });
});

describe('latestSentVersion', () => {
  it('returns the highest-numbered sent version', () => {
    const d = detail([
      version({ id: 1, number: 1, sentAt: '2026-10-02T09:00:00Z' }),
      version({ id: 2, number: 2, sentAt: '2026-10-03T09:00:00Z' }),
      version({ id: 3, number: 3, sentAt: null }),
    ]);
    expect(latestSentVersion(d)?.number).toBe(2);
  });

  it('is null when nothing was sent', () => {
    expect(latestSentVersion(detail([version({})]))).toBeNull();
  });
});

describe('carriedOverCcs', () => {
  it('takes the CCs of the latest sent version, not of a newer draft', () => {
    const alex = {
      id: 1,
      versionId: 1,
      role: 'cc' as const,
      name: 'Alex Example',
      email: 'alex@cedar.test',
      position: 0,
      pageUrl: null,
    };
    const d = detail([
      version({ id: 1, number: 1, sentAt: '2026-10-02T09:00:00Z', ccs: [alex] }),
      version({ id: 2, number: 2, sentAt: null, ccs: [] }),
    ]);
    expect(carriedOverCcs(d)).toEqual([{ name: 'Alex Example', email: 'alex@cedar.test' }]);
    expect(carriedOverCcs(detail([version({})]))).toEqual([]);
  });
});

describe('previewRequestFrom', () => {
  it('sends the recipients that are ready and the greeting', () => {
    expect(
      previewRequestFrom(
        {
          signer: { name: ' Pat Example ', email: 'pat@cedar.test' },
          collaborators: [
            { name: 'Sam Example', email: 'sam@cedar.test' },
            { name: 'Half typed', email: 'half@' },
          ],
          cc: [
            { name: 'Alex Example', email: 'alex@cedar.test' },
            { name: '', email: 'lee@' },
          ],
        },
        '',
      ),
    ).toEqual({
      signer: { name: 'Pat Example', email: 'pat@cedar.test' },
      collaborators: [{ name: 'Sam Example', email: 'sam@cedar.test' }],
      cc: [{ name: 'Alex Example', email: 'alex@cedar.test' }],
      greeting: '',
    });
  });

  it('leaves out a signer still being typed, and a greeting nobody has set', () => {
    expect(
      previewRequestFrom(
        { signer: { name: '', email: 'pat@cedar.test' }, collaborators: [], cc: [] },
        undefined,
      ),
    ).toEqual({ collaborators: [], cc: [] });
  });
});

describe('isRecipientAddress', () => {
  it('needs a dot in the domain, as the server does', () => {
    expect(isRecipientAddress('pat@globex.test')).toBe(true);
    expect(isRecipientAddress('pat@globex')).toBe(false);
    expect(isRecipientAddress('@globex.test')).toBe(false);
    expect(isRecipientAddress('pat@@globex.test')).toBe(false);
    expect(isRecipientAddress('pat @globex.test')).toBe(false);
  });
});

describe('previewRecipientNotes', () => {
  it('says nothing when every row is ready', () => {
    expect(
      previewRecipientNotes({
        signer: { name: 'Pat Example', email: 'pat@initech.test' },
        collaborators: [{ name: 'Sam Example', email: 'sam@initech.test' }],
        cc: [],
      }),
    ).toEqual([]);
  });

  it('counts the rows left out and names the default signer standing in', () => {
    expect(
      previewRecipientNotes({
        signer: { name: 'Pat Example', email: 'pat@initech' },
        collaborators: [
          { name: 'Sam Example', email: 'sam@initech.test' },
          { name: 'Half typed', email: 'half@' },
        ],
        cc: [],
      }),
    ).toEqual([
      'The signer row is incomplete, so the preview uses the default signer.',
      'The preview leaves out 1 incomplete recipient.',
    ]);
  });

  it('says recipients for more than one', () => {
    expect(
      previewRecipientNotes({
        signer: { name: 'Pat Example', email: 'pat@initech.test' },
        collaborators: [
          { name: '', email: '' },
          { name: 'Half typed', email: 'half@acme' },
        ],
        cc: [],
      }),
    ).toEqual(['The preview leaves out 2 incomplete recipients.']);
  });
});

describe('timelineVersions message', () => {
  it('carries the greeting each version was sent with', () => {
    const detail = {
      versions: [version({ number: 1, emailGreeting: 'Here it is.' }), version({ number: 2 })],
    } as DocumentDetail;
    expect(timelineVersions(detail).map((v) => v.message)).toEqual([null, 'Here it is.']);
  });
});
