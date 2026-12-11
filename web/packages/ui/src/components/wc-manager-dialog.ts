import { LitElement, html, css, nothing } from 'lit';
import { customElement, property, state } from 'lit/decorators.js';
import '@awesome.me/webawesome/dist/components/dialog/dialog.js';
import '@awesome.me/webawesome/dist/components/button/button.js';
import { controlsCss } from '@nigel/theme';

/**
 * The frame around a manager's add/edit form: heading, fields, an error line,
 * Save and Cancel.
 *
 * Editing happens in a dialog rather than an inline panel for three reasons
 * that all point the same way. The rule form is tall enough — pattern, match
 * type, category, vendor, priority, and a live preview of what the pattern
 * matches — that inline it would push the list it is about off the screen.
 * Delete is already a dialog, so this keeps one overlay idiom per screen rather
 * than two. And a save that comes back `409 duplicate_name` has to say so next
 * to the field that caused it, which means keeping the message, the field and
 * the button inside one focus scope.
 *
 * The fields themselves are slotted: this component knows nothing about
 * accounts, categories or rules.
 *
 * It opens and closes with `wa-dialog`'s own animation, as the register's
 * `wc-transaction-dialog` does, and the motion tokens zero it under reduced
 * motion. A dialog mounted already open still animates: `wa-dialog` shows
 * without animating when it starts open, so the open is handed to it one
 * update later. A screen that wants the close animated too keeps the dialog
 * mounted with `open` false and clears its contents on `nc-manager-closed`,
 * which fires once the hide has finished.
 *
 * A form taller than the window scrolls inside the body while the heading and
 * the buttons stay put. While it overflows, a rule above the buttons shows
 * where the scrolled content ends; without it the last field reads as covered
 * by the buttons rather than scrolled under them. `wide` is the 720px frame a
 * form laid out in columns needs, such as the client form's contacts table.
 */
@customElement('wc-manager-dialog')
export class WcManagerDialog extends LitElement {
  static styles = [
    controlsCss,
    css`
      :host {
        font-family: var(--wa-font-family-sans);
      }

      .error {
        margin: 0 0 var(--wa-space-m);
        padding: 8px 12px;
        border: 1px solid var(--wa-color-danger);
        border-radius: var(--wa-radius-md);
        background: var(--wa-color-danger-fill-quiet);
        color: var(--wa-color-danger);
        font-size: var(--nc-font-size-control);
      }

      /* The fields wrap to the dialog's width; nothing inside may widen it. */
      wa-dialog::part(body) {
        min-width: 0;
      }

      :host([wide]) wa-dialog {
        --width: min(720px, calc(100vw - 32px));
        --spacing: 20px;
      }

      :host([overflowing]) wa-dialog::part(footer) {
        border-top: 1px solid var(--wa-color-border-soft);
        padding-block-start: var(--wa-space-s);
      }

      .footer {
        display: flex;
        justify-content: flex-end;
        gap: var(--wa-space-s);
      }
    `,
  ];

  @property({ type: Boolean, reflect: true })
  open = false;

  @property({ type: String })
  heading = '';

  @property({ type: String, attribute: 'confirm-label' })
  confirmLabel = 'Save';

  @property({ type: String, attribute: 'cancel-label' })
  cancelLabel = 'Cancel';

  /** A request in flight: Save reads as working and cannot be pressed twice. */
  @property({ type: Boolean, reflect: true })
  busy = false;

  /** The 720px frame, for a form laid out in columns. */
  @property({ type: Boolean, reflect: true })
  wide = false;

  /** The body is taller than the room it has, so it scrolls. */
  @property({ type: Boolean, reflect: true })
  overflowing = false;

  /** The server's answer to the last save, rendered beside the fields. */
  @property({ type: String })
  error: string | null = null;

  /** What `wa-dialog` is told; trails `open` by one update on first mount. */
  @state()
  private shown = false;

