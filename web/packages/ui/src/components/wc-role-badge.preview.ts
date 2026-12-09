import { html } from 'lit';
import './wc-role-badge.js';
import type { Preview } from '../../preview/types.js';

const preview: Preview = {
  id: 'wc-role-badge',
  title: 'Role Badge',
  group: 'Data',
  description: 'A signed-in user’s role as a small pill.',
  layout: 'grid',
  states: [
    { name: 'admin', render: () => html`<wc-role-badge role-name="admin"></wc-role-badge>` },
    {
      name: 'bookkeeper',
      render: () => html`<wc-role-badge role-name="bookkeeper"></wc-role-badge>`,
    },
    {
      name: 'read-only',
      render: () => html`<wc-role-badge role-name="read_only"></wc-role-badge>`,
    },
  ],
};

export default preview;
