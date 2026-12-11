import { LitElement, html, css, nothing } from 'lit';
import { customElement, property } from 'lit/decorators.js';
import './wc-switch-row.js';
import type { NcSwitchChangeDetail } from './wc-switch-row.js';
import { shortDate } from './short-date.js';

/** An offset the reminder run has dealt with. */
export interface ReminderHistoryRow {
  /** Days from the due date: negative before it, positive after. */
  offsetDays: number;
  /** The day the run dealt with it, `YYYY-MM-DD`. */
  decidedOn: string;
  /**
   * `sent`; `superseded` when a later reminder stood in for it; or `sending`
   * when a run could not confirm whether the email went — it is not sent again.
   */
  outcome: string;
}

/** An offset still to be sent. */
export interface PendingReminderRow {
  offsetDays: number;
  /** The day it falls on, `YYYY-MM-DD`. */
  dueOn: string;
}

export interface NcRemindersChangeDetail {
  enabled: boolean;
}

/** `3 days before due`, `On the due date`, `7 days after due`. */
export function reminderOffsetLabel(offsetDays: number): string {
  if (offsetDays === 0) return 'On the due date';
  const count = Math.abs(offsetDays);
  const days = count === 1 ? '1 day' : `${count} days`;
  return offsetDays < 0 ? `${days} before due` : `${days} after due`;
}

const STOPPED: Record<string, string> = {
  void: 'This invoice is void, so it is not chased.',
  paid: 'Paid in full. Nothing more will be sent.',
  draft: 'Reminders start once the invoice has been sent.',
  no_due_date: 'This invoice has no due date, so there is nothing to count from.',
  no_payment_link:
    'This invoice was not sent from Nigel, so there is no page for a reminder to link to. Send it to start reminders.',
  invoice_off:
    'Reminders are off for this invoice. It will not be chased. Turned back on, it gets the next step of the cadence; steps that fell while they were off are passed over.',
  global_off: 'Reminders are off for these books.',
  finished:
    'The cadence these books used before had run its course for this invoice when they moved to this one, so it is not chased. Turning its reminders on restarts them from the next step; steps that already fell are passed over.',
};

/** What the status line adds for someone who can turn reminders on. */
const GLOBAL_OFF_ADMIN = 'Reminders are off for these books. Turn them on in Settings → Reminders.';

/**
 * Why nothing is pending, or what happens next when something is.
 *
 * A reason the server adds later is shown as it arrived rather than hidden:
 * an invoice that is not being chased always says so.
 */
export function reminderStatusLine(
  stopped: string | null,
  pending: PendingReminderRow[],
  asOf: string,
  canTurnOn = false,
): string {
  if (stopped === 'global_off' && canTurnOn) return GLOBAL_OFF_ADMIN;
  if (stopped !== null) return STOPPED[stopped] ?? `Reminders are stopped (${stopped}).`;
  const next = pending[0];
  if (!next) return 'Every reminder in the cadence has been dealt with.';
  return asOf !== '' && next.dueOn <= asOf
    ? 'The next reminder goes out on the next run.'
    : `The next reminder goes out ${shortDate(next.dueOn)}.`;
}

/**
 * One invoice's payment reminders: the switch that takes it out of the
 * cadence, what has been sent, and what is still to come.
 *
 * The switch is **controlled**, as `wc-switch-row` is: a flip emits
 * `nc-reminders-change` and the switch stays where `enabled` has it until the
 * owner stores the new value. The switch stays usable while reminders are
 * stopped for another reason, because it is a fact about the invoice and the
 * status line already says what else is holding them back.
 */
@customElement('wc-invoice-reminders')
export class WcInvoiceReminders extends LitElement {
  static styles = css`
    :host {
      display: grid;
      gap: var(--wa-space-m);
      font-family: var(--wa-font-family-sans);
      color: var(--wa-color-text);
    }

    .scroll {
      overflow-x: auto;
    }

    table {
      width: 100%;
      border-collapse: collapse;
    }

    caption,
    thead {
      position: absolute;
      width: 1px;
      height: 1px;
      overflow: hidden;
      clip-path: inset(50%);
      white-space: nowrap;
    }

    td {
      padding: 10px 0;
      border-top: 1px solid var(--wa-color-border-soft);
      text-align: start;
      white-space: nowrap;
      font-size: var(--nc-font-size-body);
      user-select: text;
    }

    td + td {
      padding-left: 12px;
    }

    td.offset {
      width: 100%;
    }

    td.end {
      text-align: end;
    }

    tr[data-pending] td,
    tr[data-then] td {
      color: var(--wa-color-muted);
    }

    .empty {
      margin: 0;
      color: var(--wa-color-muted);
      font-size: var(--wa-font-size-s);
    }
  `;

