import { describe, it, expect, afterEach } from 'vitest';
import './wc-login-card.js';
import type {
  WcLoginCard,
  NcChangePasswordDetail,
  NcSignInCodeDetail,
  NcSignInDetail,
} from './wc-login-card.js';
import { describePreviewA11y } from '../../preview/axe-suite.js';
import preview from './wc-login-card.preview.js';

type Field = HTMLElement & { value: string };

async function mount(props: Partial<WcLoginCard> = {}): Promise<WcLoginCard> {
  const el = document.createElement('wc-login-card');
  Object.assign(el, props);
  document.body.appendChild(el);
  await el.updateComplete;
  return el;
}

function field(el: WcLoginCard, name: string): Field {
  const input = el.shadowRoot?.querySelector(`wa-input[name='${name}']`);
  if (!input) throw new Error(`no ${name} field`);
  return input as Field;
}

function submit(el: WcLoginCard): void {
  el.shadowRoot?.querySelector('form')?.dispatchEvent(
    new Event('submit', { cancelable: true, bubbles: false }),
  );
}

function collect<T>(el: WcLoginCard, type: string): T[] {
  const seen: T[] = [];
  el.addEventListener(type, (e) => seen.push((e as CustomEvent<T>).detail));
  return seen;
}

/** Text, attribute values and form values under `root`, through every shadow root. */
function reachableText(root: Node): string {
  const parts: string[] = [];
  const visit = (node: Node): void => {
    if (node.nodeType === Node.TEXT_NODE) parts.push(node.textContent ?? '');
    if (node instanceof Element) {
      for (const attr of node.attributes) parts.push(attr.name, attr.value);
      const value = (node as Element & { value?: unknown }).value;
      if (typeof value === 'string') parts.push(value);
      if (node.shadowRoot) visit(node.shadowRoot);
    }
    node.childNodes.forEach(visit);
  };
  visit(root);
  return parts.join('\n');
}

const text = (el: WcLoginCard) => el.shadowRoot?.textContent ?? '';

