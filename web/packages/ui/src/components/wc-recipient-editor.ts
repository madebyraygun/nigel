import { LitElement, html, css, nothing } from 'lit';
import { customElement, property } from 'lit/decorators.js';
import '@awesome.me/webawesome/dist/components/input/input.js';
import '@awesome.me/webawesome/dist/components/button/button.js';
import { controlsCss } from '@nigel/theme';

export interface RecipientValue {
  name: string;
  email: string;
}

export interface RecipientEditorValue {
  signer: RecipientValue;
  collaborators: RecipientValue[];
  /** People copied on the signing: a read-only link and every update, no response. */
  cc: RecipientValue[];
}

export interface RecipientContactOption {
  name: string | null;
  email: string;
  isBilling: boolean;
}

export interface RecipientErrors {
  signerName?: string;
  signerEmail?: string;
  /** Keyed by collaborator index, so a refusal lands beside its row. */
  collaborators?: Record<number, string>;
  /** Keyed by CC index. */
  cc?: Record<number, string>;
  /** More CCs than one send can copy. */
  ccLimit?: string;
  duplicate?: string;
}

/**
 * The CCs of a value, empty when a caller built the value without them, so
 * an older caller or fixture renders as copying nobody instead of throwing.
 */
export function ccOf(value: Pick<RecipientEditorValue, 'cc'>): RecipientValue[] {
  return Array.isArray(value.cc) ? value.cc : [];
}

/** The most people one send can copy; the server refuses more. */
export const MAX_CCS = 10;

export interface NcRecipientsChangeDetail {
  value: RecipientEditorValue;
}

const BLANK: RecipientValue = { name: '', email: '' };

/**
 * The billing contact as signer, and `cc` — the people the last sent version
 * copied, so a revised document copies them again unless they are removed.
 */
export function defaultRecipients(
  contacts: RecipientContactOption[],
  cc: RecipientValue[] = [],
): RecipientEditorValue {
  const billing = contacts.find((contact) => contact.isBilling);
  return {
    signer: billing ? { name: billing.name ?? '', email: billing.email } : { ...BLANK },
    collaborators: [],
    cc: cc.map((r) => ({ name: r.name, email: r.email })),
  };
}

function emailProblem(email: string): string | undefined {
  const trimmed = email.trim();
  if (trimmed === '') return 'Enter an email address';
  if (!trimmed.includes('@')) return 'An email address needs an @';
  return undefined;
}

/**
 * What the editor can refuse before the server sees it. The signer must be
 * named because accepting means typing that name.
 */
export function validateRecipients(value: RecipientEditorValue): RecipientErrors {
  const errors: RecipientErrors = {};
  if (value.signer.name.trim() === '') errors.signerName = 'The signer needs a name';
  const signerEmail = emailProblem(value.signer.email);
  if (signerEmail) errors.signerEmail = signerEmail;

  const problems = (list: RecipientValue[]): Record<number, string> => {
    const found: Record<number, string> = {};
    list.forEach((recipient, index) => {
      const problem = emailProblem(recipient.email);
      if (problem) found[index] = problem;
    });
    return found;
  };
  const collaborators = problems(value.collaborators);
  if (Object.keys(collaborators).length > 0) errors.collaborators = collaborators;
  const cc = problems(ccOf(value));
  if (Object.keys(cc).length > 0) errors.cc = cc;
  if (ccOf(value).length > MAX_CCS) {
    errors.ccLimit = `A document can copy at most ${MAX_CCS} people; remove ${ccOf(value).length - MAX_CCS}.`;
  }

  const seen = new Set<string>();
  for (const recipient of [value.signer, ...value.collaborators, ...ccOf(value)]) {
    const key = recipient.email.trim().toLowerCase();
    if (key === '') continue;
    if (seen.has(key)) {
      errors.duplicate = `${recipient.email.trim()} is listed more than once`;
      break;
    }
    seen.add(key);
  }

  return errors;
}

/**
 * Who a document is sent to: exactly one signer, never removable, any number
 * of collaborators, typed in or picked from the client's contacts, and any
 * number of CCs, who follow the signing on a read-only page.
 *
 * Controlled, like the other form components: it renders `value` and emits
 * the whole value on every edit.
 */
