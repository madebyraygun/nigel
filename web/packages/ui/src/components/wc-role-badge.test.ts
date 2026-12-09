import { describe, it, expect, afterEach } from 'vitest';
import './wc-role-badge.js';
import { roleLabel, type WcRoleBadge } from './wc-role-badge.js';
import { describePreviewA11y } from '../../preview/axe-suite.js';
import preview from './wc-role-badge.preview.js';

async function mount(roleName: string): Promise<WcRoleBadge> {
  const el = document.createElement('wc-role-badge');
  el.roleName = roleName;
  document.body.appendChild(el);
  await el.updateComplete;
  return el;
}

describe('wc-role-badge', () => {
  afterEach(() => {
    document.body.innerHTML = '';
  });

  it('names each role the way a person reads it', () => {
    expect(roleLabel('admin')).toBe('Admin');
    expect(roleLabel('bookkeeper')).toBe('Bookkeeper');
    expect(roleLabel('read_only')).toBe('Read-only');
  });

  it('shows a role it does not know as the server sent it', () => {
    expect(roleLabel('auditor')).toBe('auditor');
  });

  it('prints the word', async () => {
    const el = await mount('read_only');
    expect(el.shadowRoot?.querySelector('.badge')?.textContent).toBe('Read-only');
  });

  it('draws nothing without a role', async () => {
    const el = await mount('');
    expect(el.shadowRoot?.querySelector('.badge')).toBeNull();
  });
});

describePreviewA11y(preview);