  /** The per-invoice switch. */
  @property({ type: Boolean, reflect: true })
  enabled = false;

  @property({ attribute: false })
  history: ReminderHistoryRow[] = [];

  @property({ attribute: false })
  pending: PendingReminderRow[] = [];

  /**
   * How a repeating cadence goes on past the last pending row — `every week
   * until paid` — or null when the rows are all there is.
   */
  @property({ attribute: false })
  then: string | null = null;

  /** Why nothing is pending — the server's reason code — or null. */
  @property({ attribute: false })
  stopped: string | null = null;

  /** The day the state was read on, `YYYY-MM-DD`. */
  @property({ type: String, attribute: 'as-of' })
  asOf = '';

  /** A write is in flight: the switch waits for it. */
  @property({ type: Boolean, reflect: true })
  busy = false;

  /**
   * Whoever is looking may turn reminders on for the books — an admin — so
   * the line that says they are off also says where.
   */
  @property({ type: Boolean, attribute: 'can-turn-on' })
  canTurnOn = false;

  private onSwitch = (event: Event): void => {
    event.stopPropagation();
    const { checked } = (event as CustomEvent<NcSwitchChangeDetail>).detail;
    this.dispatchEvent(
      new CustomEvent<NcRemindersChangeDetail>('nc-reminders-change', {
        detail: { enabled: checked },
        bubbles: true,
        composed: true,
      }),
    );
  };

  private outcomeLabel(outcome: string): string {
    if (outcome === 'sent') return 'Sent';
    if (outcome === 'superseded') return 'Passed over';
    if (outcome === 'sending') return 'Unconfirmed';
    return outcome;
  }

  private renderRows() {
    if (this.history.length === 0 && this.pending.length === 0) {
      return html`<p class="empty" data-empty>No reminders have been sent.</p>`;
    }
    return html`
      <div class="scroll">
        <table>
          <caption>
            Reminders
          </caption>
          <thead>
            <tr>
              <th scope="col">Date</th>
              <th scope="col">Reminder</th>
              <th scope="col">Status</th>
            </tr>
          </thead>
          <tbody>
            ${this.history.map(
              (row) => html`
                <tr data-history=${row.offsetDays}>
                  <td>${shortDate(row.decidedOn)}</td>
                  <td class="offset">${reminderOffsetLabel(row.offsetDays)}</td>
                  <td class="end" data-outcome>${this.outcomeLabel(row.outcome)}</td>
                </tr>
              `,
            )}
            ${this.pending.map(
              (row) => html`
                <tr data-pending=${row.offsetDays}>
                  <td>${shortDate(row.dueOn)}</td>
                  <td class="offset">${reminderOffsetLabel(row.offsetDays)}</td>
                  <td class="end" data-outcome>
                    ${this.asOf !== '' && row.dueOn <= this.asOf ? 'Next run' : 'Scheduled'}
                  </td>
                </tr>
              `,
            )}
            ${this.then && this.pending.length > 0
              ? html`<tr data-then>
                  <td></td>
                  <td class="offset" colspan="2">Then ${this.then}</td>
                </tr>`
              : nothing}
          </tbody>
        </table>
      </div>
    `;
  }

  render() {
    return html`
      <wc-switch-row
        label="Send payment reminders"
        description=${reminderStatusLine(this.stopped, this.pending, this.asOf, this.canTurnOn)}
        ?checked=${this.enabled}
        ?disabled=${this.busy}
        @nc-switch-change=${this.onSwitch}
      ></wc-switch-row>
      ${this.renderRows()}
    `;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'wc-invoice-reminders': WcInvoiceReminders;
  }
  interface HTMLElementEventMap {
    'nc-reminders-change': CustomEvent<NcRemindersChangeDetail>;
  }
}