@customElement('wc-recipient-editor')
export class WcRecipientEditor extends LitElement {
  static styles = [
    controlsCss,
    css`
      :host {
        display: block;
        font-family: var(--wa-font-family-sans);
        color: var(--wa-color-text);
      }

      .fields {
        display: grid;
        gap: var(--wa-space-m);
      }

      fieldset {
        display: grid;
        gap: var(--wa-space-s);
        margin: 0;
        padding: var(--wa-space-s);
        border: 1px solid var(--wa-color-border);
        border-radius: var(--wa-radius-m);
        justify-items: start;
      }

      legend {
        font-size: var(--wa-font-size-s);
        font-weight: var(--wa-font-weight-medium);
      }

      .row {
        display: grid;
        grid-template-columns: 1fr 1fr auto;
        gap: var(--wa-space-xs);
        align-items: end;
        width: 100%;
      }

      .signer {
        grid-template-columns: 1fr 1fr;
        align-items: start;
      }

      .hint {
        margin: 0;
        color: var(--wa-color-muted);
        font-size: var(--wa-font-size-s);
      }

      .actions {
        display: flex;
        flex-wrap: wrap;
        gap: var(--wa-space-xs);
      }

      .error {
        margin: var(--wa-space-2xs) 0 0;
        color: var(--wa-color-danger);
        font-size: var(--wa-font-size-s);
      }
    `,
  ];

  @property({ attribute: false })
  value: RecipientEditorValue = { signer: { name: '', email: '' }, collaborators: [], cc: [] };

  @property({ attribute: false })
  contacts: RecipientContactOption[] = [];

  @property({ attribute: false })
  errors: RecipientErrors = {};

  @property({ type: Boolean, reflect: true })
  disabled = false;

  private emit(next: Partial<RecipientEditorValue>): void {
    this.dispatchEvent(
      new CustomEvent<NcRecipientsChangeDetail>('nc-recipients-change', {
        detail: { value: { ...this.value, cc: ccOf(this.value), ...next } },
        bubbles: true,
        composed: true,
      }),
    );
  }

  private handleSigner(field: keyof RecipientValue) {
    return (event: Event) => {
      const input = event.target as HTMLInputElement;
      this.emit({ signer: { ...this.value.signer, [field]: input.value } });
    };
  }

  private handleCollaborator(index: number, field: keyof RecipientValue) {
    return (event: Event) => {
      const input = event.target as HTMLInputElement;
      this.emit({
        collaborators: this.value.collaborators.map((collaborator, i) =>
          i === index ? { ...collaborator, [field]: input.value } : collaborator,
        ),
      });
    };
  }

  private addCollaborator = (): void => {
    this.emit({ collaborators: [...this.value.collaborators, { ...BLANK }] });
  };

  private addContact(contact: RecipientContactOption) {
    return (): void => {
      this.emit({
        collaborators: [
          ...this.value.collaborators,
          { name: contact.name ?? '', email: contact.email },
        ],
      });
    };
  }

  private removeCollaborator(index: number) {
    return (): void => {
      this.emit({ collaborators: this.value.collaborators.filter((_, i) => i !== index) });
    };
  }

  private handleCc(index: number, field: keyof RecipientValue) {
    return (event: Event) => {
      const input = event.target as HTMLInputElement;
      this.emit({
        cc: ccOf(this.value).map((cc, i) => (i === index ? { ...cc, [field]: input.value } : cc)),
      });
    };
  }

  private addCc = (): void => {
    this.emit({ cc: [...ccOf(this.value), { ...BLANK }] });
  };

  private removeCc(index: number) {
    return (): void => {
      this.emit({ cc: ccOf(this.value).filter((_, i) => i !== index) });
    };
  }

  private unlistedContacts(): RecipientContactOption[] {
    const listed = new Set(
      [this.value.signer, ...this.value.collaborators, ...ccOf(this.value)].map((r) =>
        r.email.trim().toLowerCase(),
      ),
    );
    return this.contacts.filter((contact) => !listed.has(contact.email.trim().toLowerCase()));
  }

  private renderError(message: string | undefined) {
    return message ? html`<p class="error" role="alert">${message}</p>` : nothing;
  }

  private renderCollaborator(collaborator: RecipientValue, index: number) {
    const label =
      collaborator.name.trim() || collaborator.email.trim() || `collaborator ${index + 1}`;
    return html`
      <div class="row" data-collaborator=${index}>
        <wa-input
          data-collaborator-name
          label=${`Collaborator ${index + 1} name`}
          autocomplete="off"
          spellcheck="false"
          value=${collaborator.name}
          ?disabled=${this.disabled}
          @input=${this.handleCollaborator(index, 'name')}
        ></wa-input>
        <wa-input
          data-collaborator-email
          label=${`Collaborator ${index + 1} email`}
          type="email"
          autocomplete="off"
          spellcheck="false"
          value=${collaborator.email}
          ?disabled=${this.disabled}
          @input=${this.handleCollaborator(index, 'email')}
        ></wa-input>
        <wa-button
          data-remove-collaborator
          size="s"
          appearance="plain"
          variant="danger"
          ?disabled=${this.disabled}
          @click=${this.removeCollaborator(index)}
          >Remove<span class="sr-only"> ${label}</span></wa-button
        >
      </div>
      ${this.renderError(this.errors.collaborators?.[index])}
    `;
  }

