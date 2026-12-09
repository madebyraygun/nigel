import { LitElement, html, css } from 'lit';
import { customElement, property } from 'lit/decorators.js';

/** A signed-in user's role, as the server spells it. */
export type NcRole = 'admin' | 'bookkeeper' | 'read_only';

const ROLE_LABELS: Record<NcRole, string> = {
  admin: 'Admin',
  bookkeeper: 'Bookkeeper',
  read_only: 'Read-only',
};

/** The word a person reads for a role. An unknown role is shown as the server sent it. */
export function roleLabel(role: string): string {
  return ROLE_LABELS[role as NcRole] ?? role;
}

/**
 * A user's role as a small pill: Admin, Bookkeeper or Read-only.
 *
 * The word carries the meaning; the admin pill's brand edge is a second cue,
 * never the only one (WCAG 1.4.1).
 */
@customElement('wc-role-badge')
export class WcRoleBadge extends LitElement {
  static styles = css`
    :host {
      display: inline-block;
    }

    .badge {
      display: inline-block;
      padding: 0 var(--wa-space-xs);
      border: 1px solid var(--wa-color-border);
      border-radius: var(--wa-radius-pill);
      font-family: var(--wa-font-family-sans);
      font-size: var(--wa-font-size-xs, 11px);
      line-height: 1.7;
      white-space: nowrap;
      color: var(--wa-color-muted);
    }

    :host([role-name='admin']) .badge {
      border-color: var(--wa-color-brand);
      color: var(--wa-color-text);
    }
  `;

  /** `admin`, `bookkeeper` or `read_only`. */
  @property({ type: String, reflect: true, attribute: 'role-name' })
  roleName = '';

  render() {
    if (this.roleName === '') return html``;
    return html`<span class="badge" part="badge">${roleLabel(this.roleName)}</span>`;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'wc-role-badge': WcRoleBadge;
  }
}
