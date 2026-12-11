import { LitElement, css, html, type TemplateResult } from 'lit';
import { customElement, property, state } from 'lit/decorators.js';
import '@awesome.me/webawesome/dist/components/button/button.js';
import '@nigel/ui';
import {
  confirmDialog,
  dispatchNcToast,
  type EmailPreviewView,
  type EmailTemplateBusy,
  type EmailTemplateField,
  type NcEmailDraftDetail,
  type NcEmailSelectDetail,
} from '@nigel/ui';
import { controlsCss } from '@nigel/theme';

import { ApiError, type ApiClient } from '../api/index.js';
import type { EmailTemplate, EmailTemplateDraft } from '../api/types.js';

/** How long typing rests before the preview is rebuilt. */
export const PREVIEW_DEBOUNCE_MS = 300;

/** Fired whenever the editor gains or loses unsaved changes. */
export interface NcEmailDirtyDetail {
  dirty: boolean;
}

function messageOf(error: unknown, fallback: string): string {
  return error instanceof ApiError ? error.message : fallback;
}

/** The field a refusal names, from the server's details. */
function fieldOf(error: unknown): EmailTemplateField {
  if (!(error instanceof ApiError)) return '';
  const field = (error.details as { field?: unknown } | undefined)?.field;
  return field === 'subject' || field === 'body' ? field : '';
}

/**
 * Settings → Emails: loads the client emails, edits one at a time, previews
 * the draft from a sample record as it is typed, saves, resets and sends a
 * test to the signed-in operator. Every visual piece is `wc-email-templates`.
 *
 * `readonly` is for a user who may read the templates but not change them:
 * they are shown, and nothing is previewed, saved or sent.
 */
@customElement('nigel-settings-emails')
export class NigelSettingsEmails extends LitElement {
  static styles = [
    controlsCss,
    css`
      :host {
        display: flex;
        flex-direction: column;
        gap: var(--wa-space-s);
      }
    `,
  ];

  @property({ attribute: false })
  client!: ApiClient;

  @property({ type: Boolean })
  readonly = false;

  @state() private emails: EmailTemplate[] | null = null;
  @state() private loadError = '';
  @state() private selected = '';
  @state() private draft: EmailTemplateDraft | null = null;
  @state() private preview: EmailPreviewView[] = [];
  @state() private linkPlaceholders: string[] = [];
  @state() private previewLoading = false;
  @state() private previewError = '';
  @state() private busy: EmailTemplateBusy = '';
  @state() private error = '';
  @state() private errorField: EmailTemplateField = '';
  @state() private notice = '';

  private previewTimer: ReturnType<typeof setTimeout> | undefined;
  /** Only the newest preview request may land. */
  private previewSeq = 0;
  private reportedDirty = false;

  connectedCallback(): void {
    super.connectedCallback();
    void this.load();
  }

  disconnectedCallback(): void {
    clearTimeout(this.previewTimer);
    super.disconnectedCallback();
  }

  updated(): void {
    const dirty = this.dirty;
    if (dirty === this.reportedDirty) return;
    this.reportedDirty = dirty;
    this.dispatchEvent(
      new CustomEvent<NcEmailDirtyDetail>('nc-email-dirty', {
        detail: { dirty },
        bubbles: true,
        composed: true,
      }),
    );
  }

  private get item(): EmailTemplate | undefined {
    return this.emails?.find((e) => e.key === this.selected);
  }

  /** Whether the draft differs from what is in effect. */
  get dirty(): boolean {
    const item = this.item;
    const draft = this.draft;
    if (!item || !draft) return false;
    return draft.subject !== item.subject || draft.body !== item.body;
  }

  private async load(): Promise<void> {
    this.loadError = '';
    try {
      this.emails = await this.client.getEmailTemplates();
    } catch (error) {
      this.loadError = messageOf(error, 'Could not load the emails.');
    }
  }

  private retry = () => {
    void this.load();
  };

  private async confirmDiscard(): Promise<boolean> {
    if (!this.dirty) return true;
    return confirmDialog({
      heading: 'Discard unsaved email changes?',
      message: `The ${this.item?.label ?? 'email'} template has edits that are not saved yet.`,
      confirmLabel: 'Discard',
      variant: 'danger',
    });
  }

  private onSelect = async (event: CustomEvent<NcEmailSelectDetail>) => {
    if (!(await this.confirmDiscard())) return;
    const item = this.emails?.find((e) => e.key === event.detail.key);
    if (!item) return;
    this.selected = item.key;
    this.draft = { subject: item.subject, body: item.body };
    this.error = '';
    this.errorField = '';
    this.notice = '';
    this.preview = [];
    this.previewError = '';
    this.refreshPreview(0);
  };

