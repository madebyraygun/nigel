import { html } from 'lit';
import './wc-modal-gate.js';
import './wc-login-card.js';
import type { Preview } from '../../preview/types.js';

const preview: Preview = {
  id: 'wc-modal-gate',
  title: 'Modal Gate',
  group: 'Overlays',
  description:
    'A full-window gate in the top layer, above any dialog already open. Shown in place here; in the app it opens modal.',
  layout: 'stack',
  states: [
    {
      name: 'sign-in',
      render: () =>
        html`<wc-modal-gate .modal=${false} label="Sign in">
          <wc-login-card email="owner@acme.example"></wc-login-card>
        </wc-modal-gate>`,
    },
  ],
};

export default preview;
