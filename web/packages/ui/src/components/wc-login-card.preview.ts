import { html } from 'lit';
import './wc-login-card.js';
import type { Preview } from '../../preview/types.js';

const preview: Preview = {
  id: 'wc-login-card',
  title: 'Login Card',
  group: 'Forms',
  description:
    'The sign-in gate for a shared server: email and password, a two-step code, and a new password after a temporary one, and a signed-in user the books are not open to. It shows nothing about the books.',
  layout: 'stack',
  states: [
    { name: 'default', render: () => html`<wc-login-card></wc-login-card>` },
    {
      name: 'submitting',
      render: () => html`<wc-login-card email="owner@acme.example" busy></wc-login-card>`,
    },
    {
      name: 'wrong-credentials',
      render: () =>
        html`<wc-login-card
          email="owner@acme.example"
          error="That email and password don't match."
        ></wc-login-card>`,
    },
    {
      name: 'code-step',
      render: () =>
        html`<wc-login-card step="code" email="owner@acme.example"></wc-login-card>`,
    },
    {
      name: 'wrong-code',
      render: () =>
        html`<wc-login-card
          step="code"
          email="owner@acme.example"
          error="That code didn't match. Check the time on your device."
        ></wc-login-card>`,
    },
    {
      name: 'locked-out',
      render: () =>
        html`<wc-login-card
          email="owner@acme.example"
          error="Sign-in is temporarily unavailable. Try again later."
          wait-seconds="754"
        ></wc-login-card>`,
    },
    {
      name: 'must-change-password',
      render: () => html`<wc-login-card step="change-password"></wc-login-card>`,
    },
    {
      name: 'must-change-after-reload',
      render: () => html`<wc-login-card step="change-password" needs-current></wc-login-card>`,
    },
    {
      name: 'password-rule-error',
      render: () =>
        html`<wc-login-card
          step="change-password"
          error="Use at least 12 characters."
        ></wc-login-card>`,
    },
    {
      name: 'no-access',
      render: () =>
        html`<wc-login-card step="no-access" email="sam@acme.example"></wc-login-card>`,
    },
  ],
};

export default preview;
