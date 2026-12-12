import { LitElement, css, html, type TemplateResult } from 'lit';
import { customElement, property, state } from 'lit/decorators.js';
import '@awesome.me/webawesome/dist/components/button/button.js';
import '@nigel/ui';
import {
  cadenceOfDraft,
  confirmDialog,
  dispatchNcToast,
  draftOfCadence,
  sameDraft,
  type CadenceDraft,
  type CadenceField,
  type CadenceSample,
  type NcCadenceDraftDetail,
  type NcCadenceSampleDueDetail,
  type NcRemindersSwitchDetail,
  type ReminderSettingsBusy,
} from '@nigel/ui';
import { controlsCss } from '@nigel/theme';

import { ApiError, type ApiClient } from '../api/index.js';
import type { ReminderFirstRun, ReminderSettings } from '../api/types.js';

/** How long typing rests before the sample is worked out again. */
export const PREVIEW_DEBOUNCE_MS = 300;

/** How many invoices the turn-on dialog names before it counts the rest. */
const FIRST_RUN_NAMED = 5;

/** Fired whenever the cadence editor gains or loses unsaved changes. */
export interface NcRemindersDirtyDetail {
  dirty: boolean;
}

function messageOf(error: unknown, fallback: string): string {
  return error instanceof ApiError ? error.message : fallback;
}

/** Past this many days overdue, the first-run question says how old the debts are. */
const LONG_OVERDUE_DAYS = 30;

/** Whole days from `from` to `to`, both `YYYY-MM-DD`. */
function daysBetween(from: string, to: string): number {
  return Math.round((Date.parse(`${to}T00:00:00Z`) - Date.parse(`${from}T00:00:00Z`)) / 86_400_000);
}

/** Today in the browser's own calendar, as `YYYY-MM-DD`. */
function localToday(): string {
  const now = new Date();
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`;
}

/**
 * What the first run would send, the cadence it follows, how long overdue
 * the oldest of them are, and the open invoices it marks finished: the
 * question asked before reminders go on. `repeatsUntilPaid` is a cadence that
 * repeats with no stop, under which a very old invoice is reminded for good.
 */
export function firstRunMessage(
  firstRun: ReminderFirstRun,
  today: string = localToday(),
  repeatsUntilPaid = false,
): string {
  const due = firstRun.reminders;
  const cadence = firstRun.summary ? ` They follow: ${firstRun.summary}.` : '';
  const finished = firstRun.finished;
  const notRestarted =
    finished.length === 0
      ? ''
      : ` ${namedList(finished)} ${finished.length === 1 ? 'is' : 'are'} past the last reminder of the cadence these books used before, so ${finished.length === 1 ? 'it is' : 'they are'} marked finished and not chased. Turning an invoice's own reminders on keeps it chased.`;
  if (due.length === 0) {
    return `Nothing is due yet, going by the payments recorded so far.${cadence}${notRestarted}`;
  }
  const count = due.length === 1 ? '1 reminder' : `${due.length} reminders`;
  return `The first run would send ${count}, going by the payments recorded so far: ${namedList(due)}.${longOverdue(due, today, repeatsUntilPaid)}${cadence}${notRestarted}`;
}

/** How many of `due` are long overdue, the oldest of them, and how to end the repeats. */
function longOverdue(
  due: ReminderFirstRun['reminders'],
  today: string,
  repeatsUntilPaid: boolean,
): string {
  const old = due
    .map((r) => ({ ...r, overdue: daysBetween(r.dueDate, today) }))
    .filter((r) => r.overdue > LONG_OVERDUE_DAYS)
    .sort((a, b) => b.overdue - a.overdue);
  const oldest = old[0];
  if (!oldest) return '';
  const which =
    old.length === 1
      ? `#${oldest.number} ${oldest.clientName} is ${oldest.overdue} days overdue`
      : `${old.length} of them are more than ${LONG_OVERDUE_DAYS} days overdue, the oldest #${oldest.number} ${oldest.clientName} at ${oldest.overdue} days`;
  const stop = repeatsUntilPaid
    ? ' The cadence repeats until paid, so they will keep being reminded; set a stop in the cadence to end the repeats.'
    : '';
  return ` ${which}.${stop}`;
}

/**
 * What a save says: that it saved, and, on the save that adopted a cadence
 * for these books, the open invoices it marked finished.
 */
