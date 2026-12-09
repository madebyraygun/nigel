import { describe, it, expect, afterEach } from 'vitest';
import './wc-modal-gate.js';
import type { WcModalGate } from './wc-modal-gate.js';
import { describePreviewA11y } from '../../preview/axe-suite.js';
import preview from './wc-modal-gate.preview.js';

async function mount(props: Partial<WcModalGate> = {}): Promise<WcModalGate> {
  const el = document.createElement('wc-modal-gate');
  Object.assign(el, props);
  el.innerHTML = '<input name="email">';
  document.body.appendChild(el);
  await el.updateComplete;
  return el;
}

const dialogOf = (el: WcModalGate) => el.shadowRoot?.querySelector('dialog') as HTMLDialogElement;

describe('wc-modal-gate', () => {
  afterEach(() => {
    document.body.innerHTML = '';
  });

  it('opens as a modal as it connects, named for what it asks', async () => {
    const el = await mount({ label: 'Sign in' });
    expect(dialogOf(el).open).toBe(true);
    expect(dialogOf(el).getAttribute('aria-label')).toBe('Sign in');
  });

  it('does not let Escape close it', async () => {
    const el = await mount();
    const cancel = new Event('cancel', { cancelable: true });
    dialogOf(el).dispatchEvent(cancel);
    expect(cancel.defaultPrevented).toBe(true);
  });

  it('opens again if something closes it while it is still there', async () => {
    const el = await mount();
    dialogOf(el).close();
    // jsdom does not fire the close a browser would.
    dialogOf(el).dispatchEvent(new Event('close'));
    await Promise.resolve();
    expect(dialogOf(el).open).toBe(true);
  });

  it('closes as it goes, and opens again when put back', async () => {
    const el = await mount();
    const dialog = dialogOf(el);
    el.remove();
    expect(dialog.open).toBe(false);
    document.body.appendChild(el);
    expect(dialog.open).toBe(true);
  });

  it('opens in place when not modal', async () => {
    const el = await mount({ modal: false });
    expect(dialogOf(el).open).toBe(true);
    expect(el.hasAttribute('modal')).toBe(false);
  });
});

describePreviewA11y(preview);
