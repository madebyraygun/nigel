import { LitElement, html, css, nothing, type TemplateResult } from 'lit';
import { customElement, property } from 'lit/decorators.js';
import '@awesome.me/webawesome/dist/components/input/input.js';
import '@awesome.me/webawesome/dist/components/button/button.js';
import '@awesome.me/webawesome/dist/components/divider/divider.js';
import '@awesome.me/webawesome/dist/components/dropdown/dropdown.js';
import '@awesome.me/webawesome/dist/components/dropdown-item/dropdown-item.js';
import { controlsCss } from '@nigel/theme';

/** One row of the contacts repeater. */
export interface ClientFormContact {
  email: string;
  name: string;
  title: string;
}

export interface ClientFormValue {
  name: string;
  /**
   * Every address, in order. The one at `billingIndex` is the invoice's `To`
   * and the address every list shows; the rest are copied on every invoice.
   *
   * There is no separate Email field. `POST`/`PATCH /api/clients` accept
   * `email` *or* `contacts` and refuse both, so a form carrying both controls
   * would have to decide which one wins — and the list is the more general of
   * the two.
   */
  contacts: ClientFormContact[];
  /** Which contact is the billing recipient. Meaningless on an empty list. */
  billingIndex: number;
  billingAddress: string;
  notes: string;
}

export interface ClientFormErrors {
  name?: string;
  /** Keyed by row index, so a refusal lands beside the address it is about. */
  contacts?: Record<number, string>;
}

export interface NcClientFormChangeDetail {
  value: ClientFormValue;
}

export const EMPTY_CONTACT: ClientFormContact = {
  email: '',
  name: '',
  title: '',
};

export const EMPTY_CLIENT_FORM: ClientFormValue = {
  name: '',
  contacts: [],
  billingIndex: 0,
  billingAddress: '',
  notes: '',
};

/**
 * What the form can refuse before the server sees it.
 *
 * Only the name, because that is the only field `add_client` requires. The
 * email is deliberately **not** shape-checked: `nigel client add` does not
 * check it either, and `client_manager.rs` says as much — a web form that
 * rejected an address the CLI accepts would make the two surfaces disagree
 * about what a client is.
 */
export function validateClientForm(value: ClientFormValue): ClientFormErrors {
  const errors: ClientFormErrors = {};
  if (value.name.trim() === '') errors.name = 'Name is required';

  const contacts: Record<number, string> = {};
  const seen = new Map<string, number>();
  value.contacts.forEach((contact, index) => {
    const email = contact.email.trim();
    if (email === '') {
      contacts[index] = 'An email address is required';
      return;
    }
    // Case-insensitive, because that is what the database's unique index is
    // and a duplicate address is a duplicate delivery, not a second recipient.
    const key = email.toLowerCase();
    if (seen.has(key)) {
      contacts[index] = 'This address is already on the list';
      return;
    }
    seen.set(key, index);
  });
  if (Object.keys(contacts).length > 0) errors.contacts = contacts;

  return errors;
}

/** What a row menu item does, as its `value`. */
type RowAction = 'billing' | 'up' | 'down' | 'remove';

/**
 * The client add/edit field group: the name, the contacts as one small table,
 * then the billing address and notes side by side.
 *
 * Each contact is one row: a To or Cc tag, its name, title and email in
 * inputs that read as text until touched, and a ••• menu that sends invoices
 * to the row, moves it up or down, or removes it. The menu is a `wa-dropdown`,
 * so every one of those is reachable from the keyboard; a drag handle would
 * have no keyboard equivalent, which is `wc-line-items`' reasoning too. Focus
 * follows the contact a menu item acted on, and after a removal it lands on
 * the nearest row left, or on Add contact once there is none.
 *
 * The email carries inline helper text because `client_missing_email` is the
 * send failure most likely to be hit and the cheapest one to prevent: an
 * invoice for a client with no address refuses at precheck, before any network
 * call, and the only fix is here.
 */
