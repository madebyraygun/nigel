import { LitElement, html, css, nothing } from 'lit';
import { customElement, property } from 'lit/decorators.js';
import { live } from 'lit/directives/live.js';
import '@awesome.me/webawesome/dist/components/input/input.js';
import '@awesome.me/webawesome/dist/components/textarea/textarea.js';
import '@awesome.me/webawesome/dist/components/button/button.js';
import { controlsCss } from '@nigel/theme';
import './wc-email-preview.js';
import './wc-notice-bar.js';
import './wc-row-badge.js';
import type { EmailPreviewView } from './wc-email-preview.js';

/** One placeholder an email's template may name. */
export interface EmailPlaceholderView {
  name: string;
  description: string;
  /** The body must name it: the link the email exists to deliver. */
  required: boolean;
  /** The subject may name it too; multi-line ones are body only. */
  inSubject: boolean;
}

/** One client email as Settings → Emails lists it. */
export interface EmailTemplateItem {
  key: string;
  label: string;
  description: string;
  edited: boolean;
  subject: string;
  body: string;
  defaultSubject: string;
  defaultBody: string;
  placeholders: EmailPlaceholderView[];
  /**
   * Why the saved template cannot be used, and what that holds back. The
   * subject and body are then the saved text, to fix or reset.
   */
  problem?: string;
}

/** The subject and body as the editor holds them. */
export interface EmailTemplateDraft {
  subject: string;
  body: string;
}

export interface NcEmailSelectDetail {
  key: string;
}

export type NcEmailDraftDetail = EmailTemplateDraft;

/** What the editor is waiting on, if anything. */
export type EmailTemplateBusy = '' | 'save' | 'reset' | 'test';

/** The field a refusal is about, as the server names it. */
export type EmailTemplateField = '' | 'subject' | 'body';

/** The help under the body field. */
export const BODY_HELP =
  'Plain text. A paragraph is left out when all its placeholders are empty and it has no other words, except a label of up to three words ending in a colon, such as \u201cNotes:\u201d, at its start. Any other words keep it. Attachments, such as the PDF, are added for you.';

/** Focus `el` once it has rendered, as a Web Awesome button must have. */
async function focusWhenRendered(el: HTMLElement): Promise<void> {
  await (el as HTMLElement & { updateComplete?: Promise<unknown> }).updateComplete;
  el.focus();
}

function stateLabel(email: EmailTemplateItem): string {
  if (email.problem) return 'Needs attention';
  return email.edited ? 'Edited' : 'Default';
}

/** Whether a draft differs from what is in effect for its email. */
export function draftChanged(item: EmailTemplateItem, draft: EmailTemplateDraft): boolean {
  return draft.subject !== item.subject || draft.body !== item.body;
}

/** Whether a draft is the built-in wording. */
export function draftIsDefault(item: EmailTemplateItem, draft: EmailTemplateDraft): boolean {
  return draft.subject.trim() === item.defaultSubject && draft.body.trim() === item.defaultBody;
}

/**
 * Settings → Emails: every email a client receives, each marked Default or
 * Edited, and the editor for one of them — subject, body, the placeholders it
 * may name, and a live preview from a sample record.
 *
 * Presentational: the screen owns the list, the draft, the preview and every
 * request, and hears about each change through `nc-email-*` events.
 */
@customElement('wc-email-templates')
export class WcEmailTemplates extends LitElement {
  static styles = [
    controlsCss,
    css`
      :host {
        display: block;
        font-family: var(--wa-font-family-sans);
        color: var(--wa-color-text);
      }

      ul.list {
        margin: 0;
        padding: 0;
        list-style: none;
        border: 1px solid var(--wa-color-border);
        border-radius: var(--wa-radius-m);
        overflow: hidden;
      }

      li.item + li.item {
        border-top: 1px solid var(--wa-color-border-soft);
      }

      .item {
        display: flex;
        align-items: center;
        gap: var(--wa-space-m);
        padding: var(--wa-space-s) var(--wa-space-m);
      }

      .item-text {
        flex: 1 1 auto;
        min-width: 0;
      }

      .item-name {
        display: flex;
        align-items: center;
        gap: var(--wa-space-xs);
        flex-wrap: wrap;
        font-weight: var(--wa-font-weight-semibold);
      }

      .item-description,
      .note {
        margin: var(--wa-space-2xs) 0 0;
        color: var(--wa-color-muted);
        font-size: var(--nc-font-size-meta);
      }

      .editor {
        display: grid;
        gap: var(--wa-space-m);
      }

      .editor-head {
        display: flex;
        align-items: baseline;
        justify-content: space-between;
        gap: var(--wa-space-s);
        flex-wrap: wrap;
      }

      .editor-head h3 {
        display: flex;
        align-items: center;
        gap: var(--wa-space-xs);
        margin: 0;
        font-size: var(--wa-font-size-m);
      }

      .placeholders {
        border: 1px solid var(--wa-color-border-soft);
        border-radius: var(--wa-radius-m);
        padding: var(--wa-space-xs) var(--wa-space-m);
        font-size: var(--wa-font-size-s);
      }

      .placeholders summary {
        cursor: pointer;
        padding: var(--wa-space-2xs) 0;
        font-weight: var(--wa-font-weight-semibold);
      }

      dl {
        display: grid;
        grid-template-columns: max-content minmax(0, 1fr);
        gap: var(--wa-space-2xs) var(--wa-space-m);
        margin: var(--wa-space-xs) 0;
      }

      dt {
        font-family: var(--wa-font-family-code, monospace);
        white-space: nowrap;
      }

      dd {
        margin: 0;
        color: var(--wa-color-muted);
      }

      .tag {
        color: var(--wa-color-text);
        font-weight: var(--wa-font-weight-semibold);
      }

      .actions {
        display: flex;
        gap: var(--wa-space-s);
        flex-wrap: wrap;
        align-items: center;
      }

      .actions .spacer {
        flex: 1 1 auto;
      }

      .error,
      .problem {
        margin: 0;
        color: var(--wa-color-danger);
        font-size: var(--wa-font-size-s);
      }

      .problem {
        margin-top: var(--wa-space-2xs);
      }

      .editor-head h3:focus {
        outline: none;
      }

      .editor-head h3:focus-visible {
        outline: var(--wa-focus-ring);
        outline-offset: var(--wa-focus-ring-offset);
      }

      @media (max-width: 48rem) {
        dl {
          grid-template-columns: minmax(0, 1fr);
        }

        dd {
          margin-bottom: var(--wa-space-xs);
        }

        .actions .spacer {
          display: none;
        }
      }
    `,
  ];

