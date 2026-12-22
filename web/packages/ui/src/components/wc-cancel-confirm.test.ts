import { describe, it, expect, afterEach } from 'vitest';
import './wc-cancel-confirm.js';
import { cancelConfirmDialog, WcCancelConfirm } from './wc-cancel-confirm.js';
import type { CancelConfirmOptions } from './wc-cancel-confirm.js';
import { describePreviewA11y } from '../../preview/axe-suite.js';
import { describeControlsAdoption } from '../../preview/controls-suite.js';
import preview from './wc-cancel-confirm.preview.js';

const options = (overrides: Partial<CancelConfirmOptions> = {}): CancelConfirmOptions => ({
  heading: 'Void invoice #1248?',
  message: 'Void is permanent.',
  recipients: [
    { name: 'Pat Example', email: 'pat@acme.test', role: 'to' },
    { name: null, email: 'ops@acme.test', role: 'cc' },
  ],
  confirmLabel: 'Void and email',
  withoutEmailLabel: 'Void without email',
  aloneLabel: 'Void invoice',
  ...overrides,
});

async function opened(overrides: Partial<CancelConfirmOptions> = {}) {
  const promise = cancelConfirmDialog(options(overrides));
  const el = document.querySelector('wc-cancel-confirm') as WcCancelConfirm;
  await el.updateComplete;
  return { promise, el };
}

const find = (el: WcCancelConfirm, sel: string) =>
  el.shadowRoot?.querySelector<HTMLElement>(sel) ?? null;

describe('wc-cancel-confirm', () => {
  afterEach(() => {
    document.body.innerHTML = '';
  });

  it('names everyone it will email before anything is done', async () => {
    const { promise, el } = await opened();
    const items = [...(el.shadowRoot?.querySelectorAll('[data-recipients] li') ?? [])].map(
      (li) => li.textContent?.replace(/\s+/g, ' ').trim(),
    );
    expect(items).toEqual(['Pat Example <pat@acme.test> (to)', 'ops@acme.test (cc)']);
    expect(find(el, '[data-confirm]')?.textContent?.trim()).toBe('Void and email');
    find(el, '[data-cancel]')?.click();
    await expect(promise).resolves.toBeNull();
    expect(document.querySelector('wc-cancel-confirm')).toBeNull();
  });

  it('confirms with the email and the note the operator typed', async () => {
    const { promise, el } = await opened();
    const note = find(el, '[data-note]') as HTMLTextAreaElement;
    note.value = '  A corrected invoice will follow. ';
    note.dispatchEvent(new Event('input'));
    find(el, '[data-confirm]')?.click();
    await expect(promise).resolves.toEqual({
      email: true,
      note: 'A corrected invoice will follow.',
    });
  });

  it('puts cancelling without email one button away', async () => {
    const { promise, el } = await opened();
    find(el, '[data-without-email]')?.click();
    await expect(promise).resolves.toEqual({ email: false, note: '' });
  });

  it('shows how the email opens and every caution', async () => {
    const { el } = await opened({
      opening: 'Hi <their first name>,',
      cautions: ['Stripe could not be checked.'],
    });
    expect(find(el, '[data-opening]')?.textContent?.replace(/\s+/g, ' ').trim()).toBe(
      'The email opens: Hi <their first name>,',
    );
    expect(find(el, '[data-cautions]')?.getAttribute('message')).toBe(
      'Stripe could not be checked.',
    );
  });

  it('says a template leaves the note out only once a note is typed', async () => {
    const { el } = await opened({ noteCaution: 'Your saved email has no ${note}.' });
    expect(find(el, '[data-note-caution]')).toBeNull();
    const note = find(el, '[data-note]') as HTMLTextAreaElement;
    note.value = 'A corrected invoice will follow.';
    note.dispatchEvent(new Event('input'));
    await el.updateComplete;
    expect(find(el, '[data-note-caution]')?.getAttribute('message')).toBe(
      'Your saved email has no ${note}.',
    );
  });

  it('shows the caution over a guessed list', async () => {
    const { el } = await opened({ caution: 'These are the contacts today.' });
    expect(find(el, '[data-caution]')?.getAttribute('message')).toBe(
      'These are the contacts today.',
    );
  });

  it('with nobody to email says why, offers one button and confirms without email', async () => {
    const { promise, el } = await opened({
      recipients: [],
      nobody: 'Nobody will be emailed: it was never sent.',
    });
    expect(find(el, '[data-nobody]')?.textContent).toBe(
      'Nobody will be emailed: it was never sent.',
    );
    expect(find(el, '[data-without-email]')).toBeNull();
    expect(find(el, '[data-note]')).toBeNull();
    expect(find(el, '[data-confirm]')?.textContent?.trim()).toBe('Void invoice');
    find(el, '[data-confirm]')?.click();
    await expect(promise).resolves.toEqual({ email: false, note: '' });
  });

  it('treats a dialog dismissal as a cancel', async () => {
    const { promise, el } = await opened();
    find(el, 'wa-dialog')?.dispatchEvent(new CustomEvent('wa-hide'));
    await expect(promise).resolves.toBeNull();
  });
});

describePreviewA11y(preview);

describeControlsAdoption(WcCancelConfirm, 'wa-dialog::part(body)');
