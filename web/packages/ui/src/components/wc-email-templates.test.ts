import { describe, it, expect, afterEach } from 'vitest';
import './wc-email-templates.js';
import {
  draftChanged,
  draftIsDefault,
  type NcEmailDraftDetail,
  type NcEmailSelectDetail,
  type WcEmailTemplates,
} from './wc-email-templates.js';
import { EMAIL_TEMPLATES, REMINDER_PREVIEW } from './wc-email-templates.fixtures.js';
import { describePreviewA11y } from '../../preview/axe-suite.js';
import preview from './wc-email-templates.preview.js';

async function mount(props: Partial<WcEmailTemplates> = {}): Promise<WcEmailTemplates> {
  const el = document.createElement('wc-email-templates');
  Object.assign(el, { emails: EMAIL_TEMPLATES }, props);
  document.body.appendChild(el);
  await el.updateComplete;
  return el;
}

const $ = <T extends Element = HTMLElement>(el: WcEmailTemplates, selector: string) =>
  el.shadowRoot!.querySelector(selector) as T;

const reminder = EMAIL_TEMPLATES[1]!;

afterEach(() => {
  document.body.innerHTML = '';
});

describe('wc-email-templates', () => {
  it('lists every email marked Default or Edited', async () => {
    const el = await mount();
    const rows = [...el.shadowRoot!.querySelectorAll('[data-email]')];
    expect(rows.map((r) => r.getAttribute('data-email'))).toEqual(['invoice', 'reminder', 'signed']);
    const states = rows.map((r) => r.querySelector('[data-state]')?.getAttribute('label'));
    expect(states).toEqual(['Default', 'Edited', 'Default']);
  });

  it('asks to edit the email whose button was pressed', async () => {
    const el = await mount();
    let picked = '';
    el.addEventListener('nc-email-select', (e: CustomEvent<NcEmailSelectDetail>) => {
      picked = e.detail.key;
    });
    el.shadowRoot!.querySelectorAll<HTMLElement>('[data-edit]')[2]!.click();
    expect(picked).toBe('signed');
  });

  it('edits the selected email and reports each keystroke as a draft', async () => {
    const el = await mount({
      selected: 'reminder',
      draft: { subject: reminder.subject, body: reminder.body },
      preview: REMINDER_PREVIEW,
    });
    expect($(el, '[data-editor]').getAttribute('data-editor')).toBe('reminder');
    const drafts: NcEmailDraftDetail[] = [];
    el.addEventListener('nc-email-draft', (e: CustomEvent<NcEmailDraftDetail>) => drafts.push(e.detail));
    const subject = $<HTMLInputElement>(el, '[data-subject]');
    subject.value = 'Overdue: ${invoiceNumber}';
    subject.dispatchEvent(new Event('input'));
    expect(drafts).toEqual([{ subject: 'Overdue: ${invoiceNumber}', body: reminder.body }]);
  });

  it('lists the placeholders and marks the required link', async () => {
    const el = await mount({
      selected: 'reminder',
      draft: { subject: reminder.subject, body: reminder.body },
    });
    const pay = $(el, '[data-placeholder="payLink"]');
    expect(pay.textContent).toBe('${payLink}');
    expect(pay.nextElementSibling?.textContent).toContain('Required.');
  });

  it('saves only a change and resets only what is not already the default', async () => {
    const invoice = EMAIL_TEMPLATES[0]!;
    const el = await mount({
      selected: 'invoice',
      draft: { subject: invoice.subject, body: invoice.body },
    });
    expect($<HTMLButtonElement>(el, '[data-save]').disabled).toBe(true);
    expect($<HTMLButtonElement>(el, '[data-reset]').disabled).toBe(true);
    el.draft = { subject: 'Bill ${invoiceNumber}', body: invoice.body };
    await el.updateComplete;
    expect($<HTMLButtonElement>(el, '[data-save]').disabled).toBe(false);
    expect($<HTMLButtonElement>(el, '[data-reset]').disabled).toBe(false);
    const events: string[] = [];
    for (const name of ['nc-email-save', 'nc-email-reset', 'nc-email-test', 'nc-email-close']) {
      el.addEventListener(name, () => events.push(name));
    }
    $(el, '[data-save]').click();
    $(el, '[data-test]').click();
    $(el, '[data-reset]').click();
    $(el, '[data-back]').click();
    expect(events).toEqual(['nc-email-save', 'nc-email-test', 'nc-email-reset', 'nc-email-close']);
  });

  it('shows a refusal and a notice', async () => {
    const el = await mount({
      selected: 'reminder',
      draft: { subject: reminder.subject, body: 'x' },
      error: 'The payment reminder body must include ${payLink}.',
      notice: 'Test sent to owner@initech.example.',
    });
    expect($(el, '[data-error]').textContent).toContain('${payLink}');
    expect($(el, '[data-notice]').getAttribute('message')).toContain('owner@initech.example');
  });
});

describe('draftChanged and draftIsDefault', () => {
  it('compare a draft with what is in effect and with the default', () => {
    expect(draftChanged(reminder, { subject: reminder.subject, body: reminder.body })).toBe(false);
    expect(draftChanged(reminder, { subject: 'x', body: reminder.body })).toBe(true);
    expect(draftIsDefault(reminder, { subject: reminder.defaultSubject, body: ` ${reminder.defaultBody}\n` })).toBe(
      true,
    );
    expect(draftIsDefault(reminder, { subject: reminder.subject, body: reminder.body })).toBe(false);
  });
});

describePreviewA11y(preview);