@customElement('wc-client-form')
export class WcClientForm extends LitElement {
  static styles = [
    controlsCss,
    css`
      :host {
        display: block;
        container-type: inline-size;
        font-family: var(--wa-font-family-sans);
        color: var(--wa-color-text);
      }

      .fields {
        display: grid;
        gap: var(--wa-space-m);
        min-width: 0;
      }

      .error {
        margin: var(--wa-space-2xs) 0 0;
        color: var(--wa-color-danger);
        font-size: var(--wa-font-size-s);
      }

      .hint {
        margin: var(--wa-space-2xs) 0 0;
        color: var(--wa-color-muted);
        font-size: var(--wa-font-size-xs, 12px);
        line-height: 17px;
      }

      /* Set as a wa-input's label is, so every group reads as one more field. */
      .label {
        display: block;
        margin: 0 0 6px;
        font-size: var(--wa-font-size-base);
        font-weight: var(--wa-form-control-label-font-weight);
        color: var(--wa-form-control-label-color);
      }

      /*
       * Plain textareas rather than wa-textarea: Web Awesome's auto-sizing one
       * needs a ResizeObserver, which jsdom has not got, and the component-first
       * workflow means every state of this form is mounted in a jsdom axe run.
       */
      .stacked {
        display: grid;
        min-width: 0;
      }

      .stacked .label {
        margin: 0 0 6px;
      }

      textarea {
        font: inherit;
        font-size: max(1em, var(--nc-font-size-field-floor));
        width: 100%;
        min-height: 76px;
        box-sizing: border-box;
        padding: 7px 10px;
        border: 1px solid var(--wa-color-border);
        border-radius: var(--wa-radius-m);
        background: var(--wa-form-control-background-color);
        color: inherit;
        line-height: 20px;
        resize: vertical;
      }

      /* Billing address and notes side by side, stacked once the form is
         narrower than 560px. */
      .pair {
        display: grid;
        grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
        gap: var(--wa-space-m);
      }

      @container (max-width: 559px) {
        .pair {
          grid-template-columns: minmax(0, 1fr);
        }
      }

      /* One list with one border; rows are split by a hairline. It does not
         clip, so a row menu can hang below the last row. */
      .list {
        overflow: visible;
        border: 1px solid var(--wa-color-border);
        border-radius: 8px;
        background: var(--wa-form-control-background-color);
      }

      .row {
        display: grid;
        grid-template-columns: 34px minmax(0, 1fr) 28px;
        align-items: center;
        gap: 0 6px;
        padding: 6px 6px 6px 10px;
      }

      .row + .row {
        border-top: 1px solid var(--wa-color-border-soft);
      }

      .row:last-child {
        border-radius: 0 0 7px 7px;
      }

      .row.head {
        padding-block: 7px 5px;
        border-radius: 7px 7px 0 0;
        background: var(--wa-color-surface-alt);
        color: var(--wa-color-muted);
        font-size: var(--wa-font-size-xs, 12px);
      }

      .row.head .cells span {
        padding: 0 7px;
      }

      /* Every other row tinted, so the eye can follow a line across. */
      .row.alt {
        background: color-mix(
          in srgb,
          var(--wa-color-surface-alt) 55%,
          var(--wa-form-control-background-color)
        );
      }

      .cells {
        display: grid;
        grid-template-columns: minmax(0, 8fr) minmax(0, 9fr) minmax(0, 13fr);
        gap: 0 4px;
        min-width: 0;
      }

      .tag {
        height: 18px;
        border-radius: 4px;
        font-size: 11px;
        font-weight: 600;
        line-height: 18px;
        text-align: center;
        color: var(--wa-color-muted);
      }

      .tag.to {
        background: var(--nc-color-selected-bg);
        color: var(--wa-color-brand);
      }

      /* A field that reads as text until it is pointed at or focused. */
      .cell {
        box-sizing: border-box;
        min-width: 0;
        width: 100%;
        height: 28px;
        margin: 0;
        padding: 0 6px;
        border: 1px solid transparent;
        border-radius: 6px;
        background: transparent;
        color: var(--wa-color-text);
        font: inherit;
        font-size: max(var(--wa-font-size-base), var(--nc-font-size-field-floor));
        text-overflow: ellipsis;
      }

      .cell.name {
        font-weight: 500;
      }

      .cell.title {
        color: var(--wa-color-muted);
      }

      .cell::placeholder {
        color: var(--wa-color-muted);
        opacity: 0.75;
        font-weight: 400;
      }

      .cell:hover:not(:disabled):not(:focus) {
        background: var(--wa-color-surface-alt);
        border-color: var(--wa-color-border-soft);
      }

      .cell:focus {
        outline: none;
        background: var(--wa-form-control-background-color);
        border-color: var(--wa-color-brand);
        box-shadow: 0 0 0 2px color-mix(in srgb, var(--wa-color-brand) 25%, transparent);
        text-overflow: clip;
      }

      .cell[aria-invalid='true'] {
        border-color: var(--wa-color-danger);
      }

      /* Under the row's fields, lined up with the Email column. */
      .row .error {
        grid-column: 2;
        margin: 0;
        padding: 3px 0 0 calc((100% - 8px) * 17 / 30 + 8px);
        font-size: var(--wa-font-size-xs, 12px);
      }

      .add {
        margin-top: var(--wa-space-xs);
      }

      /*
       * A phone: each contact stacks on three full-width lines — Name with
       * its tag and ••• on the right, Title, then Email — and the column
       * header goes, since there are no columns left to label. The Name line
       * alone stops 88px short of the row's edge, for the tag and the button.
       */
      @container (max-width: 480px) {
        .row.head {
          display: none;
        }

        .row {
          grid-template-columns: minmax(0, 1fr) 36px 44px;
          grid-template-areas:
            'name tag more'
            'title title title'
            'email email email'
            'error error error';
          column-gap: 4px;
          row-gap: 2px;
          padding: 6px 0 8px 8px;
        }

        .row.head + .row {
          border-top: 0;
          border-top-left-radius: 7px;
          border-top-right-radius: 7px;
        }

        .cells {
          display: contents;
        }

        .cell {
          height: 34px;
          padding: 0 8px;
          font-size: max(var(--wa-font-size-lg), var(--nc-font-size-field-floor));
        }

        .cell.name {
          grid-area: name;
        }

        .cell.title {
          grid-area: title;
          width: calc(100% - 8px);
        }

        .cell.email {
          grid-area: email;
          width: calc(100% - 8px);
        }

        .tag {
          grid-area: tag;
        }

        /* The theme owns a button's height, so the 28px pill reaches the
           44px touch minimum through a taller target. It stops at the top of
           the Title line and takes the rest from the padding above. */
        .row wa-button[data-row-actions] {
          grid-area: more;
          position: relative;
          width: 44px;
        }

        .row wa-button[data-row-actions]::after {
          content: '';
          position: absolute;
          inset: -11px 0 -5px;
        }

        wa-dropdown::part(menu) {
          width: 230px;
        }

        wa-dropdown-item {
          font-size: 15px;
          padding: 10px;
        }

        .row .error {
          grid-area: error;
          padding: 2px 8px 0;
          font-size: var(--wa-font-size-s);
        }

        .add {
          position: relative;
          margin-block: 10px 8px;
          font-size: 15px;
        }

        .add::after {
          content: '';
          position: absolute;
          inset: -8px 0;
        }

        .hint {
          font-size: var(--wa-font-size-s);
        }
      }
    `,
  ];