  private body: HTMLElement | null = null;
  private resizeObserver: ResizeObserver | null = null;

  protected firstUpdated(): void {
    if (this.open) void this.updateComplete.then(() => (this.shown = this.open));
  }

  protected updated(): void {
    this.watchBody();
  }

  disconnectedCallback(): void {
    super.disconnectedCallback();
    this.resizeObserver?.disconnect();
    this.resizeObserver = null;
    this.body?.removeEventListener('scroll', this.measure);
    this.body = null;
  }

  /**
   * The body part lives in wa-dialog's shadow root, which renders after ours.
   * Nothing here measures during an update: a ResizeObserver reports once when
   * it starts watching and again on every resize, and the scroll listener
   * covers the rest, so `overflowing` is only ever set from outside one.
   */
  private watchBody(): void {
    const dialog = this.renderRoot.querySelector('wa-dialog');
    const body = dialog?.shadowRoot?.querySelector<HTMLElement>('[part~="body"]') ?? null;
    if (!body || body === this.body) return;
    this.body?.removeEventListener('scroll', this.measure);
    this.body = body;
    body.addEventListener('scroll', this.measure, { passive: true });
    this.observe();
  }

  /** The body and what is slotted into it, which changes when a form replaces a spinner. */
  private observe = (): void => {
    this.resizeObserver?.disconnect();
    if (!this.body || typeof ResizeObserver === 'undefined') return;
    this.resizeObserver = new ResizeObserver(this.measure);
    this.resizeObserver.observe(this.body);
    const slot = this.renderRoot.querySelector<HTMLSlotElement>('slot:not([name])');
    for (const child of slot?.assignedElements() ?? []) this.resizeObserver.observe(child);
  };

  private measure = (): void => {
    const body = this.body;
    const overflowing = body !== null && body.scrollHeight > body.clientHeight + 1;
    if (overflowing !== this.overflowing) this.overflowing = overflowing;
  };

  protected willUpdate(changed: Map<PropertyKey, unknown>): void {
    if (changed.has('open') && this.hasUpdated) this.shown = this.open;
  }

  private emit(name: string): void {
    this.dispatchEvent(new CustomEvent(name, { bubbles: true, composed: true }));
  }

  private handleSave = () => {
    if (this.busy) return;
    this.emit('nc-manager-save');
  };

  private handleCancel = () => this.emit('nc-manager-cancel');

  /** wa-dialog's own dismissals — Esc, the backdrop, the close button. */
  private handleHide = (event: Event) => {
    // wa-dialog re-targets some inner events; only its own count.
    if (event.target !== event.currentTarget) return;
    if (this.open) this.emit('nc-manager-cancel');
  };

  private handleAfterShow = (event: Event) => {
    if (event.target !== event.currentTarget) return;
    this.watchBody();
    this.measure();
  };

  private handleAfterHide = (event: Event) => {
    if (event.target !== event.currentTarget) return;
    this.emit('nc-manager-closed');
  };

  render() {
    return html`
      <wa-dialog
        label=${this.heading}
        ?open=${this.shown}
        @wa-hide=${this.handleHide}
        @wa-after-hide=${this.handleAfterHide}
        @wa-after-show=${this.handleAfterShow}
      >
        ${this.error
          ? html`<p class="error" role="alert">${this.error}</p>`
          : nothing}
        <slot @slotchange=${this.observe}></slot>
        <div slot="footer" class="footer">
          <wa-button
            data-cancel
            appearance="outlined"
            ?disabled=${this.busy}
            @click=${this.handleCancel}
          >
            ${this.cancelLabel}
          </wa-button>
          <wa-button
            data-save
            variant="brand"
            ?disabled=${this.busy}
            @click=${this.handleSave}
          >
            ${this.busy ? 'Saving…' : this.confirmLabel}
          </wa-button>
        </div>
      </wa-dialog>
    `;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'wc-manager-dialog': WcManagerDialog;
  }
}
