import { describe, it, expect, afterEach } from 'vitest';
import './wc-client-form.js';
import {
  EMPTY_CLIENT_FORM,
  validateClientForm,
  type ClientFormValue,
  type NcClientFormChangeDetail,
  WcClientForm,
} from './wc-client-form.js';
import { describePreviewA11y } from '../../preview/axe-suite.js';
import { describeControlsAdoption, styleText } from '../../preview/controls-suite.js';
import preview from './wc-client-form.preview.js';

const filled: ClientFormValue = {
  name: 'Acme Co',
  contacts: [{ email: 'ap@acme.test', name: 'Ada Payne', title: 'AP' }],
  billingIndex: 0,
  billingAddress: '1 Main St',
  notes: '',
};

const two: ClientFormValue = {
  ...filled,
  contacts: [
    { email: 'ap@acme.test', name: 'Ada Payne', title: 'AP' },
    { email: 'dana@acme.test', name: 'Dana', title: '' },
  ],
};

async function mount(props: Partial<WcClientForm> = {}): Promise<WcClientForm> {
  const el = document.createElement('wc-client-form');
  Object.assign(el, { value: EMPTY_CLIENT_FORM }, props);
  document.body.appendChild(el);
  await el.updateComplete;
  return el;
}

/** The value the form emitted, from one interaction. */
async function emitted(
  el: WcClientForm,
  interact: () => void,
): Promise<ClientFormValue | undefined> {
  const seen: ClientFormValue[] = [];
  el.addEventListener('nc-client-form-change', (event) =>
    seen.push((event as CustomEvent<NcClientFormChangeDetail>).detail.value),
  );
  interact();
  await el.updateComplete;
  return seen.at(-1);
}

function rows(el: WcClientForm): Element[] {
  return [...(el.shadowRoot?.querySelectorAll('[data-contact]') ?? [])];
}

/** Pick an item from a row's ••• menu, as wa-dropdown reports it. */
function choose(el: WcClientForm, index: number, value: string): void {
  const item = el.shadowRoot?.querySelector(`[data-row-menu="${index}"] wa-dropdown-item[value="${value}"]`);
  if (!item) throw new Error(`no ${value} in row ${index}'s menu`);
  el.shadowRoot
    ?.querySelector(`[data-row-menu="${index}"]`)
    ?.dispatchEvent(new CustomEvent('wa-select', { detail: { item } }));
}

function button(el: WcClientForm, hook: string, index = 0): HTMLElement {
  const found = el.shadowRoot?.querySelectorAll<HTMLElement>(hook)[index];
  if (!found) throw new Error(`no ${hook} at ${index}`);
  return found;
}

describe('validateClientForm', () => {
  it('requires a name', () => {
    expect(validateClientForm({ ...filled, name: '   ' }).name).toBe('Name is required');
    expect(validateClientForm(filled).name).toBeUndefined();
  });

  it('does not shape-check an address', () => {
    // Deliberate, and the reason is recorded on the component: no surface in
    // Nigel shape-checks an email, so a form that did would refuse what the
    // rest accepts. What this test owns is the form's own answer.
    expect(
      validateClientForm({
        ...filled,
        contacts: [{ email: 'not-an-email', name: '', title: '' }],
      }),
    ).toEqual({});
  });

  it('accepts a client with no contacts at all', () => {
    expect(validateClientForm({ ...filled, contacts: [] })).toEqual({});
  });

  it('refuses a blank row and a duplicate address, by row', () => {
    expect(
      validateClientForm({
        ...filled,
        contacts: [{ email: '  ', name: '', title: '' }],
      }).contacts,
    ).toEqual({ 0: 'An email address is required' });

    // Case-insensitively, so the form and the server refuse the same pair.
    expect(
      validateClientForm({
        ...filled,
        contacts: [
          { email: 'ap@acme.test', name: '', title: '' },
          { email: 'AP@ACME.TEST', name: '', title: '' },
        ],
      }).contacts,
    ).toEqual({ 1: 'This address is already on the list' });
  });
});

