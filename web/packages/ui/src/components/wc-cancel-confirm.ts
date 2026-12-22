import { LitElement, html, css, nothing } from 'lit';
import { customElement, property, query, state } from 'lit/decorators.js';
import { live } from 'lit/directives/live.js';
import '@awesome.me/webawesome/dist/components/dialog/dialog.js';
import '@awesome.me/webawesome/dist/components/button/button.js';
import '@awesome.me/webawesome/dist/components/textarea/textarea.js';
import { controlsCss } from '@nigel/theme';
import './wc-notice-bar.js';

/** One person a cancellation would email. */
export interface CancelRecipient {
  name: string | null;
  email: string;
  /** `signer`, `collaborator` or `cc` for a document; `to` or `cc` for an invoice. */
  role: string;
}

/** What the operator chose: email the recipients or not, and the note to add. */
export interface CancelChoice {
  email: boolean;
  note: string;
}

export interface CancelConfirmOptions {
  heading: string;
  /** What the cancellation does, said before anything is done. */
  message: string;
  recipients: CancelRecipient[];
  /** Set when the list is a guess the operator should check. */
  caution?: string;
  /** What else to know before confirming, shown whether or not anyone is emailed. */
  cautions?: string[];
  /** How the email opens, e.g. "Hi <their first name>,". */
  opening?: string;
  /** Shown under the note once one is typed: a saved template that leaves it out. */
  noteCaution?: string;
  /** Why nobody will be emailed, shown when `recipients` is empty. */
  nobody?: string;
  /** The main button, e.g. "Void and email". */
  confirmLabel: string;
  /** The button that cancels without email, e.g. "Void without email". */
  withoutEmailLabel: string;
  /** The main button when nobody will be emailed, e.g. "Void invoice". */
  aloneLabel: string;
}

function address(r: CancelRecipient): string {
  return r.name ? `${r.name} <${r.email}>` : r.email;
}

/**
 * The confirmation for a cancellation that emails people: a withdrawn
 * document or a voided invoice. It names everyone who will be emailed before
 * anything is done, takes an optional line to add to the email, and puts
 * cancelling without any email one button away.
 */
@customElement('wc-cancel-confirm')
export class WcCancelConfirm extends LitElement {
  static styles = [
    controlsCss,
    css`
      :host {
        font-family: var(--wa-font-family-sans);
      }

      p {
        margin: 0 0 var(--wa-space-s);
        color: var(--wa-color-text);
      }

      ul {
        margin: 0 0 var(--wa-space-m);
        padding-inline-start: var(--wa-space-l);
      }

      li {
        margin-bottom: var(--wa-space-2xs);
        overflow-wrap: anywhere;
      }

      .role {
        color: var(--wa-color-muted);
      }

      wc-notice-bar {
        display: block;
        margin-bottom: var(--wa-space-s);
      }

      [data-note-caution] {
        margin-top: var(--wa-space-s);
      }

      .footer {
        display: flex;
        flex-wrap: wrap;
        justify-content: flex-end;
        gap: var(--wa-space-s);
      }
    `,
  ];

  @property({ type: Boolean, reflect: true })
  open = false;

  @property({ type: String })
  heading = '';

  @property({ type: String })
  message = '';

  @property({ attribute: false })
  recipients: CancelRecipient[] = [];

  @property({ type: String })
  caution = '';

  @property({ type: String })
  nobody = '';

  @property({ attribute: false })
  cautions: string[] = [];

  @property({ type: String })
  opening = '';

  @property({ type: String, attribute: 'note-caution' })
  noteCaution = '';

  @property({ type: String, attribute: 'confirm-label' })
  confirmLabel = 'Confirm and email';

  @property({ type: String, attribute: 'without-email-label' })
  withoutEmailLabel = 'Confirm without email';

  @property({ type: String, attribute: 'alone-label' })
  aloneLabel = 'Confirm';

  @state()
  private note = '';

  @query('[data-cancel]')
  private cancelButton?: HTMLElement;

  /** Open the dialog and focus the safe choice. */
  show(): void {
    this.open = true;
    void this.updateComplete.then(() => this.cancelButton?.focus());
  }

