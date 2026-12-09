import { LitElement, html, css } from 'lit';
import { customElement, property } from 'lit/decorators.js';
import '@awesome.me/webawesome/dist/components/button/button.js';
import '@awesome.me/webawesome/dist/components/divider/divider.js';
import '@awesome.me/webawesome/dist/components/dropdown/dropdown.js';
import '@awesome.me/webawesome/dist/components/dropdown-item/dropdown-item.js';
import { controlsCss } from '@nigel/theme';
import './wc-monogram.js';
import './wc-role-badge.js';
import { roleLabel } from './wc-role-badge.js';

/**
 * Who is signed in, at the right end of the top bar: a monogram button that
 * opens a menu with the name, email and role, and Sign out.
 *
 * Shared mode only — the app does not render it in local mode, where there is
 * no account. Sign out is asked for with `nc-sign-out`; the app does it.
 */
@customElement('wc-account-menu')
export class WcAccountMenu extends LitElement {
  static styles = [
    controlsCss,
    css`
      :host {
        display: inline-flex;
        flex: none;
      }

      wc-monogram {
        --nc-monogram-size: 24px;
      }

      .who {
        display: grid;
        gap: 2px;
        max-width: 18rem;
        padding: var(--wa-space-xs) var(--wa-space-m) var(--wa-space-s);
        font-family: var(--wa-font-family-sans);
      }

      .name {
        font-weight: var(--wa-font-weight-semibold);
        color: var(--wa-color-text);
        overflow-wrap: anywhere;
      }

      .email {
        font-size: var(--wa-font-size-s);
        color: var(--wa-color-muted);
        overflow-wrap: anywhere;
        user-select: text;
        -webkit-user-select: text;
      }

      wc-role-badge {
        justify-self: start;
        margin-top: var(--wa-space-2xs);
      }
    `,
  ];

  @property({ type: String, attribute: 'display-name' })
  displayName = '';

  @property({ type: String })
  email = '';

  /** `admin`, `bookkeeper` or `read_only`. */
  @property({ type: String, attribute: 'role-name' })
  roleName = '';

  /** Whether the menu is showing; the trigger toggles it. */
  @property({ type: Boolean, reflect: true })
  open = false;

  private handleSelect = (event: CustomEvent<{ item: { value?: string } }>) => {
    if (event.detail.item.value !== 'sign-out') return;
    this.dispatchEvent(new CustomEvent('nc-sign-out', { bubbles: true, composed: true }));
  };

  private handleShow = () => {
    this.open = true;
  };

  private handleHide = () => {
    this.open = false;
  };

  render() {
    const name = this.displayName || this.email;
    return html`
      <wa-dropdown
        placement="bottom-end"
        ?open=${this.open}
        @wa-select=${this.handleSelect}
        @wa-show=${this.handleShow}
        @wa-hide=${this.handleHide}
      >
        <wa-button slot="trigger" appearance="plain" title=${name}>
          <wc-monogram name=${name} seed=${this.email}></wc-monogram>
          <span class="sr-only">Account: ${name}, ${roleLabel(this.roleName)}</span>
        </wa-button>
        <div class="who">
          <span class="name">${name}</span>
          ${this.displayName ? html`<span class="email">${this.email}</span>` : ''}
          <wc-role-badge role-name=${this.roleName}></wc-role-badge>
        </div>
        <wa-divider></wa-divider>
        <wa-dropdown-item value="sign-out">Sign out</wa-dropdown-item>
      </wa-dropdown>
    `;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'wc-account-menu': WcAccountMenu;
  }
  interface HTMLElementEventMap {
    'nc-sign-out': CustomEvent<void>;
  }
}