  @property({ attribute: false })
  value: ClientFormValue = EMPTY_CLIENT_FORM;

  @property({ attribute: false })
  errors: ClientFormErrors = {};

  @property({ type: Boolean })
  disabled = false;

  /**
   * Where focus goes once the change a row action emitted has rendered: a
   * row's Name, a row's ••• button, or Add contact. Applied after
   * `wa-dropdown` has handed focus back to its own trigger, which belongs to
   * the row position rather than the contact, or is gone with a removed row.
   */
  private pendingFocus: string | null = null;

  private resizeObserver: ResizeObserver | null = null;

  connectedCallback(): void {
    super.connectedCallback();
    if (typeof ResizeObserver === 'undefined') return;
    this.resizeObserver = new ResizeObserver(this.syncTitles);
    this.resizeObserver.observe(this);
  }

  disconnectedCallback(): void {
    super.disconnectedCallback();
    this.resizeObserver?.disconnect();
    this.resizeObserver = null;
  }

  protected updated(): void {
    this.syncTitles();
    if (this.pendingFocus === null) return;
    const target = this.renderRoot.querySelector<HTMLElement>(this.pendingFocus);
    if (!target) return;
    this.pendingFocus = null;
    target.focus();
  }

  private focusName(row: number): string {
    return `[data-contact-name][data-row="${row}"]`;
  }

  /** A cut-off value is offered in full as the field's tooltip, and only then. */
  private syncTitles = (): void => {
    for (const input of this.renderRoot.querySelectorAll<HTMLInputElement>('input.cell')) {
      if (input.value !== '' && input.scrollWidth > input.clientWidth) input.title = input.value;
      else input.removeAttribute('title');
    }
  };

