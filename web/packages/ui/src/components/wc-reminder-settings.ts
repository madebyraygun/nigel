import { LitElement, html, css, nothing } from 'lit';
import { customElement, property } from 'lit/decorators.js';
import { live } from 'lit/directives/live.js';
import '@awesome.me/webawesome/dist/components/input/input.js';
import '@awesome.me/webawesome/dist/components/button/button.js';
import '@awesome.me/webawesome/dist/components/switch/switch.js';
import '@awesome.me/webawesome/dist/components/radio-group/radio-group.js';
import '@awesome.me/webawesome/dist/components/radio/radio.js';
import { controlsCss } from '@nigel/theme';
import './wc-switch-row.js';
import type { NcSwitchChangeDetail } from './wc-switch-row.js';
import { reminderOffsetLabel } from './wc-invoice-reminders.js';
import { shortDate } from './short-date.js';
import type { CadenceDraft, CadenceField, CadenceSample } from './reminder-cadence.js';

/** Where the cadence in effect came from. */
export type CadenceSource = 'books' | 'settings' | 'default';

/** Which operation is in flight; its control shows it. */
export type ReminderSettingsBusy = '' | 'switch' | 'save';

export interface NcRemindersSwitchDetail {
  enabled: boolean;
}

export interface NcCadenceDraftDetail {
  draft: CadenceDraft;
}

export interface NcCadenceSampleDueDetail {
  due: string;
}

/** `3 days before, …` as a sentence: a capital and a full stop. */
export function asSentence(text: string): string {
  if (text === '') return '';
  return `${text[0].toUpperCase()}${text.slice(1)}.`;
}

const SOURCE_NOTE: Record<CadenceSource, string> = {
  books: '',
  default: 'This is the default cadence. Save it, or change it, to keep it with these books.',
  settings:
    'This cadence comes from reminder_offsets in settings.json, which is deprecated. Save it here to keep it with these books.',
};

/**
 * Settings → Reminders: the books' switch for payment reminders, the cadence
 * they follow, and the dates a sample invoice would be reminded on.
 *
 * **Controlled.** The screen owns the switch, the draft and every call; this
 * reports what the person asked for with `nc-reminders-switch`,
 * `nc-cadence-draft`, `nc-cadence-sample-due`, `nc-cadence-save`,
 * `nc-cadence-discard` and `nc-cadence-default`. The draft is text, field by
 * field (see `CadenceDraft`), so nothing is reformatted while it is typed.
 *
 * `readonly` is for someone who may read the cadence but not change it: every
 * control is shown and none can be used.
 */
@customElement('wc-reminder-settings')
export class WcReminderSettings extends LitElement {
  static styles = [
    controlsCss,
    css`
      :host {
        display: grid;
        gap: var(--wa-space-l);
        font-family: var(--wa-font-family-sans);
        color: var(--wa-color-text);
      }

      .card {
        display: grid;
        gap: var(--wa-space-m);
        padding: var(--wa-space-l);
        border: 1px solid var(--wa-color-border);
        border-radius: var(--wa-radius-lg);
        background: var(--wa-color-surface);
      }

      h3 {
        margin: 0;
        font-size: var(--nc-font-size-card-title);
        font-weight: var(--wa-font-weight-semibold);
      }

      .days {
        display: grid;
        grid-template-columns: repeat(2, minmax(0, 1fr));
        gap: var(--wa-space-m);
      }

      .repeat {
        display: grid;
        gap: var(--wa-space-s);
      }

      .inline {
        display: flex;
        flex-wrap: wrap;
        gap: var(--wa-space-m);
        align-items: flex-end;
      }

      .inline wa-input {
        width: 9rem;
      }

      .note {
        margin: 0;
        color: var(--wa-color-muted);
        font-size: var(--nc-font-size-meta);
      }

      .summary {
        margin: 0;
        font-size: var(--nc-font-size-body);
        font-weight: var(--wa-font-weight-medium);
      }

      .sample {
        display: grid;
        gap: var(--wa-space-s);
      }

      .sample wa-input {
        max-width: 12rem;
      }

      ol {
        margin: 0;
        padding: 0;
        list-style: none;
      }

      li {
        display: flex;
        justify-content: space-between;
        gap: var(--wa-space-m);
        padding: 8px 0;
        border-top: 1px solid var(--wa-color-border-soft);
        font-size: var(--nc-font-size-body);
        user-select: text;
      }

      li .step {
        color: var(--wa-color-muted);
        text-align: end;
      }

      li.then {
        color: var(--wa-color-muted);
      }

      .error {
        margin: 0;
        color: var(--wa-color-danger);
        font-size: var(--wa-font-size-s);
      }

      .actions {
        display: flex;
        flex-wrap: wrap;
        gap: var(--wa-space-s);
        justify-content: flex-end;
      }

      .actions .start {
        margin-inline-end: auto;
      }

      @media (max-width: 40rem) {
        .days {
          grid-template-columns: minmax(0, 1fr);
        }

        .card {
          padding: var(--wa-space-m);
        }

        .inline wa-input,
        .sample wa-input {
          width: 100%;
          max-width: none;
        }
      }
    `,
  ];

