import { describe, it, expect, afterEach } from 'vitest';
import './wc-account-menu.js';
import type { WcAccountMenu } from './wc-account-menu.js';
import { describePreviewA11y } from '../../preview/axe-suite.js';
import preview from './wc-account-menu.preview.js';

async function mount(props: Partial<WcAccountMenu> = {}): Promise<WcAccountMenu> {
  const el = document.createElement('wc-account-menu');
  Object.assign(el, {
    displayName: 'Ada Acme',
    email: 'owner@acme.example',
    roleName: 'admin',
    ...props,
  });
  document.body.appendChild(el);
  await el.updateComplete;
  return el;
}

describe('wc-account-menu', () => {
  afterEach(() => {
    document.body.innerHTML = '';
  });

  it('shows the initials on the trigger and names the account for assistive tech', async () => {
    const el = await mount();
    const trigger = el.shadowRoot?.querySelector('[slot="trigger"]');
    expect(trigger?.querySelector('wc-monogram')?.getAttribute('name')).toBe('Ada Acme');
    expect(trigger?.querySelector('.sr-only')?.textContent).toBe('Account: Ada Acme, Admin');
  });

  it('lists the name, email and role', async () => {
    const el = await mount({ roleName: 'read_only' });
    const who = el.shadowRoot?.querySelector('.who');
    expect(who?.querySelector('.name')?.textContent).toBe('Ada Acme');
    expect(who?.querySelector('.email')?.textContent).toBe('owner@acme.example');
    expect(who?.querySelector('wc-role-badge')?.getAttribute('role-name')).toBe('read_only');
  });

  it('falls back to the email when there is no name', async () => {
    const el = await mount({ displayName: '' });
    expect(el.shadowRoot?.querySelector('.name')?.textContent).toBe('owner@acme.example');
    expect(el.shadowRoot?.querySelector('.email')).toBeNull();
  });

  it('asks for sign-out when Sign out is chosen', async () => {
    const el = await mount();
    let asked = 0;
    el.addEventListener('nc-sign-out', () => (asked += 1));
    const item = el.shadowRoot?.querySelector('wa-dropdown-item[value="sign-out"]');
    el.shadowRoot
      ?.querySelector('wa-dropdown')
      ?.dispatchEvent(new CustomEvent('wa-select', { detail: { item } }));
    expect(asked).toBe(1);
  });

  it('ignores any other choice', async () => {
    const el = await mount();
    let asked = 0;
    el.addEventListener('nc-sign-out', () => (asked += 1));
    el.shadowRoot
      ?.querySelector('wa-dropdown')
      ?.dispatchEvent(new CustomEvent('wa-select', { detail: { item: { value: 'other' } } }));
    expect(asked).toBe(0);
  });
});

describePreviewA11y(preview);