  private renderCc(cc: RecipientValue, index: number) {
    const label = cc.name.trim() || cc.email.trim() || `CC ${index + 1}`;
    return html`
      <div class="row" data-cc=${index}>
        <wa-input
          data-cc-name
          label=${`CC ${index + 1} name`}
          autocomplete="off"
          spellcheck="false"
          value=${cc.name}
          ?disabled=${this.disabled}
          @input=${this.handleCc(index, 'name')}
        ></wa-input>
        <wa-input
          data-cc-email
          label=${`CC ${index + 1} email`}
          type="email"
          autocomplete="off"
          spellcheck="false"
          value=${cc.email}
          ?disabled=${this.disabled}
          @input=${this.handleCc(index, 'email')}
        ></wa-input>
        <wa-button
          data-remove-cc
          size="s"
          appearance="plain"
          variant="danger"
          ?disabled=${this.disabled}
          @click=${this.removeCc(index)}
          >Remove<span class="sr-only"> ${label}</span></wa-button
        >
      </div>
      ${this.renderError(this.errors.cc?.[index])}
    `;
  }

  render() {
    const { signer, collaborators } = this.value;
    const cc = ccOf(this.value);
    const unlisted = this.unlistedContacts();

    return html`
      <div class="fields">
        <fieldset data-signer>
          <legend>Signer</legend>
          <div class="row signer">
            <div>
              <wa-input
                data-signer-name
                label="Signer name"
                autocomplete="off"
                spellcheck="false"
                value=${signer.name}
                ?disabled=${this.disabled}
                @input=${this.handleSigner('name')}
              ></wa-input>
              ${this.renderError(this.errors.signerName)}
            </div>
            <div>
              <wa-input
                data-signer-email
                label="Signer email"
                type="email"
                autocomplete="off"
                spellcheck="false"
                value=${signer.email}
                ?disabled=${this.disabled}
                @input=${this.handleSigner('email')}
              ></wa-input>
              ${this.renderError(this.errors.signerEmail)}
            </div>
          </div>
        </fieldset>

        <fieldset data-collaborators>
          <legend>Collaborators</legend>
          ${collaborators.length === 0
            ? html`<p class="hint">No collaborators. They can request changes but not sign.</p>`
            : nothing}
          ${collaborators.map((collaborator, index) =>
            this.renderCollaborator(collaborator, index),
          )}
          <div class="actions">
            <wa-button
              data-add-collaborator
              size="s"
              appearance="outlined"
              ?disabled=${this.disabled}
              @click=${this.addCollaborator}
              >Add collaborator</wa-button
            >
            ${unlisted.map(
              (contact) => html`
                <wa-button
                  data-add-contact
                  size="s"
                  appearance="outlined"
                  ?disabled=${this.disabled}
                  @click=${this.addContact(contact)}
                  >${`Add ${contact.name?.trim() || contact.email}`}</wa-button
                >
              `,
            )}
          </div>
        </fieldset>

        <fieldset data-ccs>
          <legend>CC</legend>
          ${cc.length === 0
            ? html`<p class="hint">
                Nobody copied. A CC sees the document and where signing stands, and is emailed
                when it is signed, declined or withdrawn, but cannot respond.
              </p>`
            : nothing}
          ${cc.map((copied, index) => this.renderCc(copied, index))}
          <div class="actions">
            <wa-button
              data-add-cc
              size="s"
              appearance="outlined"
              ?disabled=${this.disabled || cc.length >= MAX_CCS}
              @click=${this.addCc}
              >Add CC</wa-button
            >
          </div>
          ${this.renderError(this.errors.ccLimit)}
        </fieldset>

        ${this.renderError(this.errors.duplicate)}
      </div>
    `;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'wc-recipient-editor': WcRecipientEditor;
  }
  interface HTMLElementEventMap {
    'nc-recipients-change': CustomEvent<NcRecipientsChangeDetail>;
  }
}
