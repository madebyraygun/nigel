import { describe, it, expect, afterEach, vi } from 'vitest';
import './settings-emails.js';
import { PREVIEW_DEBOUNCE_MS, type NigelSettingsEmails } from './settings-emails.js';
import { ApiError } from '../api/index.js';
import { FakeApiClient } from '../__mocks__/fake-api-client.js';
import type { WcEmailTemplates } from '@nigel/ui';

async function settle(el: HTMLElement & { updateComplete: Promise<unknown> }): Promise<void> {
  for (let i = 0; i < 3; i += 1) {
    await new Promise((r) => setTimeout(r, 0));
    await el.updateComplete;
  }
}

async function mount(client = new FakeApiClient()) {
  const el = document.createElement('nigel-settings-emails') as NigelSettingsEmails;
  el.client = client;
  document.body.appendChild(el);
  await settle(el);
  return { el, client };
}

const editor = (el: NigelSettingsEmails) =>
  el.shadowRoot!.querySelector('wc-email-templates') as WcEmailTemplates;

async function emit(el: NigelSettingsEmails, name: string, detail?: unknown) {
  editor(el).dispatchEvent(new CustomEvent(name, { detail, bubbles: true, composed: true }));
  await settle(el);
}

async function answerConfirm(answer: boolean): Promise<void> {
  const ui = await import('@nigel/ui');
  vi.spyOn(ui, 'confirmDialog').mockResolvedValue(answer);
}

async function previewSettles(el: NigelSettingsEmails) {
  await new Promise((r) => setTimeout(r, PREVIEW_DEBOUNCE_MS + 20));
  await settle(el);
}

afterEach(() => {
  document.body.innerHTML = '';
  vi.restoreAllMocks();
});