describe('wc-client-form', () => {
  afterEach(() => {
    document.body.innerHTML = '';
  });

  it('names each row menu after its contact, in the content the inner button reads', async () => {
    // wa-button does not forward a host aria-label, so the name is content.
    const el = await mount({
      value: { ...two, contacts: [two.contacts[0], { ...two.contacts[1], name: '' }] },
    });
    const label = (index: number) =>
      button(el, '[data-row-actions]', index).querySelector('.sr-only')?.textContent?.trim();
    expect(label(0)).toBe('Actions for Ada Payne');
    expect(label(1)).toBe('Actions for dana@acme.test');
    for (const trigger of el.shadowRoot?.querySelectorAll('[data-row-actions]') ?? []) {
      expect(trigger.hasAttribute('aria-label')).toBe(false);
    }
  });

  it('gives each row field a name of its own, since the visible labels are gone', async () => {
    const el = await mount({ value: two });
    const names = [...(el.shadowRoot?.querySelectorAll('[data-contact="1"] input') ?? [])].map(
      (input) => input.getAttribute('aria-label'),
    );
    expect(names).toEqual(['Name for contact 2', 'Title for contact 2', 'Email for contact 2']);
  });

  it('tags the billing contact To and the rest Cc', async () => {
    const el = await mount({ value: { ...two, billingIndex: 1 } });
    const tags = [...(el.shadowRoot?.querySelectorAll('[data-tag]') ?? [])].map((tag) =>
      tag.textContent?.trim(),
    );
    expect(tags).toEqual(['Cc', 'To']);
  });

  it('offers in each row menu only what does something for that row', async () => {
    const three: ClientFormValue = {
      ...two,
      contacts: [...two.contacts, { email: 'sam@acme.test', name: 'Sam', title: '' }],
    };
    const el = await mount({ value: three });
    const items = (index: number) =>
      [
        ...(el.shadowRoot?.querySelectorAll(`[data-row-menu="${index}"] wa-dropdown-item`) ??
          []),
      ].map((item) => item.getAttribute('value'));
    expect(items(0)).toEqual(['down', 'remove']);
    expect(items(1)).toEqual(['billing', 'up', 'down', 'remove']);
    expect(items(2)).toEqual(['billing', 'up', 'remove']);

    const alone = await mount({ value: filled });
    expect(
      [...(alone.shadowRoot?.querySelectorAll('[data-row-menu] > *:not([slot])') ?? [])].map(
        (item) => item.tagName.toLowerCase(),
      ),
    ).toEqual(['wa-dropdown-item']);
  });

  it('collects the client fields and a row per contact', async () => {
    const el = await mount({ value: two });
    for (const hook of ['[data-name]', '[data-address]', '[data-notes]']) {
      expect(el.shadowRoot?.querySelector(hook), hook).toBeTruthy();
    }
    expect(rows(el)).toHaveLength(2);
  });

  it('emits the whole value on every edit', async () => {
    const el = await mount({ value: filled });
    const next = await emitted(el, () => {
      const input = el.shadowRoot?.querySelector<HTMLInputElement>('[data-address]');
      input!.value = '2 Elm St';
      input!.dispatchEvent(new Event('input'));
    });
    expect(next).toEqual({ ...filled, billingAddress: '2 Elm St' });
  });

  it('shows and edits a billing address over several lines', async () => {
    const address = '9 Cubicle Way\nSuite 200\nSpringfield';
    const el = await mount({ value: { ...filled, billingAddress: address } });
    const field = el.shadowRoot?.querySelector<HTMLTextAreaElement>('[data-address]');
    expect(field?.tagName).toBe('TEXTAREA');
    expect(field?.value).toBe(address);

    const edited = `${address}\nAttn: Accounts`;
    const next = await emitted(el, () => {
      field!.value = edited;
      field!.dispatchEvent(new Event('input'));
    });
    expect(next?.billingAddress).toBe(edited);
  });

  it('edits one contact without touching the others', async () => {
    const el = await mount({ value: two });
    const next = await emitted(el, () => {
      const input = el.shadowRoot?.querySelectorAll<HTMLInputElement>('[data-contact-name]')[1];
      input!.value = 'Dana Chen';
      input!.dispatchEvent(new Event('input'));
    });
    expect(next?.contacts[1].name).toBe('Dana Chen');
    expect(next?.contacts[0]).toEqual(two.contacts[0]);
  });

  it('adds and removes rows', async () => {
    const el = await mount({ value: filled });
    const added = await emitted(el, () => button(el, '[data-add-contact]').click());
    expect(added?.contacts).toHaveLength(2);
    expect(added?.contacts[1]).toEqual({ email: '', name: '', title: '' });

    const shrunk = await mount({ value: two });
    const removed = await emitted(shrunk, () => choose(shrunk, 1, 'remove'));
    expect(removed?.contacts).toHaveLength(1);
    expect(removed?.contacts[0].email).toBe('ap@acme.test');
  });

  it('keeps the billing row pointing at the same contact when the list moves', async () => {
    const el = await mount({ value: { ...two, billingIndex: 1 } });

    // Removing the row above it: the flag follows the contact, not the index.
    const removed = await emitted(el, () => choose(el, 0, 'remove'));
    expect(removed?.billingIndex).toBe(0);
    expect(removed?.contacts[0].email).toBe('dana@acme.test');

    const moved = await mount({ value: { ...two, billingIndex: 1 } });
    const reordered = await emitted(moved, () => choose(moved, 1, 'up'));
    expect(reordered?.contacts[0].email).toBe('dana@acme.test');
    expect(reordered?.billingIndex).toBe(0);
  });

  it('chooses the billing recipient from the row menu, never a drag', async () => {
    const el = await mount({ value: two });
    const next = await emitted(el, () => choose(el, 1, 'billing'));
    expect(next?.billingIndex).toBe(1);
    expect(next?.contacts).toEqual(two.contacts);
  });

  it('focuses the new row\'s Name once Add contact has added it', async () => {
    const el = await mount({ value: filled });
    el.addEventListener('nc-client-form-change', (event) => {
      el.value = (event as CustomEvent<NcClientFormChangeDetail>).detail.value;
    });
    button(el, '[data-add-contact]').click();
    await el.updateComplete;
    const name = el.shadowRoot?.querySelector('[data-contact-name][data-row="1"]');
    expect(el.shadowRoot?.activeElement).toBe(name);
  });

  /** Feed every emitted value back in, as the Clients screen does. */
  function controlled(el: WcClientForm): void {
    el.addEventListener('nc-client-form-change', (event) => {
      el.value = (event as CustomEvent<NcClientFormChangeDetail>).detail.value;
    });
  }

  const three: ClientFormValue = {
    ...two,
    contacts: [...two.contacts, { email: 'sam@acme.test', name: 'Sam', title: '' }],
  };

  it('moves focus to the next row once a row is removed', async () => {
    const el = await mount({ value: three });
    controlled(el);
    choose(el, 1, 'remove');
    await el.updateComplete;
    expect(el.shadowRoot?.activeElement).toBe(
      el.shadowRoot?.querySelector('[data-contact-name][data-row="1"]'),
    );
    expect((el.shadowRoot?.activeElement as HTMLInputElement).value).toBe('Sam');
  });

  it('moves focus to the row above once the last row is removed', async () => {
    const el = await mount({ value: three });
    controlled(el);
    choose(el, 2, 'remove');
    await el.updateComplete;
    expect((el.shadowRoot?.activeElement as HTMLInputElement).value).toBe('Dana');
  });

  it('moves focus to Add contact once the only row is removed', async () => {
    const el = await mount({ value: filled });
    controlled(el);
    choose(el, 0, 'remove');
    await el.updateComplete;
    expect(el.shadowRoot?.activeElement).toBe(button(el, '[data-add-contact]'));
  });

  it('keeps focus on the contact that moved, not on the row it left', async () => {
    const el = await mount({ value: three });
    controlled(el);
    choose(el, 0, 'down');
    await el.updateComplete;
    expect(el.shadowRoot?.activeElement).toBe(button(el, '[data-row-actions]', 1));
    expect(el.value.contacts[1].name).toBe('Ada Payne');

    choose(el, 1, 'up');
    await el.updateComplete;
    expect(el.shadowRoot?.activeElement).toBe(button(el, '[data-row-actions]', 0));
    expect(el.value.contacts[0].name).toBe('Ada Payne');
  });

  it('describes every field of a row by its To or Cc tag', async () => {
    const el = await mount({ value: two });
    for (const [index, tag] of [
      [0, 'To'],
      [1, 'Cc'],
    ] as const) {
      for (const input of el.shadowRoot?.querySelectorAll(`[data-contact="${index}"] input`) ??
        []) {
        const ids = input.getAttribute('aria-describedby')?.split(' ') ?? [];
        expect(el.shadowRoot?.getElementById(ids[0])?.textContent?.trim()).toBe(tag);
      }
    }
  });

  it('describes a refused Email by its error', async () => {
    const el = await mount({
      value: two,
      errors: { contacts: { 1: 'This address is already on the list' } },
    });
    const email = el.shadowRoot?.querySelectorAll('[data-contact-email]')[1];
    const ids = email?.getAttribute('aria-describedby')?.split(' ') ?? [];
    expect(ids.map((id) => el.shadowRoot?.getElementById(id)?.textContent?.trim())).toEqual([
      'Cc',
      'This address is already on the list',
    ]);
  });

  it('gives a cut-off value a title, and a value that fits none', async () => {
    // jsdom lays nothing out, so each field reports the widths it is given.
    const widths = (input: HTMLInputElement, scroll: number, client: number) => {
      Object.defineProperty(input, 'scrollWidth', { configurable: true, value: scroll });
      Object.defineProperty(input, 'clientWidth', { configurable: true, value: client });
    };
    const el = await mount({ value: filled });
    const email = el.shadowRoot!.querySelector<HTMLInputElement>('[data-contact-email]')!;
    const name = el.shadowRoot!.querySelector<HTMLInputElement>('[data-contact-name]')!;
    widths(email, 240, 120);
    widths(name, 80, 120);
    el.requestUpdate();
    await el.updateComplete;
    expect(email.title).toBe('ap@acme.test');
    expect(name.hasAttribute('title')).toBe(false);

    widths(email, 100, 120);
    el.requestUpdate();
    await el.updateComplete;
    expect(email.hasAttribute('title')).toBe(false);
  });

  it('explains To and Cc once there are two contacts', async () => {
    const one = await mount({ value: filled });
    expect(one.shadowRoot?.querySelector('[data-to-hint]')).toBeNull();
    const pair = await mount({ value: two });
    expect(pair.shadowRoot?.querySelector('[data-to-hint]')?.textContent?.trim()).toBe(
      'Invoices go to the To contact. The others are copied.',
    );
  });

  it('says what a missing email costs, and stops saying it once one is typed', async () => {
    const empty = await mount();
    expect(empty.shadowRoot?.querySelector('[data-email-hint]')?.textContent).toContain(
      'cannot be sent',
    );

    const filledIn = await mount({ value: filled });
    expect(filledIn.shadowRoot?.querySelector('[data-email-hint]')).toBeNull();
  });

  it('renders a field error beside its field', async () => {
    const el = await mount({ errors: { name: 'Name is required' } });
    expect(el.shadowRoot?.querySelector('.error')?.textContent?.trim()).toBe(
      'Name is required',
    );
  });

  it('renders a contact error under its row and marks its Email', async () => {
    const el = await mount({
      value: two,
      errors: { contacts: { 1: 'This address is already on the list' } },
    });
    const error = el.shadowRoot?.querySelector('[data-contact="1"] [data-contact-error]');
    expect(error?.textContent?.trim()).toBe('This address is already on the list');
    expect(error?.getAttribute('role')).toBe('alert');
    const emails = el.shadowRoot?.querySelectorAll('[data-contact-email]');
    expect(emails?.[1].getAttribute('aria-invalid')).toBe('true');
    expect(emails?.[0].hasAttribute('aria-invalid')).toBe(false);
  });

  it('disables every control while a save is in flight', async () => {
    const el = await mount({ value: two, disabled: true });
    const controls = [
      ...(el.shadowRoot?.querySelectorAll(
        '[data-name],[data-address],[data-notes],[data-contact-email],[data-contact-name],[data-contact-title],[data-add-contact],[data-row-actions]',
      ) ?? []),
    ];
    expect(controls.length).toBeGreaterThan(8);
    expect(controls.every((control) => control.hasAttribute('disabled'))).toBe(true);
  });
});

