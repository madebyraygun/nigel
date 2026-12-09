import { html } from 'lit';
import './wc-account-menu.js';
import type { Preview } from '../../preview/types.js';

const preview: Preview = {
  id: 'wc-account-menu',
  title: 'Account Menu',
  group: 'Navigation',
  description:
    'Who is signed in, at the right end of the top bar: the monogram opens the name, email, role and Sign out. Shared mode only.',
  layout: 'stack',
  states: [
    {
      name: 'admin',
      render: () =>
        html`<wc-account-menu
          display-name="Ada Acme"
          email="owner@acme.example"
          role-name="admin"
        ></wc-account-menu>`,
    },
    {
      name: 'bookkeeper',
      render: () =>
        html`<wc-account-menu
          display-name="Cedar Systems Books"
          email="books@cedar.example"
          role-name="bookkeeper"
        ></wc-account-menu>`,
    },
    {
      name: 'read-only',
      render: () =>
        html`<wc-account-menu
          display-name="Juniper Labs Audit"
          email="audit@juniper.example"
          role-name="read_only"
        ></wc-account-menu>`,
    },
    {
      name: 'long-name',
      render: () =>
        html`<wc-account-menu
          display-name="Bartholomew Harbor-Vale Montgomery-Fitzwilliam the Third"
          email="bartholomew.harbor-vale.montgomery@harborandvale.example"
          role-name="bookkeeper"
          open
        ></wc-account-menu>`,
    },
    {
      name: 'open',
      render: () =>
        html`<wc-account-menu
          display-name="Ada Acme"
          email="owner@acme.example"
          role-name="admin"
          open
        ></wc-account-menu>`,
    },
  ],
};

export default preview;