describe('Settings → Emails', () => {
  it('lists the emails and opens one with its saved text and a preview', async () => {
    const { el, client } = await mount();
    expect(client.calls).toContain('getEmailTemplates');
    expect(editor(el).emails.map((e) => e.key)).toEqual(['invoice', 'reminder']);

    await emit(el, 'nc-email-select', { key: 'reminder' });
    await previewSettles(el);
    expect(editor(el).selected).toBe('reminder');
    expect(editor(el).draft?.subject).toBe('Reminder: invoice ${invoiceNumber}');
    expect(editor(el).preview[0]?.subject).toBe('Reminder: invoice 1001');
    expect(editor(el).linkPlaceholders).toEqual(['[link created when sent]']);
  });

  it('rebuilds the preview from the draft as it is typed, and saves it', async () => {
    const { el, client } = await mount();
    await emit(el, 'nc-email-select', { key: 'reminder' });
    const draft = { subject: 'Invoice ${invoiceNumber} is ${dueStatus}', body: 'Hi ${firstName}: ${payLink}' };
    const dirty: boolean[] = [];
    el.addEventListener('nc-email-dirty', (e) => dirty.push(e.detail.dirty));
    await emit(el, 'nc-email-draft', draft);
    expect(el.dirty).toBe(true);
    await previewSettles(el);
    expect(editor(el).preview.map((e) => [e.label, e.subject])).toEqual([
      ['3 days before the due date', 'Invoice 1001 is due in 3 days'],
      ['3 days overdue', 'Invoice 1001 is 3 days overdue'],
    ]);
    expect(editor(el).preview[1]?.body).toBe('Hi Pat: [link created when sent]');

    await emit(el, 'nc-email-save');
    expect(client.calls).toContain('saveEmailTemplate:reminder');
    expect(el.dirty).toBe(false);
    expect(dirty).toEqual([true, false]);
    expect(editor(el).emails.find((e) => e.key === 'reminder')?.edited).toBe(true);
  });

  it('shows a refused save and keeps the draft', async () => {
    const client = new FakeApiClient();
    client.emailTemplateSaveError = new ApiError({
      code: 'greeting_invalid',
      rawCode: 'greeting_invalid',
      status: 422,
      message: 'The payment reminder body must include ${payLink}, or the email would go out without its link.',
    });
    const { el } = await mount(client);
    await emit(el, 'nc-email-select', { key: 'reminder' });
    await emit(el, 'nc-email-draft', { subject: 'x', body: 'no link' });
    await emit(el, 'nc-email-save');
    expect(editor(el).error).toContain('${payLink}');
    expect(editor(el).errorField).toBe('');
    expect(editor(el).draft?.body).toBe('no link');
    expect(el.dirty).toBe(true);
  });

  it('ties a refused save to the field the server named, and clears it on the next edit', async () => {
    const client = new FakeApiClient();
    client.emailTemplateSaveError = new ApiError({
      code: 'greeting_invalid',
      rawCode: 'greeting_invalid',
      status: 422,
      message: 'The payment reminder subject cannot hold a control character, such as a tab.',
      details: { field: 'subject', controlCharacter: true },
    });
    const { el } = await mount(client);
    await emit(el, 'nc-email-select', { key: 'reminder' });
    await emit(el, 'nc-email-draft', { subject: 'Bad\tsubject', body: '${payLink}' });
    await emit(el, 'nc-email-save');
    expect(editor(el).errorField).toBe('subject');
    await emit(el, 'nc-email-draft', { subject: 'Better', body: '${payLink}' });
    expect(editor(el).error).toBe('');
    expect(editor(el).errorField).toBe('');
  });

  it('lists a broken template with its problem beside the others, and keeps it editable', async () => {
    const client = new FakeApiClient();
    client.emailTemplates = client.emailTemplates.map((t) =>
      t.key === 'reminder'
        ? { ...t, edited: true, body: 'Please pay.', problem: 'The body must include ${payLink}.' }
        : t,
    );
    const { el } = await mount(client);
    expect(el.shadowRoot!.querySelector('[data-load-error]')).toBeNull();
    expect(editor(el).emails.find((e) => e.key === 'reminder')?.problem).toContain('${payLink}');
    await emit(el, 'nc-email-select', { key: 'reminder' });
    expect(editor(el).draft?.body).toBe('Please pay.');
  });

  it('shows a read-only user the templates and never asks for a preview', async () => {
    const client = new FakeApiClient();
    const el = document.createElement('nigel-settings-emails') as NigelSettingsEmails;
    el.client = client;
    el.readonly = true;
    document.body.appendChild(el);
    await settle(el);
    expect(editor(el).readonly).toBe(true);
    await emit(el, 'nc-email-select', { key: 'invoice' });
    await previewSettles(el);
    expect(editor(el).selected).toBe('invoice');
    expect(client.calls.some((c) => c.startsWith('previewEmailTemplate'))).toBe(false);
  });

  it('resets to the default after asking', async () => {
    const { el, client } = await mount();
    await client.saveEmailTemplate('invoice', { subject: 'Bill ${invoiceNumber}', body: '${payLink}' });
    await emit(el, 'nc-email-select', { key: 'invoice' });
    await answerConfirm(true);
    await emit(el, 'nc-email-reset');
    expect(client.calls).toContain('resetEmailTemplate:invoice');
    const invoice = editor(el).emails.find((e) => e.key === 'invoice')!;
    expect(invoice.edited).toBe(false);
    expect(editor(el).draft?.subject).toBe(invoice.defaultSubject);
  });

  it('sends a test to the operator alone and says so', async () => {
    const { el, client } = await mount();
    await emit(el, 'nc-email-select', { key: 'invoice' });
    await emit(el, 'nc-email-test');
    expect(client.sentTests).toEqual([
      {
        key: 'invoice',
        to: 'owner@initech.example',
        draft: expect.objectContaining({ subject: 'Invoice #${invoiceNumber} from ${companyName}' }),
      },
    ]);
    expect(editor(el).notice).toBe('Test sent to owner@initech.example. No client received it.');
  });

  it('asks before throwing away unsaved changes', async () => {
    const { el } = await mount();
    await emit(el, 'nc-email-select', { key: 'invoice' });
    await emit(el, 'nc-email-draft', { subject: 'Changed', body: '${payLink}' });
    await answerConfirm(false);
    await emit(el, 'nc-email-close');
    expect(editor(el).selected).toBe('invoice');
    vi.restoreAllMocks();
    await answerConfirm(true);
    await emit(el, 'nc-email-close');
    expect(editor(el).selected).toBe('');
    expect(el.dirty).toBe(false);
  });

  it('offers a retry when the list cannot load', async () => {
    const client = new FakeApiClient();
    client.emailTemplatesLoadError = new Error('down');
    const { el } = await mount(client);
    expect(el.shadowRoot!.querySelector('[data-load-error]')?.textContent).toBe(
      'Could not load the emails.',
    );
  });
});