  /** The books' switch. */
  @property({ type: Boolean, reflect: true })
  enabled = false;

  @property({ attribute: false })
  draft: CadenceDraft = {
    before: '3',
    after: '7',
    repeat: true,
    every: '7',
    stop: 'paid',
    stopAfterDays: '',
  };

  /** The draft in a sentence, as the server says it; empty while it cannot be read. */
  @property({ type: String })
  summary = '';

  @property({ attribute: false })
  sample: CadenceSample | null = null;

  /** The sample invoice's due date, `YYYY-MM-DD`. */
  @property({ type: String, attribute: 'sample-due' })
  sampleDue = '';

  @property({ type: String })
  source: CadenceSource = 'books';

  /** Whether the draft differs from what is saved. */
  @property({ type: Boolean, reflect: true })
  dirty = false;

  /** Whether the draft is the default cadence already. */
  @property({ type: Boolean, attribute: 'is-default' })
  isDefault = false;

  @property({ type: Boolean, reflect: true })
  readonly = false;

  @property({ type: String })
  busy: ReminderSettingsBusy = '';

  /** Why the draft cannot be a cadence, and which field it is about. */
  @property({ type: String })
  error = '';

  @property({ type: String, attribute: 'error-field' })
  errorField: CadenceField | '' = '';

  private emit<T>(name: string, detail?: T): void {
    this.dispatchEvent(new CustomEvent<T>(name, { detail, bubbles: true, composed: true }));
  }

  private edit(patch: Partial<CadenceDraft>): void {
    this.emit<NcCadenceDraftDetail>('nc-cadence-draft', {
      draft: { ...this.draft, ...patch },
    });
  }

  private onSwitch = (event: Event): void => {
    event.stopPropagation();
    const { checked } = (event as CustomEvent<NcSwitchChangeDetail>).detail;
    this.emit<NcRemindersSwitchDetail>('nc-reminders-switch', {
      enabled: checked,
    });
  };

  private onText(field: 'before' | 'after' | 'every' | 'stopAfterDays') {
    return (event: Event) => this.edit({ [field]: (event.target as HTMLInputElement).value });
  }

  private readonly onBefore = this.onText('before');
  private readonly onAfter = this.onText('after');
  private readonly onEvery = this.onText('every');
  private readonly onStopDays = this.onText('stopAfterDays');

  private onRepeat = (event: Event): void => {
    this.edit({ repeat: (event.target as HTMLInputElement).checked });
  };

  private onStop = (event: Event): void => {
    const value = (event.target as HTMLInputElement).value;
    this.edit({ stop: value === 'days' ? 'days' : 'paid' });
  };

  private onSampleDue = (event: Event): void => {
    const due = (event.target as HTMLInputElement).value;
    if (due) this.emit<NcCadenceSampleDueDetail>('nc-cadence-sample-due', { due });
  };

  private onSave = () => this.emit('nc-cadence-save');
  private onDiscard = () => this.emit('nc-cadence-discard');
  private onDefault = () => this.emit('nc-cadence-default');

  private errorFor(field: CadenceField): string {
    return this.errorField === field ? this.error : '';
  }

  /**
   * A field's hint, with its error after it. `wa-input` describes its input by
   * the hint slot, so the error is read with the field it belongs to.
   */
  private hint(field: CadenceField, text: string) {
    const error = this.errorFor(field);
    return html`<span slot="hint"
      >${text}${
        error
          ? html`${text ? ' ' : ''}<span class="error" data-field-error=${field}>${error}</span>`
          : nothing
      }</span
    >`;
  }

  private renderSwitch() {
    const description = this.enabled
      ? 'Each unpaid invoice sent from Nigel is reminded on the cadence below.'
      : 'Off: no reminder is sent. Turning them on shows what the first run would send.';
    return html`<wc-switch-row
      label="Send payment reminders for these books"
      description=${description}
      ?checked=${this.enabled}
      ?disabled=${this.readonly || this.busy === 'switch'}
      @nc-switch-change=${this.onSwitch}
    ></wc-switch-row>`;
  }