export function savedMessage(saved: ReminderSettings): string {
  const finished = saved.finished ?? [];
  if (finished.length === 0) return 'Cadence saved.';
  return `Cadence saved. ${namedList(finished)} ${finished.length === 1 ? 'was' : 'were'} past the last reminder of the cadence these books used before, so ${finished.length === 1 ? 'it is' : 'they are'} marked finished and taken out of reminders. Turn an invoice's own reminders on to keep it chased.`;
}

/** `#1251 Acme Co`, `#1251 Acme Co and #1252 Globex`, `… and 2 more`. */
function namedList(invoices: { number: number; clientName: string }[]): string {
  const named = invoices.slice(0, FIRST_RUN_NAMED).map((r) => `#${r.number} ${r.clientName}`);
  const rest = invoices.length - named.length;
  return rest > 0
    ? `${named.join(', ')} and ${rest} more`
    : named.length > 1
      ? `${named.slice(0, -1).join(', ')} and ${named.at(-1)}`
      : named[0];
}

/**
 * Settings → Reminders: the books' switch for payment reminders and their
 * cadence. Loads what is stored, edits the cadence as a draft, works out the
 * sample dates from the server as the draft is typed, saves, and turns
 * reminders on once the person has seen what the first run would send. Every
 * visual piece is `wc-reminder-settings`.
 *
 * `readonly` is for a user who may read reminders but not change them.
 */
@customElement('nigel-settings-reminders')
export class NigelSettingsReminders extends LitElement {
  static styles = [
    controlsCss,
    css`
      :host {
        display: flex;
        flex-direction: column;
      }

      .error {
        color: var(--wa-color-danger);
        font-size: var(--wa-font-size-s);
        margin: 0 0 var(--wa-space-s);
      }
    `,
  ];

  @property({ attribute: false })
  client!: ApiClient;

  @property({ type: Boolean })
  readonly = false;

  @state() private stored: ReminderSettings | null = null;
  @state() private loadError = '';
  @state() private draft: CadenceDraft | null = null;
  @state() private summary = '';
  @state() private sample: CadenceSample | null = null;
  @state() private sampleDue = '';
  @state() private busy: ReminderSettingsBusy = '';
  @state() private error = '';
  @state() private errorField: CadenceField | '' = '';