describe('wc-client-form on a phone', () => {
  const text = styleText(WcClientForm).replace(/\/\*[\s\S]*?\*\//g, '');
  const QUERY = '@container (max-width: 480px)';

  /** The rules inside the narrow container query, as one string. */
  function narrow(): string {
    const start = text.indexOf(QUERY);
    expect(start).toBeGreaterThan(-1);
    let depth = 0;
    for (let i = text.indexOf('{', start); i < text.length; i++) {
      if (text[i] === '{') depth++;
      else if (text[i] === '}' && --depth === 0) return text.slice(start, i + 1);
    }
    throw new Error('unterminated container query');
  }

  /** Everything outside the narrow query: what a form wider than 480px gets. */
  function wide(): string {
    return text.replace(narrow(), '');
  }

  function rule(sheet: string, selector: string): string {
    const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    const match = sheet.match(new RegExp(`(?:^|[}\\s])${escaped}\\s*{([^}]*)}`));
    if (!match) throw new Error(`no rule for ${selector}`);
    return match[1];
  }

  it('switches on the form\'s own width, once, at 480px', () => {
    expect(rule(wide(), ':host')).toMatch(/container-type:\s*inline-size/);
    expect(text.split(QUERY).length).toBe(2);
  });

  it('leaves a form wider than 480px exactly as it was', () => {
    expect(rule(wide(), '.row')).toMatch(
      /grid-template-columns:\s*34px minmax\(0, 1fr\) 28px/,
    );
    expect(rule(wide(), '.cells')).toMatch(
      /grid-template-columns:\s*minmax\(0, 8fr\) minmax\(0, 9fr\) minmax\(0, 13fr\)/,
    );
    expect(rule(wide(), '.cell')).toMatch(/height:\s*28px/);
    expect(wide()).not.toMatch(/\.row\.head\s*{[^}]*display:\s*none/);
    expect(wide()).not.toMatch(/::part\(menu\)/);
  });

  it('hides the column header, which labels nothing once the fields stack', async () => {
    expect(rule(narrow(), '.row.head')).toMatch(/display:\s*none/);
    const el = await mount({ value: two });
    expect(el.shadowRoot?.querySelector('.row.head')?.getAttribute('aria-hidden')).toBe('true');
  });

  it('stacks a contact on three full-width lines, the tag and ••• on the first', () => {
    const row = rule(narrow(), '.row');
    expect(row).toMatch(/grid-template-columns:\s*minmax\(0, 1fr\) 36px 44px/);
    expect(row).toMatch(/column-gap:\s*4px/);
    expect(row).toMatch(/row-gap:\s*2px/);
    expect(row).toMatch(/padding:\s*6px 0 8px 8px/);
    expect(row).toMatch(
      /grid-template-areas:\s*'name tag more'\s*'title title title'\s*'email email email'\s*'error error error'/,
    );
    expect(rule(narrow(), '.cells')).toMatch(/display:\s*contents/);
    expect(rule(narrow(), '.cell.name')).toMatch(/grid-area:\s*name/);
    expect(rule(narrow(), '.cell.title')).toMatch(/grid-area:\s*title/);
    expect(rule(narrow(), '.cell.email')).toMatch(/grid-area:\s*email/);
    expect(rule(narrow(), '.tag')).toMatch(/grid-area:\s*tag/);
    expect(rule(narrow(), '.cell')).toMatch(/height:\s*34px/);
    expect(rule(narrow(), '.cell')).toMatch(/padding:\s*0 8px/);
  });

  it('sets a stacked field at 16px and never under the touch floor', () => {
    expect(rule(narrow(), '.cell')).toMatch(
      /font-size:\s*max\(var\(--wa-font-size-lg\),\s*var\(--nc-font-size-field-floor\)\)/,
    );
  });

  it('names each field by its role and row, not by a column header, which a phone hides', async () => {
    const el = await mount({ value: two });
    const row = el.shadowRoot?.querySelector('[data-contact="1"]');
    expect(row?.querySelector('[data-contact-name]')?.getAttribute('aria-label')).toBe(
      'Name for contact 2',
    );
    expect(row?.querySelector('[data-contact-title]')?.getAttribute('aria-label')).toBe(
      'Title for contact 2',
    );
    expect(row?.querySelector('[data-contact-email]')?.getAttribute('aria-label')).toBe(
      'Email for contact 2',
    );
    expect(row?.querySelector('[data-tag]')?.textContent?.trim()).toBe('Cc');
  });

  it('gives the ••• button a 44 × 44px touch target, still inside wa-dropdown', async () => {
    const more = rule(narrow(), '.row wa-button[data-row-actions]');
    expect(more).toMatch(/grid-area:\s*more/);
    expect(more).toMatch(/width:\s*44px/);
    // The target is positioned against the button, or it would cover the form.
    expect(more).toMatch(/position:\s*relative/);
    // The theme owns a button's height, so the 28px pill grows its target
    // rather than its box: 44px tall, ending where the Title line begins.
    const target = rule(narrow(), '.row wa-button[data-row-actions]::after');
    expect(target).toMatch(/content:\s*''/);
    expect(target).toMatch(/position:\s*absolute/);
    expect(target).toMatch(/inset:\s*-11px 0 -5px/);
    const el = await mount({ value: two });
    const trigger = el.shadowRoot?.querySelector('[data-row-actions="1"]');
    expect(trigger?.getAttribute('slot')).toBe('trigger');
    expect(trigger?.closest('wa-dropdown')?.getAttribute('placement')).toBe('bottom-end');
  });

  it('opens the row menu 230px wide, with 15px items about 40px tall', () => {
    expect(rule(narrow(), 'wa-dropdown::part(menu)')).toMatch(/width:\s*230px/);
    const item = rule(narrow(), 'wa-dropdown-item');
    expect(item).toMatch(/font-size:\s*15px/);
    expect(item).toMatch(/padding:\s*10px/);
  });

  it('puts a refused row\'s message under its Email line, across the row', async () => {
    const error = rule(narrow(), '.row .error');
    expect(error).toMatch(/grid-area:\s*error/);
    expect(error).toMatch(/padding:\s*2px 8px 0/);
    expect(error).toMatch(/font-size:\s*var\(--wa-font-size-s\)/);
    const el = await mount({
      value: two,
      errors: { contacts: { 1: 'An email address is required' } },
    });
    const row = el.shadowRoot?.querySelector('[data-contact="1"]');
    const email = row?.querySelector('[data-contact-email]');
    const message = row?.querySelector('[data-contact-error]');
    expect(email && message).toBeTruthy();
    expect(email!.compareDocumentPosition(message!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('gives Add contact a 44px tap area with 15px text', () => {
    const add = rule(narrow(), '.add');
    expect(add).toMatch(/font-size:\s*15px/);
    expect(add).toMatch(/position:\s*relative/);
    const target = rule(narrow(), '.add::after');
    expect(target).toMatch(/content:\s*''/);
    expect(target).toMatch(/position:\s*absolute/);
    expect(target).toMatch(/inset:\s*-8px 0/);
    expect(rule(narrow(), '.hint')).toMatch(/font-size:\s*var\(--wa-font-size-s\)/);
  });

  it('keeps the row menu in the markup, so a phone gets the same items as a wide form', async () => {
    const el = await mount({ value: { ...two, contacts: [...two.contacts, { email: 'x@acme.test', name: '', title: '' }] } });
    const items = [...(el.shadowRoot?.querySelectorAll('[data-row-menu="1"] wa-dropdown-item') ?? [])];
    expect(items.map((item) => item.textContent?.trim())).toEqual([
      'Send invoices here',
      'Move up',
      'Move down',
      'Remove contact',
    ]);
  });
});

describePreviewA11y(preview);

describeControlsAdoption(WcClientForm, ':focus-visible');