  private renderEditor() {
    const draft = this.draft;
    const locked = this.readonly || this.busy === 'save';
    return html`
      <section class="card" aria-labelledby="cadence-heading">
        <h3 id="cadence-heading">Cadence</h3>
        ${
          SOURCE_NOTE[this.source]
            ? html`<p class="note" data-source=${this.source}>${SOURCE_NOTE[this.source]}</p>`
            : nothing
        }
        <div class="days">
          <div>
            <wa-input
              data-before
              label="Days before the due date"
              inputmode="numeric"
              autocomplete="off"
              .value=${live(draft.before)}
              custom-error=${this.errorFor('before') || nothing}
              ?disabled=${locked}
              @input=${this.onBefore}
              >${this.hint('before', 'Separate several with commas, such as 7, 3.')}</wa-input
            >
          </div>
          <div>
            <wa-input
              data-after
              label="Days after the due date"
              inputmode="numeric"
              autocomplete="off"
              .value=${live(draft.after)}
              custom-error=${this.errorFor('after') || nothing}
              ?disabled=${locked}
              @input=${this.onAfter}
              >${this.hint('after', 'Such as 7, or 1, 7, 14. 0 is the due date itself.')}</wa-input
            >
          </div>
        </div>
        <div class="repeat">
          <wa-switch
            data-repeat
            .checked=${live(draft.repeat)}
            ?disabled=${locked}
            @change=${this.onRepeat}
            >Then keep reminding</wa-switch
          >
          ${
            draft.repeat
              ? html`
                  <div class="inline">
                    <wa-input
                      data-every
                      label="Every (days)"
                      inputmode="numeric"
                      autocomplete="off"
                      .value=${live(draft.every)}
                      custom-error=${this.errorFor('every') || nothing}
                      ?disabled=${locked}
                      @input=${this.onEvery}
                      >${this.hint('every', '')}</wa-input
                    >
                  </div>
                  <wa-radio-group
                    data-stop
                    label="Stop"
                    .value=${live(draft.stop)}
                    ?disabled=${locked}
                    @change=${this.onStop}
                  >
                    <wa-radio value="paid">When the invoice is paid</wa-radio>
                    <wa-radio value="days">Once it is a number of days overdue</wa-radio>
                  </wa-radio-group>
                  ${
                    draft.stop === 'days'
                      ? html`<div class="inline">
                            <wa-input
                              data-stop-days
                              label="Days overdue"
                              inputmode="numeric"
                              autocomplete="off"
                              .value=${live(draft.stopAfterDays)}
                              custom-error=${this.errorFor('stopAfterDays') || nothing}
                              ?disabled=${locked}
                              @input=${this.onStopDays}
                              >${this.hint(
                                'stopAfterDays',
                                'A repeat that falls on this day still goes.',
                              )}</wa-input
                            >
                          </div>`
                      : nothing
                  }
                `
              : nothing
          }
        </div>
        ${
          this.error && this.errorField === ''
            ? html`<p class="error" role="alert" data-error>${this.error}</p>`
            : nothing
        }
        ${this.readonly ? nothing : this.renderActions()}
      </section>
    `;
  }

  private renderActions() {
    const saving = this.busy === 'save';
    return html`<div class="actions">
      ${
        this.isDefault
          ? nothing
          : html`<wa-button
              class="start"
              data-default
              appearance="plain"
              ?disabled=${saving}
              @click=${this.onDefault}
              >Use the default</wa-button
            >`
      }
      ${
        this.dirty
          ? html`<wa-button
              data-discard
              appearance="outlined"
              ?disabled=${saving}
              @click=${this.onDiscard}
              >Discard</wa-button
            >`
          : nothing
      }
      <wa-button
        data-save
        variant="brand"
        ?disabled=${!(this.dirty || this.source !== 'books') || this.error !== '' || saving}
        ?loading=${saving}
        @click=${this.onSave}
        >Save cadence</wa-button
      >
    </div>`;
  }

  private renderSample() {
    const sample = this.sample;
    return html`
      <section class="card sample" aria-labelledby="sample-heading">
        <h3 id="sample-heading">When reminders go out</h3>
        <p class="summary" data-summary aria-live="polite">
          ${this.summary ? asSentence(this.summary) : 'Fix the cadence to see when reminders go out.'}
        </p>
        <wa-input
          data-sample-due
          type="date"
          label="For an invoice due on"
          .value=${live(this.sampleDue)}
          @change=${this.onSampleDue}
        ></wa-input>
        ${
          sample && this.summary
            ? html`<ol data-sample-dates>
                ${sample.dates.map(
                  (row) =>
                    html`<li data-offset=${row.offsetDays}>
                      <span>${shortDate(row.date)}</span>
                      <span class="step">${reminderOffsetLabel(row.offsetDays)}</span>
                    </li>`,
                )}
                ${sample.then ? html`<li class="then" data-then>Then ${sample.then}</li>` : nothing}
              </ol>`
            : nothing
        }
      </section>
    `;
  }

  render() {
    return html`
      ${this.renderSwitch()}
      ${
        this.readonly
          ? html`<p class="note" data-readonly>Only an admin can change reminders.</p>`
          : nothing
      }
      ${this.renderEditor()} ${this.renderSample()}
    `;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'wc-reminder-settings': WcReminderSettings;
  }
  interface HTMLElementEventMap {
    'nc-reminders-switch': CustomEvent<NcRemindersSwitchDetail>;
    'nc-cadence-draft': CustomEvent<NcCadenceDraftDetail>;
    'nc-cadence-sample-due': CustomEvent<NcCadenceSampleDueDetail>;
  }
}