  private previewTimer: ReturnType<typeof setTimeout> | undefined;
  /** Only the newest preview may land. */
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
      new CustomEvent<NcRemindersDirtyDetail>('nc-reminders-dirty', {
        detail: { dirty },
        bubbles: true,
        composed: true,
      }),
    );
  }

  /** Whether the draft differs from the stored cadence. */
  get dirty(): boolean {
    if (!this.stored || !this.draft) return false;
    return !sameDraft(this.draft, draftOfCadence(this.stored.cadence));
  }

  private adopt(settings: ReminderSettings): void {
    this.stored = settings;
    this.draft = draftOfCadence(settings.cadence);
    this.summary = settings.summary;
    this.sample = settings.sample;
    this.sampleDue = settings.sample.due;
    this.error = '';
    this.errorField = '';
  }

  private async load(): Promise<void> {
    this.loadError = '';
    try {
      this.adopt(await this.client.getReminderSettings());
    } catch (error) {
      this.loadError = messageOf(error, 'Could not load reminders.');
    }
  }

  private retry = () => {
    void this.load();
  };

  // -- the draft ------------------------------------------------------------

  private onDraft = (event: CustomEvent<NcCadenceDraftDetail>) => {
    this.draft = event.detail.draft;
    this.schedulePreview();
  };

  private onSampleDue = (event: CustomEvent<NcCadenceSampleDueDetail>) => {
    this.sampleDue = event.detail.due;
    void this.refreshPreview();
  };

  private schedulePreview(): void {
    clearTimeout(this.previewTimer);
    this.previewTimer = setTimeout(() => void this.refreshPreview(), PREVIEW_DEBOUNCE_MS);
  }

  /**
   * The summary and the sample dates for the draft, from the server, so the
   * sentence and the dates are the ones the run will follow. A read-only user
   * only changes the sample date, so they read the stored cadence again.
   */
  private async refreshPreview(): Promise<void> {
    const draft = this.draft;
    if (!draft) return;
    const seq = ++this.previewSeq;
    if (this.readonly) {
      try {
        const settings = await this.client.getReminderSettings(this.sampleDue);
        if (seq !== this.previewSeq) return;
        this.summary = settings.summary;
        this.sample = settings.sample;
      } catch (error) {
        if (seq === this.previewSeq) this.error = messageOf(error, 'Could not load reminders.');
      }
      return;
    }
    const parsed = cadenceOfDraft(draft);
    if (!parsed.ok) {
      this.error = parsed.message;
      this.errorField = parsed.field;
      this.summary = '';
      return;
    }
    try {
      const preview = await this.client.previewReminderCadence(parsed.cadence, this.sampleDue);
      if (seq !== this.previewSeq) return;
      this.summary = preview.summary;
      this.sample = preview.sample;
      this.error = '';
      this.errorField = '';
    } catch (error) {
      if (seq !== this.previewSeq) return;
      this.error = messageOf(error, 'Could not read the cadence.');
      this.errorField = '';
      this.summary = '';
    }
  }

  private onDiscard = () => {
    if (!this.stored) return;
    clearTimeout(this.previewTimer);
    this.previewSeq += 1;
    this.draft = draftOfCadence(this.stored.cadence);
    this.error = '';
    this.errorField = '';
    void this.refreshPreview();
  };

  private onDefault = () => {
    if (!this.stored) return;
    this.draft = draftOfCadence(this.stored.defaultCadence);
    void this.refreshPreview();
  };

  private onSave = async () => {
    const draft = this.draft;
    if (!draft) return;
    const parsed = cadenceOfDraft(draft);
    if (!parsed.ok) {
      this.error = parsed.message;
      this.errorField = parsed.field;
      return;
    }
    clearTimeout(this.previewTimer);
    this.previewSeq += 1;
    this.busy = 'save';
    try {
      const due = this.sampleDue;
      const saved = await this.client.setReminderCadence(parsed.cadence);
      this.adopt(saved);
      if (due && due !== this.sampleDue) {
        this.sampleDue = due;
        void this.refreshPreview();
      }
      dispatchNcToast(this, { message: savedMessage(saved), variant: 'success' });
    } catch (error) {
      this.error = messageOf(error, 'Could not save the cadence.');
      this.errorField = '';
    } finally {
      this.busy = '';
    }
  };

  // -- the switch -----------------------------------------------------------

  /**
   * Turning reminders on shows what the first run would send and asks, as
   * the terminal does. Turning them off asks nothing: it sends nothing.
   */
  private onSwitch = async (event: CustomEvent<NcRemindersSwitchDetail>) => {
    const enabled = event.detail.enabled;
    this.busy = 'switch';
    try {
      if (enabled) {
        const firstRun = await this.client.getReminderFirstRun();
        const confirmed = await confirmDialog({
          heading: 'Turn payment reminders on?',
          message: firstRunMessage(
            firstRun,
            undefined,
            this.stored?.cadence.every != null && this.stored.cadence.stopAfterDays == null,
          ),
          confirmLabel: 'Turn on',
        });
        if (!confirmed) return;
      }
      const settings = await this.client.setRemindersEnabled(enabled);
      if (this.stored) this.stored = { ...this.stored, enabled: settings.enabled };
      dispatchNcToast(this, {
        message: enabled ? 'Reminders are on for these books.' : 'Reminders are off.',
        variant: 'success',
      });
    } catch (error) {
      dispatchNcToast(this, {
        message: messageOf(error, 'Could not change reminders.'),
        variant: 'danger',
      });
    } finally {
      this.busy = '';
    }
  };

  render(): TemplateResult {
    if (this.loadError) {
      return html`<p class="error" role="alert">${this.loadError}</p>
        <wa-button variant="brand" @click=${this.retry}>Retry</wa-button>`;
    }
    const stored = this.stored;
    const draft = this.draft;
    if (!stored || !draft) return html`<wc-spinner label="Loading reminders"></wc-spinner>`;
    const parsed = cadenceOfDraft(draft);
    const isDefault = parsed.ok && sameDraft(draft, draftOfCadence(stored.defaultCadence));
    return html`
      ${stored.warning ? html`<p class="error" role="alert">${stored.warning}</p>` : ''}
      <wc-reminder-settings
        ?enabled=${stored.enabled}
        .draft=${draft}
        summary=${this.summary}
        .sample=${this.sample}
        sample-due=${this.sampleDue}
        source=${stored.source}
        ?dirty=${this.dirty}
        ?is-default=${isDefault}
        ?readonly=${this.readonly}
        busy=${this.busy}
        error=${this.error}
        error-field=${this.errorField}
        @nc-reminders-switch=${this.onSwitch}
        @nc-cadence-draft=${this.onDraft}
        @nc-cadence-sample-due=${this.onSampleDue}
        @nc-cadence-save=${this.onSave}
        @nc-cadence-discard=${this.onDiscard}
        @nc-cadence-default=${this.onDefault}
      ></wc-reminder-settings>
    `;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'nigel-settings-reminders': NigelSettingsReminders;
  }
}