  @property({ attribute: false })
  emails: EmailTemplateItem[] = [];

  /** The email being edited; empty shows the list. */
  @property({ type: String })
  selected = '';

  @property({ attribute: false })
  draft: EmailTemplateDraft | null = null;

  /** The draft filled from a sample record. */
  @property({ attribute: false })
  preview: EmailPreviewView[] = [];

  @property({ attribute: false })
  linkPlaceholders: string[] = [];

  @property({ type: Boolean, attribute: 'preview-loading' })
  previewLoading = false;

  /** Why the draft could not be previewed — the server's own words. */
  @property({ type: String, attribute: 'preview-error' })
  previewError = '';

  @property({ type: String })
  busy: EmailTemplateBusy = '';

  /** Why a save, reset or test failed. */
  @property({ type: String })
  error = '';

  /** The field `error` is about, when the server named one. */
  @property({ type: String, attribute: 'error-field' })
  errorField: EmailTemplateField = '';

  /** A sentence about the last thing that worked, such as where a test went. */
  @property({ type: String })
  notice = '';

  /** Shown, not edited: no save, reset, test or preview. */
  @property({ type: Boolean, reflect: true })
  readonly = false;

  /** The email the editor last showed, to hand focus back to its row. */
  private lastSelected = '';

  protected updated(changed: Map<string, unknown>): void {
    if (changed.has('selected') && changed.get('selected') !== undefined) {
      const root = this.renderRoot as ShadowRoot;
      const target = this.selected
        ? root.querySelector<HTMLElement>('[data-heading]')
        : [...root.querySelectorAll<HTMLElement>('[data-email]')]
            .find((row) => row.dataset.email === this.lastSelected)
            ?.querySelector<HTMLElement>('[data-edit]');
      if (target) void focusWhenRendered(target);
    }
    if (this.selected) this.lastSelected = this.selected;
    for (const field of ['subject', 'body'] as const) {
      const control = (this.renderRoot as ShadowRoot).querySelector(`[data-${field}]`) as
        | (HTMLElement & { setCustomValidity?: (message: string) => void })
        | null;
      control?.setCustomValidity?.(this.errorField === field ? this.error : '');
    }
  }

  private emit<T>(name: string, detail?: T) {
    this.dispatchEvent(new CustomEvent(name, { detail, bubbles: true, composed: true }));
  }

  private get item(): EmailTemplateItem | undefined {
    return this.emails.find((e) => e.key === this.selected);
  }

  private input(part: keyof EmailTemplateDraft) {
    return (event: Event) => {
      const value = (event.target as HTMLInputElement).value;
      const draft = { ...(this.draft ?? { subject: '', body: '' }), [part]: value };
      this.emit<NcEmailDraftDetail>('nc-email-draft', draft);
    };
  }

  private renderList() {
    return html`
      <ul class="list" aria-label="Client emails">
        ${this.emails.map(
          (email) => html`
            <li class="item" data-email=${email.key}>
              <div class="item-text">
                <div class="item-name">
                  <span>${email.label}</span>
                  <wc-row-badge data-state label=${stateLabel(email)}></wc-row-badge>
                </div>
                <p class="item-description">${email.description}</p>
                ${email.problem
                  ? html`<p class="problem" data-problem>${email.problem}</p>`
                  : nothing}
              </div>
              <wa-button
                size="s"
                appearance="outlined"
                data-edit
                aria-label=${`${this.readonly ? 'View' : 'Edit'} ${email.label}`}
                @click=${() => this.emit<NcEmailSelectDetail>('nc-email-select', { key: email.key })}
                >${this.readonly ? 'View' : 'Edit'}</wa-button
              >
            </li>
          `,
        )}
      </ul>
    `;
  }