  private onClose = async () => {
    if (!(await this.confirmDiscard())) return;
    clearTimeout(this.previewTimer);
    this.previewSeq += 1;
    this.selected = '';
    this.draft = null;
    this.error = '';
    this.errorField = '';
    this.notice = '';
  };

  private onDraft = (event: CustomEvent<NcEmailDraftDetail>) => {
    this.draft = { subject: event.detail.subject, body: event.detail.body };
    this.notice = '';
    this.error = '';
    this.errorField = '';
    this.refreshPreview(PREVIEW_DEBOUNCE_MS);
  };

  private refreshPreview(delay: number): void {
    clearTimeout(this.previewTimer);
    if (this.readonly) return;
    this.previewLoading = true;
    this.previewTimer = setTimeout(() => void this.runPreview(), delay);
  }

  private async runPreview(): Promise<void> {
    const key = this.selected;
    const draft = this.draft;
    if (!key || !draft) return;
    const seq = ++this.previewSeq;
    try {
      const preview = await this.client.previewEmailTemplate(key, draft);
      if (seq !== this.previewSeq) return;
      this.preview = preview.emails;
      this.linkPlaceholders = preview.linkPlaceholders;
      this.previewError = '';
    } catch (error) {
      if (seq !== this.previewSeq) return;
      this.previewError = messageOf(error, 'The preview could not be built.');
    } finally {
      if (seq === this.previewSeq) this.previewLoading = false;
    }
  }

  private replace(saved: EmailTemplate): void {
    this.emails = (this.emails ?? []).map((e) => (e.key === saved.key ? saved : e));
  }

  private onSave = async () => {
    const key = this.selected;
    const draft = this.draft;
    if (!key || !draft) return;
    this.busy = 'save';
    this.error = '';
    this.errorField = '';
    try {
      const saved = await this.client.saveEmailTemplate(key, draft);
      this.replace(saved);
      this.draft = { subject: saved.subject, body: saved.body };
      dispatchNcToast(this, {
        message: saved.edited ? `Saved the ${saved.label} email.` : `${saved.label} is back to the default.`,
        variant: 'success',
      });
    } catch (error) {
      this.error = messageOf(error, 'Could not save the email.');
      this.errorField = fieldOf(error);
    } finally {
      this.busy = '';
    }
  };

  private onReset = async () => {
    const item = this.item;
    if (!item) return;
    const confirmed = await confirmDialog({
      heading: `Reset the ${item.label} email?`,
      message: 'Its subject and body go back to the built-in wording.',
      confirmLabel: 'Reset to default',
    });
    if (!confirmed) return;
    this.busy = 'reset';
    this.error = '';
    try {
      const reset = await this.client.resetEmailTemplate(item.key);
      this.replace(reset);
      this.draft = { subject: reset.subject, body: reset.body };
      this.refreshPreview(0);
      dispatchNcToast(this, { message: `${reset.label} is back to the default.`, variant: 'success' });
    } catch (error) {
      this.error = messageOf(error, 'Could not reset the email.');
    } finally {
      this.busy = '';
    }
  };

  private onTest = async () => {
    const key = this.selected;
    const draft = this.draft;
    if (!key || !draft) return;
    this.busy = 'test';
    this.error = '';
    this.notice = '';
    try {
      const sent = await this.client.sendEmailTemplateTest(key, draft);
      this.notice = `Test sent to ${sent.sentTo}. No client received it.`;
    } catch (error) {
      this.error = messageOf(error, 'Could not send the test.');
      this.errorField = fieldOf(error);
    } finally {
      this.busy = '';
    }
  };

  render(): TemplateResult {
    if (this.loadError) {
      return html`<p role="alert" data-load-error>${this.loadError}</p>
        <wa-button variant="brand" @click=${this.retry}>Retry</wa-button>`;
    }
    if (!this.emails) return html`<wc-spinner label="Loading the emails"></wc-spinner>`;
    return html`<wc-email-templates
      .emails=${this.emails}
      selected=${this.selected}
      .draft=${this.draft}
      .preview=${this.preview}
      .linkPlaceholders=${this.linkPlaceholders}
      ?preview-loading=${this.previewLoading}
      preview-error=${this.previewError}
      busy=${this.busy}
      error=${this.error}
      error-field=${this.errorField}
      notice=${this.notice}
      ?readonly=${this.readonly}
      @nc-email-select=${this.onSelect}
      @nc-email-close=${this.onClose}
      @nc-email-draft=${this.onDraft}
      @nc-email-save=${this.onSave}
      @nc-email-reset=${this.onReset}
      @nc-email-test=${this.onTest}
    ></wc-email-templates>`;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'nigel-settings-emails': NigelSettingsEmails;
  }
  interface HTMLElementEventMap {
    'nc-email-dirty': CustomEvent<NcEmailDirtyDetail>;
  }
}