  private emit(next: Partial<ClientFormValue>): void {
    this.dispatchEvent(
      new CustomEvent<NcClientFormChangeDetail>('nc-client-form-change', {
        detail: { value: { ...this.value, ...next } },
        bubbles: true,
        composed: true,
      }),
    );
  }

  private handleField(field: 'name' | 'billingAddress' | 'notes') {
    return (event: Event) => {
      const input = event.target as HTMLInputElement;
      this.emit({ [field]: input.value } as Partial<ClientFormValue>);
    };
  }

  private handleContactField(index: number, field: keyof ClientFormContact) {
    return (event: Event) => {
      const input = event.target as HTMLInputElement;
      const contacts = this.value.contacts.map((contact, i) =>
        i === index ? { ...contact, [field]: input.value } : contact,
      );
      this.emit({ contacts });
    };
  }

  private addContact = (): void => {
    this.pendingFocus = this.focusName(this.value.contacts.length);
    this.emit({ contacts: [...this.value.contacts, { ...EMPTY_CONTACT }] });
  };

  private removeContact(index: number): void {
    const contacts = this.value.contacts.filter((_, i) => i !== index);
    // The billing row follows what is left rather than pointing past the end.
    const billingIndex =
      index < this.value.billingIndex
        ? this.value.billingIndex - 1
        : Math.min(this.value.billingIndex, Math.max(contacts.length - 1, 0));
    this.pendingFocus =
      contacts.length === 0
        ? '[data-add-contact]'
        : this.focusName(Math.min(index, contacts.length - 1));
    this.emit({ contacts, billingIndex });
  }

  private moveContact(index: number, delta: number): void {
    const target = index + delta;
    if (target < 0 || target >= this.value.contacts.length) return;
    const contacts = [...this.value.contacts];
    [contacts[index], contacts[target]] = [contacts[target], contacts[index]];
    let billingIndex = this.value.billingIndex;
    if (billingIndex === index) billingIndex = target;
    else if (billingIndex === target) billingIndex = index;
    this.pendingFocus = `[data-row-actions="${target}"]`;
    this.emit({ contacts, billingIndex });
  }

  private handleRowAction(index: number) {
    return (event: CustomEvent<{ item: { value?: string } }>): void => {
      switch (event.detail.item.value as RowAction | undefined) {
        case 'billing':
          this.emit({ billingIndex: index });
          return;
        case 'up':
          this.moveContact(index, -1);
          return;
        case 'down':
          this.moveContact(index, 1);
          return;
        case 'remove':
          this.removeContact(index);
          return;
      }
    };
  }

  /** Only what does something for this row, with a separator between groups. */
  private renderMenuItems(index: number): TemplateResult[] {
    const last = this.value.contacts.length - 1;
    const groups: TemplateResult[][] = [
      this.value.billingIndex === index
        ? []
        : [
            html`<wa-dropdown-item value="billing" data-billing=${index}
              >Send invoices here</wa-dropdown-item
            >`,
          ],
      [
        ...(index > 0
          ? [html`<wa-dropdown-item value="up" data-move-up=${index}>Move up</wa-dropdown-item>`]
          : []),
        ...(index < last
          ? [
              html`<wa-dropdown-item value="down" data-move-down=${index}
                >Move down</wa-dropdown-item
              >`,
            ]
          : []),
      ],
      [
        html`<wa-dropdown-item value="remove" variant="danger" data-remove-contact=${index}
          >Remove contact</wa-dropdown-item
        >`,
      ],
    ];
    return groups
      .filter((group) => group.length > 0)
      .flatMap((group, i) => (i === 0 ? group : [html`<wa-divider></wa-divider>`, ...group]));
  }