describe('wc-login-card', () => {
  afterEach(() => {
    document.body.innerHTML = '';
  });

  describe('credentials', () => {
    it('emits the trimmed email and the password', async () => {
      const el = await mount();
      const seen = collect<NcSignInDetail>(el, 'nc-sign-in');
      field(el, 'email').value = '  owner@acme.example ';
      field(el, 'password').value = 'correct horse';
      submit(el);
      expect(seen).toEqual([{ email: 'owner@acme.example', password: 'correct horse' }]);
    });

    it('clears the password the moment it is sent, and never renders it', async () => {
      const el = await mount();
      field(el, 'email').value = 'owner@acme.example';
      field(el, 'password').value = 'correct horse';
      submit(el);
      el.busy = true;
      el.error = "That email and password don't match.";
      await el.updateComplete;
      expect(reachableText(el)).not.toContain('correct horse');
    });

    it('sends nothing without both fields', async () => {
      const el = await mount();
      const seen = collect(el, 'nc-sign-in');
      field(el, 'email').value = 'owner@acme.example';
      submit(el);
      expect(seen).toHaveLength(0);
    });

    it('sends nothing while a request is in flight or a wait is counting', async () => {
      for (const props of [{ busy: true }, { waitSeconds: 30 }]) {
        const el = await mount(props);
        const seen = collect(el, 'nc-sign-in');
        field(el, 'email').value = 'owner@acme.example';
        field(el, 'password').value = 'correct horse';
        submit(el);
        expect(seen).toHaveLength(0);
        el.remove();
      }
    });

    it('keeps the email it was handed', async () => {
      const el = await mount({ email: 'owner@acme.example' });
      expect(field(el, 'email').getAttribute('value')).toBe('owner@acme.example');
    });

    it('says nothing about the books', async () => {
      const el = await mount();
      expect(text(el)).toContain('Sign in');
      expect(el.shadowRoot?.querySelector('wc-wordmark')).toBeTruthy();
    });

    it('shows how long a lockout has left, in minutes past one', async () => {
      const el = await mount({ waitSeconds: 754 });
      expect(text(el)).toContain('try again in 12:34');
      el.waitSeconds = 9;
      await el.updateComplete;
      expect(text(el)).toContain('try again in 9s');
    });

    it('announces status changes politely', async () => {
      const el = await mount({ error: "That email and password don't match." });
      const status = el.shadowRoot?.querySelector('.status');
      expect(status?.getAttribute('aria-live')).toBe('polite');
      expect(status?.textContent).toContain("That email and password don't match.");
    });
  });

  describe('code', () => {
    it('asks for a one-time code with a numeric keypad', async () => {
      const el = await mount({ step: 'code', email: 'owner@acme.example' });
      const code = field(el, 'code');
      expect(code.getAttribute('autocomplete')).toBe('one-time-code');
      expect(code.getAttribute('inputmode')).toBe('numeric');
      expect(text(el)).toContain('owner@acme.example');
    });

    it('emits the code with any spaces taken out', async () => {
      const el = await mount({ step: 'code' });
      const seen = collect<NcSignInCodeDetail>(el, 'nc-sign-in-code');
      field(el, 'code').value = '123 456';
      submit(el);
      expect(seen).toEqual([{ code: '123456' }]);
    });

    it('goes back on request', async () => {
      const el = await mount({ step: 'code' });
      let back = 0;
      el.addEventListener('nc-sign-in-back', () => (back += 1));
      const button = [...(el.shadowRoot?.querySelectorAll('wa-button') ?? [])].find(
        (b) => b.textContent?.trim() === 'Back',
      );
      (button as HTMLElement).click();
      expect(back).toBe(1);
    });
  });

  describe('change password', () => {
    it('emits the new password when both match', async () => {
      const el = await mount({ step: 'change-password' });
      const seen = collect<NcChangePasswordDetail>(el, 'nc-change-password');
      field(el, 'new').value = 'a much longer passphrase';
      field(el, 'again').value = 'a much longer passphrase';
      submit(el);
      expect(seen).toEqual([{ newPassword: 'a much longer passphrase' }]);
      expect(field(el, 'new').value).toBe('');
    });

    it('refuses a mismatch itself, without sending it', async () => {
      const el = await mount({ step: 'change-password' });
      const seen = collect(el, 'nc-change-password');
      field(el, 'new').value = 'a much longer passphrase';
      field(el, 'again').value = 'a much longer passphrasf';
      submit(el);
      await el.updateComplete;
      expect(seen).toHaveLength(0);
      expect(text(el)).toContain('don’t match');
    });

    it('asks for the temporary password when it was not handed one', async () => {
      const el = await mount({ step: 'change-password', needsCurrent: true });
      const seen = collect<NcChangePasswordDetail>(el, 'nc-change-password');
      field(el, 'current').value = 'K7QXM-2RTPA-W9HCN-4FJDE';
      field(el, 'new').value = 'a much longer passphrase';
      field(el, 'again').value = 'a much longer passphrase';
      submit(el);
      expect(seen).toEqual([
        { currentPassword: 'K7QXM-2RTPA-W9HCN-4FJDE', newPassword: 'a much longer passphrase' },
      ]);
    });

    it('has no temporary-password field when it was handed one', async () => {
      const el = await mount({ step: 'change-password' });
      expect(el.shadowRoot?.querySelector("wa-input[name='current']")).toBeNull();
    });

    it('offers a way out', async () => {
      const el = await mount({ step: 'change-password' });
      let out = 0;
      el.addEventListener('nc-sign-out', () => (out += 1));
      const button = [...(el.shadowRoot?.querySelectorAll('wa-button') ?? [])].find(
        (b) => b.textContent?.trim() === 'Sign out',
      );
      (button as HTMLElement).click();
      expect(out).toBe(1);
    });
  });

  describe('no access', () => {
    it('says who is signed in and asks for nothing', async () => {
      const el = await mount({ step: 'no-access', email: 'sam@acme.example' });
      expect(text(el)).toContain('sam@acme.example');
      expect(text(el)).toContain('Ask an admin');
      expect(el.shadowRoot?.querySelector('wa-input')).toBeNull();
    });

    it('sends nothing on submit, and signs out on request', async () => {
      const el = await mount({ step: 'no-access', email: 'sam@acme.example' });
      let out = 0;
      el.addEventListener('nc-sign-out', () => (out += 1));
      const sent = ['nc-sign-in', 'nc-sign-in-code', 'nc-change-password'].map((type) =>
        collect(el, type),
      );
      submit(el);
      expect(sent.flat()).toEqual([]);
      const button = [...(el.shadowRoot?.querySelectorAll('wa-button') ?? [])].find(
        (b) => b.textContent?.trim() === 'Sign out',
      );
      (button as HTMLElement).click();
      expect(out).toBe(1);
    });
  });
});

describePreviewA11y(preview);
