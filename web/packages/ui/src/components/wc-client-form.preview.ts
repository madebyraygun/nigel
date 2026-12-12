import { html } from 'lit';
import './wc-client-form.js';
import { EMPTY_CLIENT_FORM } from './wc-client-form.js';
import type { ClientFormValue } from './wc-client-form.js';
import type { Preview } from '../../preview/types.js';

const one: ClientFormValue = {
  name: 'Acme Co',
  contacts: [{ email: 'ap@acme.test', name: 'Ada Payne', title: 'AP Manager' }],
  billingIndex: 0,
  billingAddress: '1 Main St\nSuite 200\nSpringfield',
  notes: 'Net 30, PO required',
};

const several: ClientFormValue = {
  ...one,
  contacts: [
    { email: 'ap@acme.test', name: 'Ada Payne', title: 'AP Manager' },
    { email: 'dana@acme.test', name: 'Dana Chen', title: 'Design Lead' },
    { email: 'sam@acme.test', name: '', title: '' },
    { email: 'lee@acme.test', name: 'Lee Marsh', title: 'Office manager' },
  ],
};

const preview: Preview = {
  id: 'wc-client-form',
  title: 'Client form',
  group: 'Invoicing',
  description:
    'Name, contacts as one row each, then billing address and notes side by side. Exactly one contact is the billing recipient — tagged To, the invoice\'s To — and the rest are tagged Cc and copied; each row\'s ••• menu changes that, moves the row or removes it. An address is not shape-checked, because `nigel client add` does not check it either.',
  layout: 'stack',
  states: [
    {
      name: 'add — no contacts yet',
      render: () => html`<wc-client-form .value=${EMPTY_CLIENT_FORM}></wc-client-form>`,
    },
    {
      name: 'one contact',
      render: () => html`<wc-client-form .value=${one}></wc-client-form>`,
    },
    {
      name: 'several contacts',
      render: () => html`<wc-client-form .value=${several}></wc-client-form>`,
    },
    {
      name: 'a long name',
      render: () => html`
        <wc-client-form
          .value=${{
            ...one,
            contacts: [
              {
                email: 'accounts.payable.department@northwind-traders.example',
                name: 'Alexandra Beauregard-Fitzwilliam',
                title: 'Deputy Head of Accounts Payable',
              },
            ],
          }}
        ></wc-client-form>
      `,
    },
    {
      name: 'a refused row',
      render: () => html`
        <wc-client-form
          .value=${{ ...one, contacts: [...one.contacts, { email: '', name: 'Dana Chen', title: '' }] }}
          .errors=${{ contacts: { 1: 'An email address is required' } }}
        ></wc-client-form>
      `,
    },
    {
      // Under 480px each contact stacks on three lines and the column header
      // goes. The box stands in for the dialog's content area in a 390px
      // window.
      name: 'stacked-at-phone-width',
      render: () => html`
        <div style="inline-size: 22rem">
          <wc-client-form .value=${several}></wc-client-form>
        </div>
      `,
    },
    {
      name: 'refused-row-at-phone-width',
      render: () => html`
        <div style="inline-size: 22rem">
          <wc-client-form
            .value=${{ ...one, contacts: [...one.contacts, { email: '', name: 'Dana Chen', title: '' }] }}
            .errors=${{ contacts: { 1: 'An email address is required' } }}
          ></wc-client-form>
        </div>
      `,
    },
    {
      name: 'name required',
      render: () => html`
        <wc-client-form
          .value=${{ ...one, name: '' }}
          .errors=${{ name: 'Name is required' }}
        ></wc-client-form>
      `,
    },
    {
      name: 'saving',
      render: () => html`<wc-client-form .value=${several} disabled></wc-client-form>`,
    },
  ],
};

export default preview;