  private renderContact(contact: ClientFormContact, index: number) {
    const error = this.errors.contacts?.[index];
    const billing = this.value.billingIndex === index;
    const n = index + 1;
    const who = contact.name.trim() || contact.email.trim() || `contact ${n}`;
    const label = (what: string) => `${what} for contact ${n}`;
    const tagId = `contact-tag-${index}`;
    const errorId = `contact-error-${index}`;
    return html`
      <div class="row ${index % 2 === 1 ? 'alt' : ''}" data-contact=${index}>
        <span class="tag ${billing ? 'to' : ''}" id=${tagId} data-tag
          >${billing ? 'To' : 'Cc'}</span
        >
        <div class="cells">
          <input
            class="cell name"
            data-contact-name
            data-row=${index}
            autocomplete="off"
            spellcheck="false"
            placeholder="Name"
            aria-label=${label('Name')}
            aria-describedby=${tagId}
            .value=${contact.name}
            ?disabled=${this.disabled}
            @input=${this.handleContactField(index, 'name')}
          />
          <input
            class="cell title"
            data-contact-title
            data-row=${index}
            autocomplete="off"
            spellcheck="false"
            placeholder="Title"
            aria-label=${label('Title')}
            aria-describedby=${tagId}
            .value=${contact.title}
            ?disabled=${this.disabled}
            @input=${this.handleContactField(index, 'title')}
          />
          <input
            class="cell email"
            data-contact-email
            data-row=${index}
            type="email"
            autocomplete="off"
            spellcheck="false"
            placeholder="Email"
            aria-label=${label('Email')}
            aria-describedby=${error ? `${tagId} ${errorId}` : tagId}
            aria-invalid=${error ? 'true' : nothing}
            .value=${contact.email}
            ?disabled=${this.disabled}
            @input=${this.handleContactField(index, 'email')}
          />
        </div>
        <wa-dropdown
          placement="bottom-end"
          data-row-menu=${index}
          @wa-select=${this.handleRowAction(index)}
        >
          <wa-button
            slot="trigger"
            appearance="plain"
            size="s"
            data-row-actions=${index}
            ?disabled=${this.disabled}
            ><span aria-hidden="true">•••</span
            ><span class="sr-only">Actions for ${who}</span></wa-button
          >
          ${this.renderMenuItems(index)}
        </wa-dropdown>
        ${
          error
            ? html`<p class="error" role="alert" id=${errorId} data-contact-error=${index}>${error}</p>`
            : nothing
        }
      </div>
    `;
  }

  render() {
    const contacts = this.value.contacts;
    const noAddress = contacts.every((c) => c.email.trim() === '');

    return html`
      <div class="fields">
        <div>
          <wa-input
            data-name
            label="Name"
            autocomplete="off"
            spellcheck="false"
            value=${this.value.name}
            ?disabled=${this.disabled}
            @input=${this.handleField('name')}
          ></wa-input>
          ${
            this.errors.name ? html`<p class="error" role="alert">${this.errors.name}</p>` : nothing
          }
        </div>

        <div role="group" aria-labelledby="contacts-label">
          <span class="label" id="contacts-label">Contacts</span>
          ${
            contacts.length > 0
              ? html`<div class="list" data-contact-list>
                  <div class="row head" aria-hidden="true">
                    <span></span>
                    <div class="cells"><span>Name</span><span>Title</span><span>Email</span></div>
                    <span></span>
                  </div>
                  ${contacts.map((contact, index) => this.renderContact(contact, index))}
                </div>`
              : nothing
          }
          ${
            noAddress
              ? html`<p class="hint" data-email-hint>
                  An invoice cannot be sent to a client with no email address.
                </p>`
              : nothing
          }
          <wa-button
            class="add"
            data-add-contact
            variant="brand"
            appearance="plain"
            size="s"
            ?disabled=${this.disabled}
            @click=${this.addContact}
            ><span aria-hidden="true">+ </span>Add contact</wa-button
          >
          ${
            contacts.length >= 2 && !noAddress
              ? html`<p class="hint" data-to-hint>
                  Invoices go to the To contact. The others are copied.
                </p>`
              : nothing
          }
        </div>

        <div class="pair">
          <label class="stacked">
            <span class="label">Billing address</span>
            <textarea
              data-address
              rows="3"
              autocomplete="off"
              .value=${this.value.billingAddress}
              ?disabled=${this.disabled}
              @input=${this.handleField('billingAddress')}
            ></textarea>
          </label>

          <label class="stacked">
            <span class="label">Notes</span>
            <textarea
              data-notes
              rows="3"
              .value=${this.value.notes}
              ?disabled=${this.disabled}
              @input=${this.handleField('notes')}
            ></textarea>
          </label>
        </div>
      </div>
    `;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'wc-client-form': WcClientForm;
  }
  interface HTMLElementEventMap {
    'nc-client-form-change': CustomEvent<NcClientFormChangeDetail>;
  }
}
