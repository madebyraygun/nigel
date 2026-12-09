import { LitElement, html, css } from 'lit';
import { customElement, property, query } from 'lit/decorators.js';

/**
 * A full-window gate in the browser's top layer: a native `<dialog>` opened
 * with `showModal()` as it connects, so it sits above any modal already open
 * — a `wa-dialog` is one too — and leaves everything else inert.
 *
 * For a gate that has to cover a page it does not own. The top layer is
 * ordered by open time, so a gate rendered beside a screen's open dialog
 * would otherwise sit under it, with the dialog's own inertness shutting the
 * gate off. Escape does not close it: a gate is left by answering it.
 *
 * `modal` off opens it in place instead, which is what the preview uses so the
 * harness around it stays usable.
 */
@customElement('wc-modal-gate')
export class WcModalGate extends LitElement {
  static styles = css`
    :host {
      display: contents;
    }

    dialog {
      box-sizing: border-box;
      width: 100%;
      height: 100%;
      max-width: none;
      max-height: none;
      margin: 0;
      padding: 0;
      border: 0;
      overflow: auto;
      background: var(--wa-color-bg);
      color: var(--wa-color-text);
    }

    dialog::backdrop {
      background: var(--wa-color-bg);
    }

    :host(:not([modal])) dialog {
      position: static;
      height: auto;
    }
  `;

  /** Open in the top layer, over everything; off, open in place. */
  @property({ type: Boolean, reflect: true })
  modal = true;

  /** The dialog's accessible name. */
  @property({ type: String })
  label = '';

  @query('dialog')
  private dialog?: HTMLDialogElement;

  connectedCallback(): void {
    super.connectedCallback();
    // Moved or re-added: the dialog closed as it left, and opens again on top.
    if (this.hasUpdated) this.openDialog();
  }

  disconnectedCallback(): void {
    if (this.dialog?.open) this.dialog.close();
    super.disconnectedCallback();
  }

  protected firstUpdated(): void {
    this.openDialog();
  }

  private openDialog(): void {
    const dialog = this.dialog;
    if (!dialog || dialog.open || !this.isConnected) return;
    if (this.modal && typeof dialog.showModal === 'function') dialog.showModal();
    else dialog.setAttribute('open', '');
  }

  private handleCancel = (event: Event) => {
    event.preventDefault();
  };

  /** A browser may close a modal on a repeated Escape whatever cancel said; a gate does not go. */
  private handleClose = () => {
    queueMicrotask(() => this.openDialog());
  };

  render() {
    return html`<dialog
      aria-label=${this.label}
      @cancel=${this.handleCancel}
      @close=${this.handleClose}
    >
      <slot></slot>
    </dialog>`;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'wc-modal-gate': WcModalGate;
  }
}