  private finish(choice: CancelChoice | null): void {
    this.open = false;
    this.dispatchEvent(
      choice
        ? new CustomEvent<CancelChoice>('nc-confirm', {
            detail: choice,
            bubbles: true,
            composed: true,
          })
        : new CustomEvent('nc-cancel', { bubbles: true, composed: true }),
    );
  }

  private get emails(): boolean {
    return this.recipients.length > 0;
  }

  private handleConfirm = () => this.finish({ email: this.emails, note: this.note.trim() });
  private handleWithoutEmail = () => this.finish({ email: false, note: '' });
  private handleCancel = () => this.finish(null);

  private handleHide = (event: Event) => {
    if (event.target !== event.currentTarget) return;
    if (this.open) this.finish(null);
  };

  private handleNote = (event: Event) => {
    this.note = (event.target as HTMLTextAreaElement).value;
  };

  private renderEmail() {
    if (!this.emails) {
      return this.nobody ? html`<p data-nobody>${this.nobody}</p>` : nothing;
    }
    return html`
      ${this.caution
        ? html`<wc-notice-bar variant="warning" data-caution message=${this.caution}></wc-notice-bar>`
        : nothing}
      <p>It will email:</p>
      <ul data-recipients>
        ${this.recipients.map(
          (r) => html`<li>${address(r)} <span class="role">(${r.role})</span></li>`,
        )}
      </ul>
      ${this.opening
        ? html`<p data-opening>The email opens: <q>${this.opening}</q></p>`
        : nothing}
      <wa-textarea
        data-note
        label="Add a line to the email"
        hint="Optional, e.g. “A corrected version will follow.”"
        rows="2"
        resize="auto"
        maxlength="1000"
        .value=${live(this.note)}
        @input=${this.handleNote}
      ></wa-textarea>
      ${this.noteCaution && this.note.trim()
        ? html`<wc-notice-bar
            variant="warning"
            data-note-caution
            message=${this.noteCaution}
          ></wc-notice-bar>`
        : nothing}
    `;
  }

  render() {
    return html`
      <wa-dialog label=${this.heading} ?open=${this.open} @wa-hide=${this.handleHide}>
        <p data-message>${this.message}</p>
        ${this.cautions.map(
          (c) => html`<wc-notice-bar variant="warning" data-cautions message=${c}></wc-notice-bar>`,
        )}
        ${this.renderEmail()}
        <div slot="footer" class="footer">
          <wa-button data-cancel appearance="outlined" @click=${this.handleCancel}>
            Cancel
          </wa-button>
          ${this.emails
            ? html`<wa-button
                data-without-email
                appearance="outlined"
                variant="danger"
                @click=${this.handleWithoutEmail}
              >
                ${this.withoutEmailLabel}
              </wa-button>`
            : nothing}
          <wa-button data-confirm variant="danger" @click=${this.handleConfirm}>
            ${this.emails ? this.confirmLabel : this.aloneLabel}
          </wa-button>
        </div>
      </wa-dialog>
    `;
  }
}

/**
 * Mount a cancellation confirmation, resolve with the choice (or `null` for
 * Cancel), and clean up.
 */
export function cancelConfirmDialog(options: CancelConfirmOptions): Promise<CancelChoice | null> {
  const el = document.createElement('wc-cancel-confirm');
  el.heading = options.heading;
  el.message = options.message;
  el.recipients = options.recipients;
  el.caution = options.caution ?? '';
  el.nobody = options.nobody ?? '';
  el.cautions = options.cautions ?? [];
  el.opening = options.opening ?? '';
  el.noteCaution = options.noteCaution ?? '';
  el.confirmLabel = options.confirmLabel;
  el.withoutEmailLabel = options.withoutEmailLabel;
  el.aloneLabel = options.aloneLabel;
  document.body.appendChild(el);

  return new Promise<CancelChoice | null>((resolve) => {
    const settle = (choice: CancelChoice | null) => {
      el.remove();
      resolve(choice);
    };
    el.addEventListener(
      'nc-confirm',
      (event) => settle((event as CustomEvent<CancelChoice>).detail),
      { once: true },
    );
    el.addEventListener('nc-cancel', () => settle(null), { once: true });
    el.show();
  });
}

declare global {
  interface HTMLElementTagNameMap {
    'wc-cancel-confirm': WcCancelConfirm;
  }
}
