import { describe, it, expect, afterEach } from 'vitest';
import './wc-manager-dialog.js';
import { WcManagerDialog } from './wc-manager-dialog.js';
import { describePreviewA11y } from '../../preview/axe-suite.js';
import { describeControlsAdoption } from '../../preview/controls-suite.js';
import preview from './wc-manager-dialog.preview.js';

async function mount(props: Partial<WcManagerDialog> = {}): Promise<WcManagerDialog> {
  const el = document.createElement('wc-manager-dialog');
  Object.assign(el, { heading: 'Add account', open: true }, props);
  document.body.appendChild(el);
  await el.updateComplete;
  return el;
}

describe('wc-manager-dialog', () => {
  afterEach(() => {
    document.body.innerHTML = '';
  });

  it('emits nc-manager-save from the save button', async () => {
    const el = await mount();
    let fired = 0;
    el.addEventListener('nc-manager-save', () => (fired += 1));
    el.shadowRoot?.querySelector<HTMLElement>('[data-save]')?.click();
    expect(fired).toBe(1);
  });

  it('emits nc-manager-cancel from the cancel button', async () => {
    const el = await mount();
    let fired = 0;
    el.addEventListener('nc-manager-cancel', () => (fired += 1));
    el.shadowRoot?.querySelector<HTMLElement>('[data-cancel]')?.click();
    expect(fired).toBe(1);
  });

  it("treats wa-dialog's own dismissal as a cancel", async () => {
    const el = await mount();
    let fired = 0;
    el.addEventListener('nc-manager-cancel', () => (fired += 1));
    el.shadowRoot
      ?.querySelector('wa-dialog')
      ?.dispatchEvent(new CustomEvent('wa-hide'));
    expect(fired).toBe(1);
  });

  it('ignores a wa-hide re-targeted from something inside the dialog', async () => {
    // wa-dialog re-emits some inner events; reacting to those would close the
    // form under a user who only dismissed a select.
    const el = await mount();
    let fired = 0;
    el.addEventListener('nc-manager-cancel', () => (fired += 1));

    const inner = document.createElement('div');
    el.shadowRoot?.querySelector('wa-dialog')?.appendChild(inner);
    inner.dispatchEvent(new CustomEvent('wa-hide', { bubbles: true }));

    expect(fired).toBe(0);
  });

  it('renders the server message in an alert region', async () => {
    const el = await mount({ error: 'An account named “BofA Checking” already exists.' });
    const alert = el.shadowRoot?.querySelector('.error[role="alert"]');
    expect(alert?.textContent).toContain('already exists');
  });

  it('rules off the buttons while the body scrolls, and not otherwise', async () => {
    // jsdom lays nothing out, so the body's heights are what a short window
    // with three contacts measures: content taller than the room it has.
    const el = await mount({ wide: true });
    const dialog = el.shadowRoot?.querySelector('wa-dialog');
    await (dialog as unknown as { updateComplete: Promise<unknown> }).updateComplete;
    const body = dialog?.shadowRoot?.querySelector<HTMLElement>('[part~="body"]');
    expect(body).toBeTruthy();
    const size = (scroll: number, client: number) => {
      Object.defineProperty(body, 'scrollHeight', { configurable: true, value: scroll });
      Object.defineProperty(body, 'clientHeight', { configurable: true, value: client });
    };

    size(899, 779);
    body!.dispatchEvent(new Event('scroll'));
    await el.updateComplete;
    expect(el.hasAttribute('overflowing')).toBe(true);

    size(600, 779);
    body!.dispatchEvent(new Event('scroll'));
    await el.updateComplete;
    expect(el.hasAttribute('overflowing')).toBe(false);
  });

  it('watches what is slotted in, so a form that replaces a spinner is measured', async () => {
    const watched: Element[] = [];
    const original = globalThis.ResizeObserver;
    globalThis.ResizeObserver = class {
      constructor(private readonly callback: ResizeObserverCallback) {}
      observe(target: Element): void {
        watched.push(target);
        this.callback([], this as unknown as ResizeObserver);
      }
      unobserve(): void {}
      disconnect(): void {
        watched.length = 0;
      }
    } as unknown as typeof ResizeObserver;
    try {
      const el = document.createElement('wc-manager-dialog');
      Object.assign(el, { heading: 'Edit client', open: true });
      const spinner = document.createElement('wa-spinner');
      el.appendChild(spinner);
      document.body.appendChild(el);
      await el.updateComplete;
      const dialog = el.shadowRoot?.querySelector('wa-dialog');
      await (dialog as unknown as { updateComplete: Promise<unknown> }).updateComplete;
      el.requestUpdate();
      await el.updateComplete;
      expect(watched).toContain(spinner);

      const form = document.createElement('form');
      spinner.replaceWith(form);
      await new Promise((resolve) => setTimeout(resolve, 0));
      expect(watched).toContain(form);
      expect(watched).not.toContain(spinner);
    } finally {
      globalThis.ResizeObserver = original;
    }
  });

  it('is 720px wide only when asked', async () => {
    const narrow = await mount();
    expect(narrow.hasAttribute('wide')).toBe(false);
    const wide = await mount({ wide: true });
    expect(wide.hasAttribute('wide')).toBe(true);
  });

  it('will not save twice while a save is in flight', async () => {
    const el = await mount({ busy: true });
    let fired = 0;
    el.addEventListener('nc-manager-save', () => (fired += 1));

    const save = el.shadowRoot?.querySelector<HTMLElement>('[data-save]');
    expect(save?.hasAttribute('disabled')).toBe(true);
    save?.click();
    expect(fired).toBe(0);
    expect(save?.textContent?.trim()).toBe('Saving…');
  });
});

describePreviewA11y(preview);

describeControlsAdoption(
  WcManagerDialog,
  'wa-dialog::part(header)',
  'wa-dialog::part(body)',
  'wa-dialog::part(footer)',
);