  private renderPlaceholders(item: EmailTemplateItem) {
    return html`
      <details class="placeholders" data-placeholders>
        <summary>Placeholders for this email</summary>
        <dl>
          ${item.placeholders.map(
            (p) => html`
              <dt data-placeholder=${p.name}>\${${p.name}}</dt>
              <dd>
                ${p.required ? html`<span class="tag">Required.</span> ` : nothing}${p.description}${p.inSubject
                  ? nothing
                  : html` <span class="tag">Body only.</span>`}
              </dd>
            `,
          )}
        </dl>
      </details>
    `;
  }

  private fieldError(field: EmailTemplateField) {
    return this.error && this.errorField === field
      ? html`<span slot="hint" class="error" role="alert" data-error=${field}>${this.error}</span>`
      : nothing;
  }

  private renderActions(item: EmailTemplateItem, draft: EmailTemplateDraft) {
    if (this.readonly) return nothing;
    const busy = this.busy !== '';
    const changed = draftChanged(item, draft);
    const isDefault = draftIsDefault(item, draft);
    return html`
      <div class="actions">
        <wa-button
          variant="brand"
          data-save
          ?disabled=${busy || !changed}
          ?loading=${this.busy === 'save'}
          @click=${() => this.emit('nc-email-save')}
          >Save</wa-button
        >
        <wa-button
          appearance="outlined"
          data-test
          ?disabled=${busy}
          ?loading=${this.busy === 'test'}
          @click=${() => this.emit('nc-email-test')}
          >Send me a test</wa-button
        >
        <span class="spacer"></span>
        <wa-button
          appearance="plain"
          data-reset
          ?disabled=${busy || (!item.edited && isDefault)}
          ?loading=${this.busy === 'reset'}
          @click=${() => this.emit('nc-email-reset')}
          >Reset to default</wa-button
        >
      </div>
    `;
  }

  private renderEditor(item: EmailTemplateItem, draft: EmailTemplateDraft) {
    const busy = this.busy !== '';
    const bodyError = this.error && this.errorField === 'body';
    return html`
      <div class="editor" data-editor=${item.key}>
        <div class="editor-head">
          <h3 tabindex="-1" data-heading>
            ${item.label}
            <wc-row-badge label=${stateLabel(item)}></wc-row-badge>
          </h3>
          <wa-button
            size="s"
            appearance="plain"
            data-back
            @click=${() => this.emit('nc-email-close')}
            >All emails</wa-button
          >
        </div>
        <p class="note">${item.description}</p>
        ${item.problem
          ? html`<wc-notice-bar
              variant="warning"
              data-problem
              message=${`This saved template cannot be used. ${item.problem}`}
            ></wc-notice-bar>`
          : nothing}
        ${this.readonly
          ? html`<p class="note" data-readonly>Only an admin can change these emails.</p>`
          : nothing}
        <wa-input
          label="Subject"
          data-subject
          spellcheck="true"
          .value=${live(draft.subject)}
          ?disabled=${busy}
          ?readonly=${this.readonly}
          @input=${this.input('subject')}
          >${this.fieldError('subject')}</wa-input
        >
        <wa-textarea
          label="Body"
          rows="14"
          resize="vertical"
          data-body
          .value=${live(draft.body)}
          hint=${BODY_HELP}
          ?disabled=${busy}
          ?readonly=${this.readonly}
          @input=${this.input('body')}
          >${bodyError
            ? html`<span slot="hint"
                ><span class="error" role="alert" data-error="body">${this.error}</span>
                ${BODY_HELP}</span
              >`
            : nothing}</wa-textarea
        >
        ${this.renderPlaceholders(item)}
        ${this.error && !this.errorField
          ? html`<p class="error" role="alert" data-error>${this.error}</p>`
          : nothing}
        ${this.notice
          ? html`<wc-notice-bar variant="success" data-notice message=${this.notice}></wc-notice-bar>`
          : nothing}
        ${this.renderActions(item, draft)}
        ${this.readonly
          ? nothing
          : html`<wc-email-preview
              .emails=${this.preview}
              .linkPlaceholders=${this.linkPlaceholders}
              .notes=${['Filled from a sample client, Cedar Systems, with your letterhead.']}
              ?loading=${this.previewLoading}
              error=${this.previewError}
              advice="Fix the template to save it."
            ></wc-email-preview>`}
      </div>
    `;
  }

  render() {
    const item = this.item;
    if (item && this.draft) return this.renderEditor(item, this.draft);
    return this.renderList();
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'wc-email-templates': WcEmailTemplates;
  }
  interface HTMLElementEventMap {
    'nc-email-select': CustomEvent<NcEmailSelectDetail>;
    'nc-email-draft': CustomEvent<NcEmailDraftDetail>;
    'nc-email-save': CustomEvent<undefined>;
    'nc-email-reset': CustomEvent<undefined>;
    'nc-email-test': CustomEvent<undefined>;
    'nc-email-close': CustomEvent<undefined>;
  }
}
