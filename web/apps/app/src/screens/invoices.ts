import {
  LitElement,
  html,
  css,
  nothing,
  type PropertyValues,
  type TemplateResult,
} from 'lit';
import { customElement, property, state } from 'lit/decorators.js';
import { controlsCss } from '@nigel/theme';
import '@awesome.me/webawesome/dist/components/button/button.js';
import '@nigel/ui';
import { cancellationReport, cancelRequest } from './cancel-emails.js';
import {
  confirmDialog,
  cancelConfirmDialog,
  dispatchNcToast,
  EMPTY_INVOICE_FORM,
  newInvoiceForm,
  paymentFormFor,
  validateInvoiceForm,
  validatePaymentForm,
  type InvoiceClientOption,
  type InvoiceFormErrors,
  type InvoiceFormValue,
  type NcActionDetail,
  type NcInvoiceFormChangeDetail,
  type NcPaymentFormChangeDetail,
  type NcRemindersChangeDetail,
  type PaymentFormErrors,
  type PaymentFormValue,
  type SendFailureView,
  type SendStepView,
  type NcSendMessageDetail,
} from '@nigel/ui';

import { ApiError, type ApiClient } from '../api/index.js';
import { SignalWatcher } from '../mixins/signal-watcher.js';
import { getAppStore, type AppStore } from '../state/app-store.js';
import type {
  AgingReport,
  Client,
  InvoiceDetail,
  InvoiceListRow,
} from '../api/types.js';
import {
  activeStatusFilter,
  detailActions,
  detailBalance,
  detailLineItems,
  dueNote,
  emailSubject,
  invoiceFormFrom,
  invoiceListParams,
  invoicePatch,
  invoiceTableRows,
  newInvoiceRequest,
  payRequest,
  rowsWithStatus,
  sendStepViews,
  statusChips,
  today,
  deleteConfirmationMessage,
  voidConfirmationMessage,
} from './invoice-data.js';
import {
  invoicingGuardrailMessage,
  sendFailureMessage,
  failedStep,
  completedSteps,
} from './invoicing-errors.js';
import { routeToHash } from './hash-route.js';
import { EmailDraftController, reasonOf } from './email-draft.js';
import type { ScreenContext } from './context.js';
import type { ScreenId } from './registry.js';

/** Which of the screen's four views the route is asking for. */
type View = 'list' | 'detail' | 'edit' | 'new';

/**
 * The invoice a route names, or null when it names none it could fetch.
 *
 * `viewOf` is expressed in terms of this rather than in terms of the raw
 * parameter: a `number` the loader cannot parse must not select a view that
 * needs one, or the screen renders the previous invoice's detail — with live
 * Send, Void and Record-payment actions — under a URL asking for another.
 */
export function invoiceNumberOf(params: URLSearchParams): number | null {
  const raw = params.get('number');
  if (raw === null || raw.trim() === '') return null;
  const parsed = Number(raw);
  return Number.isInteger(parsed) && parsed > 0 ? parsed : null;
}

function viewOf(params: URLSearchParams): View {
  if (params.get('new') === '1') return 'new';
  if (invoiceNumberOf(params) !== null) return params.get('edit') === '1' ? 'edit' : 'detail';
  return 'list';
}

/** A `number` was asked for and is not one an invoice could have. */
function hasUnusableNumber(params: URLSearchParams): boolean {
  const raw = params.get('number');
  return raw !== null && raw.trim() !== '' && invoiceNumberOf(params) === null;
}

/**
 * Whether the list is one client's invoices.
 *
 * The Outstanding card is account-wide — `/api/invoices/aging` takes no
 * client — so it may only sit above a list of the same invoices it describes.
 * Above one client's list its total reads as that client's balance. A status
 * chip does not count: it narrows the table under the chips, while the card
 * and the chips' own counts above it still describe every invoice.
 */
function isFilteredList(params: URLSearchParams): boolean {
  return invoiceListParams(params).clientId !== undefined;
}

/**
 * Invoices: the list, one invoice, the editor and the new-invoice form.
 *
 * One screen with four views keyed off `ctx.params`, which is the reports
 * screen's arrangement; the router maps `#/invoices/{n}` onto `number`, so
 * every view is still a set of params. Filters navigate rather than set state, so they are links and a
 * filtered list is a URL somebody can keep.
 *
 * The **editor is a full view, not a dialog**: `wc-manager-dialog` fits a
 * rule's six fields, and an invoice with eight line items inside one is a
 * scrolling box inside a scrolling page. The send dialog is the opposite
 * departure — it is the one confirmation that survives its own request,
 * because the step trace has nowhere else to be rendered.
 *
 * Every mutation refetches rather than splicing: a send moves a status, a
 * payment moves a status and a balance, and a void changes what the aging
 * card reports for every other row on the screen.
 */
@customElement('nigel-invoices-screen')
export class NigelInvoicesScreen extends SignalWatcher(LitElement) {
  static styles = [controlsCss, css`
    :host {
      display: flex;
      flex-direction: column;
      gap: 16px;
      font-family: var(--wa-font-family-sans);
      color: var(--wa-color-text);
    }

    header {
      display: flex;
      flex-wrap: wrap;
      align-items: flex-start;
      justify-content: space-between;
      gap: 12px;
    }

    h1 {
      margin: 0;
      font-size: var(--nc-font-size-display);
      font-weight: var(--wa-font-weight-medium);
      letter-spacing: var(--nc-letter-spacing-tight);
      line-height: 1.2;
    }

    .actions {
      display: flex;
      flex-wrap: wrap;
      gap: var(--wa-space-s, 8px);
    }

    .chip {
      padding: var(--wa-space-2xs, 4px) var(--wa-space-s, 8px);
      border: 1px solid var(--wa-color-border);
      border-radius: var(--wa-radius-pill, 999px);
      color: inherit;
      text-decoration: none;
    }

    .chip:focus-visible {
      outline: 2px solid var(--wa-color-focus);
      outline-offset: 2px;
    }

    .back {
      color: var(--wa-color-brand);
      font-size: var(--wa-font-size-s, 13px);
      text-decoration: none;
    }

    .columns {
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(18rem, 1fr));
      gap: 16px;
      align-items: start;
    }

    .error {
      margin: 0;
      color: var(--wa-color-danger);
    }

    .link-list {
      display: grid;
      gap: var(--wa-space-2xs, 4px);
      margin: 0;
      font-size: var(--nc-font-size-control);
      overflow-wrap: anywhere;
    }

    .link-list dt {
      color: var(--wa-color-text);
    }

    .link-list dd {
      margin: 0 0 var(--wa-space-s, 8px);
    }

    .link-list dd.message {
      white-space: pre-wrap;
      user-select: text;
      -webkit-user-select: text;
    }

    .link-list a {
      color: var(--wa-color-brand);
      text-decoration: none;
    }

    .link-list a:hover {
      text-decoration: underline;
    }

    .note {
      margin: 0;
      font-size: var(--nc-font-size-meta);
      color: var(--wa-color-muted);
    }
  `];

  @property({ attribute: false })
  client!: ApiClient;

  @property({ attribute: false })
  params: URLSearchParams = new URLSearchParams();

  @property({ attribute: false })
  navigate?: (screen: ScreenId, params?: URLSearchParams) => void;

  @state() private rows: InvoiceListRow[] = [];
  @state() private aging: AgingReport | null = null;
  @state() private detail: InvoiceDetail | null = null;
  @state() private clients: Client[] = [];
  @state() private nextNumber: number | null = null;

  @state() private loading = false;
  /** A load that failed: there is nothing to show, so the whole view is it. */
  @state() private error: string | null = null;
  /**
   * A refused action on data that loaded fine — a 409 on void, a payment the
   * server would not take.
   *
   * Deliberately not `error`: a guardrail is a normal answer, and rendering it
   * through the "that did not load" state would blank the invoice the user is
   * being told something about. It lands in a notice above the detail instead,
   * which is the manager screens' alert-region rule, one screen over.
   */
  @state() private actionError: string | null = null;
  /**
   * What an action that *succeeded* could not finish: a Stripe link a void left
   * live, a page a payment could not republish. Held beside `actionError`
   * rather than in it — the action worked, and a danger notice would say it had
   * not. The sentences come from Rust verbatim; nothing here re-derives them.
   */
  @state() private actionWarnings: string[] = [];

  /** The rendered invoice page for the send dialog, and how the fetch went. */
  @state() private previewHtml = '';
  @state() private previewError = '';
  @state() private previewLoading = false;
  @state() private busy = false;

  @state() private form: InvoiceFormValue = EMPTY_INVOICE_FORM;
  @state() private formErrors: InvoiceFormErrors = {};
  @state() private formError: string | null = null;

  @state() private payment: PaymentFormValue | null = null;
  @state() private paymentErrors: PaymentFormErrors = {};
  @state() private paymentError: string | null = null;

  /** The send dialog's message box and the email it previews. */
  private readonly emailDraft = new EmailDraftController(this, {
    loadDefault: async () => (await this.client.getCompany()).invoiceEmailGreeting,
    fetchPreview: (greeting) => {
      const detail = this.detail;
      if (!detail) return Promise.reject(new Error('No invoice is open.'));
      return this.client.invoiceEmailPreview(detail.number, { greeting });
    },
  });

  @state() private sendOpen = false;
  @state() private sendPhase: 'confirm' | 'sending' | 'sent' | 'failed' = 'confirm';
  @state() private sendSteps: SendStepView[] = [];
  @state() private sendWarnings: string[] = [];
  @state() private sendFailure: SendFailureView | null = null;
  @state() private sentUrl = '';

  private appStore: AppStore = getAppStore();

  /** Only an admin turns reminders on for the books. */
  private get canTurnOnReminders(): boolean {
    const role = this.appStore.session.principal.get()?.role;
    return role === undefined || role === 'admin';
  }

  /**
   * The route the shown data answers, so a re-render does not refetch.
   *
   * Null rather than the empty string, because the empty string is a real
   * route — the unfiltered list — and a sentinel that collides with a value
   * would leave that one view never loading.
   */
  private loadedKey: string | null = null;

  /** Drops an answer whose request is no longer the current one. */
  private loadSeq = 0;

  private get invoicing() {
    return this.appStore.status.get()?.invoicing;
  }

  private get pdfExport(): boolean {
    return this.appStore.status.get()?.pdfExport ?? true;
  }

  willUpdate(changed: PropertyValues<this>): void {
    if (!changed.has('params')) return;
    const key = this.params.toString();
    if (key === this.loadedKey) return;
    // The route is moving, so any open dialog belongs to the invoice being
    // left behind. `refresh()` calls `load` directly and deliberately does not
    // come through here, which is what lets the send dialog outlive its own
    // request.
    this.closeDialogs();
    void this.load(key);
  }

  /** Drop every dialog and its half-filled form. */
  private closeDialogs(): void {
    this.payment = null;
    this.paymentErrors = {};
    this.paymentError = null;
    this.sendOpen = false;
    this.sendPhase = 'confirm';
    this.sendSteps = [];
    this.sendFailure = null;
    this.sentUrl = '';
    this.emailDraft.close();
  }

  private async load(key: string, keepActionError = false): Promise<void> {
    const seq = (this.loadSeq += 1);
    const view = viewOf(this.params);
    const number = invoiceNumberOf(this.params);
    this.loading = true;
    this.error = null;
    // A refetch that a refusal triggered keeps the refusal; a route change
    // drops it, because it was about the invoice being left behind. The void
    // warnings follow the same rule for the same reason.
    if (!keepActionError) {
      this.actionError = null;
      this.actionWarnings = [];
    }

    // Answered before anything is fetched, rather than left to fall through the
    // view branches: the fall-through marked the route loaded and kept the
    // previous invoice — and its actions — on screen under the new URL.
    if (hasUnusableNumber(this.params)) {
      this.detail = null;
      this.error = `“${this.params.get('number')}” is not an invoice number.`;
      this.loadedKey = null;
      this.loading = false;
      return;
    }

    try {
      if (view === 'list') {
        const [rows, aging] = await Promise.all([
          this.client.getInvoices(invoiceListParams(this.params)),
          isFilteredList(this.params) ? Promise.resolve(null) : this.agingOrNull(),
        ]);
        if (seq !== this.loadSeq) return;
        this.rows = rows;
        this.aging = aging;
      } else if (view === 'new') {
        // Active only: `create_invoice` refuses an archived client, so the
        // picker must not offer one.
        const [clients, next] = await Promise.all([
          this.client.getClients(),
          this.client.getNextInvoiceNumber(),
        ]);
        if (seq !== this.loadSeq) return;
        this.clients = clients;
        this.nextNumber = next.number;
        this.detail = null;
        this.form = newInvoiceForm(today());
        this.formErrors = {};
        this.formError = null;
      } else if (number !== null) {
        const detail = await this.client.getInvoice(number);
        if (seq !== this.loadSeq) return;
        this.detail = detail;
        if (view === 'edit') {
          // Archived included, because an invoice raised before its client was
          // archived still names it: a list without it would render the Client
          // select blank. The select is disabled in edit mode — an invoice
          // stays with the client it was raised for — so nothing archived
          // becomes choosable here.
          this.clients = await this.client.getClients(true);
          if (seq !== this.loadSeq) return;
          this.form = invoiceFormFrom(detail);
          this.formErrors = {};
          this.formError = null;
        }
      }
      this.loadedKey = key;
    } catch (cause) {
      if (seq !== this.loadSeq) return;
      this.loadedKey = null;
      this.error =
        cause instanceof ApiError ? cause.message : 'Could not load the invoices.';
    } finally {
      if (seq === this.loadSeq) this.loading = false;
    }
  }

  /**
   * The Outstanding card is secondary to the list it sits above.
   *
   * A failure there renders as no card rather than as no invoices — the
   * dashboard's per-card reasoning, one card down.
   */
  private async agingOrNull(): Promise<AgingReport | null> {
    try {
      return await this.client.getAging();
    } catch {
      return null;
    }
  }

  /** Refetch whatever the current route shows, after a write. */
  private async refresh(keepActionError = false): Promise<void> {
    this.loadedKey = null;
    await this.load(this.params.toString(), keepActionError);
  }

  private go(changes: Record<string, string | null>): void {
    const next = new URLSearchParams(this.params);
    for (const [key, value] of Object.entries(changes)) {
      if (value === null) next.delete(key);
      else next.set(key, value);
    }
    this.navigate?.('invoices', next);
  }

  private href(changes: Record<string, string | null>): string {
    const next = new URLSearchParams(this.params);
    for (const [key, value] of Object.entries(changes)) {
      if (value === null) next.delete(key);
      else next.set(key, value);
    }
    return routeToHash({ screen: 'invoices', params: next });
  }

  // -- writes ---------------------------------------------------------------

  private handleFormChange = (event: Event): void => {
    this.form = (event as CustomEvent<NcInvoiceFormChangeDetail>).detail.value;
  };

  private handleCreate = async (): Promise<void> => {
    if (this.busy) return;
    const errors = validateInvoiceForm(this.form);
    this.formErrors = errors;
    if (Object.keys(errors).length > 0) return;

    const request = newInvoiceRequest(this.form);
    if (!request) return;

    this.busy = true;
    this.formError = null;
    try {
      const created = await this.client.createInvoice(request);
      this.go({ new: null, number: String(created.number) });
    } catch (error) {
      this.formError = invoicingGuardrailMessage(error, 'invoice');
    } finally {
      this.busy = false;
    }
  };

  private handleSaveEdit = async (): Promise<void> => {
    const detail = this.detail;
    if (!detail || this.busy) return;

    const errors = validateInvoiceForm(this.form);
    this.formErrors = errors;
    if (Object.keys(errors).length > 0) return;

    const patch = invoicePatch(detail, this.form);
    // An all-absent PATCH is a 400: a save with nothing changed is a close.
    if (Object.keys(patch).length === 0) {
      this.go({ edit: null });
      return;
    }

    this.busy = true;
    this.formError = null;
    try {
      await this.client.updateInvoice(detail.number, patch);
      this.go({ edit: null });
    } catch (error) {
      this.formError = invoicingGuardrailMessage(error, 'invoice');
    } finally {
      this.busy = false;
    }
  };

  private handleVoid = async (): Promise<void> => {
    const detail = this.detail;
    if (!detail) return;

    let audience;
    try {
      audience = await this.client.voidRecipients(detail.number);
    } catch (error) {
      this.actionError = invoicingGuardrailMessage(error, 'invoice');
      return;
    }
    const choice = await cancelConfirmDialog({
      heading: `Void invoice #${detail.number}?`,
      message: voidConfirmationMessage(detail),
      recipients: audience.recipients,
      caution: audience.notice,
      cautions: audience.cautions,
      opening: audience.opening,
      noteCaution: audience.noteCaution,
      nobody: `Nobody will be emailed: ${audience.nobody ?? 'the client has no email address'}.`,
      confirmLabel: 'Void and email',
      withoutEmailLabel: 'Void without email',
      aloneLabel: 'Void invoice',
    });
    if (!choice) return;

    this.busy = true;
    try {
      const result = await this.client.voidInvoice(
        detail.number,
        cancelRequest(choice, audience.recipients),
      );
      this.actionError = null;
      const report = cancellationReport(result.emails);
      if (report.emailed) dispatchNcToast(this, { variant: 'success', message: report.emailed });
      // A teardown that could not reach Stripe or R2 is a normal answer, not a
      // failure: the invoice is void, and what is still live is something a
      // person has to go and deal with — including, when there is one, the
      // payment link's own address.
      this.actionWarnings = [...(result.teardownWarnings ?? []), ...report.warnings];
      await this.refresh(this.actionWarnings.length > 0);
    } catch (error) {
      // `confirmDialog()` has already resolved and removed itself, so the
      // refusal lands above the invoice it is about — never in place of it.
      // The refetch stands because a refusal can mean the view is stale:
      // `already_void` is somebody else having voided it in another tab.
      this.actionError = invoicingGuardrailMessage(error, 'invoice');
      await this.refresh(true);
    } finally {
      this.busy = false;
    }
  };

  private handleDuplicate = async (): Promise<void> => {
    const detail = this.detail;
    if (!detail) return;

    this.busy = true;
    try {
      const created = await this.client.duplicateInvoice(detail.number);
      // The route change reloads, so the toast is what survives to say the
      // copy happened — dispatched while this element is still in the tree.
      dispatchNcToast(this, {
        variant: 'success',
        message: `Duplicated invoice #${detail.number} as draft #${created.number}.`,
      });
      this.actionError = null;
      this.go({ number: String(created.number), edit: null });
    } catch (error) {
      this.actionError = invoicingGuardrailMessage(error, 'invoice');
      await this.refresh(true);
    } finally {
      this.busy = false;
    }
  };

  private handleDelete = async (): Promise<void> => {
    const detail = this.detail;
    if (!detail) return;

    const confirmed = await confirmDialog({
      heading: `Delete draft invoice #${detail.number}?`,
      message: deleteConfirmationMessage(detail),
      confirmLabel: 'Delete invoice',
      variant: 'danger',
    });
    if (!confirmed) return;

    this.busy = true;
    try {
      await this.client.deleteInvoice(detail.number);
      // There is nothing left to refresh or to render a success into: the route
      // change drops `actionError`/`actionWarnings` and reloads the list, so a
      // toast is what survives to say the delete happened. Dispatched before
      // the navigation, while this element is still the one in the tree the
      // event has to bubble out of.
      dispatchNcToast(this, {
        variant: 'success',
        message: `Deleted invoice #${detail.number}. Invoice numbers are not reused.`,
      });
      this.go({ number: null, edit: null });
    } catch (error) {
      // Void's reasoning: `confirmDialog()` is already gone, so the refusal
      // lands above the invoice it is about, and the refetch stands because a
      // refusal can mean another tab has moved this invoice on.
      this.actionError = invoicingGuardrailMessage(error, 'invoice');
      await this.refresh(true);
    } finally {
      this.busy = false;
    }
  };

  private dismissActionError = (): void => {
    this.actionError = null;
  };

  /**
   * One warning, not all of them: the two-warning case — a live payment link
   * *and* a page still up — is the one this exists for, and dealing with the
   * link is no reason to lose the sentence about the page.
   */
  private dismissActionWarning(index: number): void {
    this.actionWarnings = this.actionWarnings.filter((_, i) => i !== index);
  }

  private openPayment = (): void => {
    const detail = this.detail;
    if (!detail) return;
    this.payment = paymentFormFor(detail.balance, today());
    this.paymentErrors = {};
    this.paymentError = null;
  };

  private closePayment = (): void => {
    this.payment = null;
    this.paymentErrors = {};
    this.paymentError = null;
  };

  private handlePaymentChange = (event: Event): void => {
    this.payment = (event as CustomEvent<NcPaymentFormChangeDetail>).detail.value;
  };

  private handleRecordPayment = async (): Promise<void> => {
    const detail = this.detail;
    const payment = this.payment;
    if (!detail || !payment || this.busy) return;

    const errors = validatePaymentForm(payment);
    this.paymentErrors = errors;
    if (Object.keys(errors).length > 0) return;

    this.busy = true;
    this.paymentError = null;
    try {
      const result = await this.client.payInvoice(detail.number, payRequest(payment));
      this.closePayment();
      // A republish that could not reach R2 is a normal answer, not a failure:
      // the payment is recorded, and the stale page is somebody's next task.
      const warnings = result.republishWarnings ?? [];
      // The refetch keeps them for the reason a void's are kept: the write went
      // through, and what could not be corrected is still true afterwards.
      await this.refresh(warnings.length > 0);
      this.actionWarnings = warnings;
    } catch (error) {
      this.paymentError = invoicingGuardrailMessage(error, 'invoice');
    } finally {
      this.busy = false;
    }
  };

  /**
   * The detail the write answers is the new state, so it is taken as is: the
   * switch moves when the server has stored it, and stays put on a failure.
   */
  private handleRemindersChange = async (event: Event): Promise<void> => {
    const detail = this.detail;
    if (!detail || this.busy) return;
    const { enabled } = (event as CustomEvent<NcRemindersChangeDetail>).detail;

    this.busy = true;
    this.actionError = null;
    try {
      this.detail = await this.client.setInvoiceReminders(detail.number, enabled);
    } catch (error) {
      this.actionError = invoicingGuardrailMessage(error, 'invoice');
    } finally {
      this.busy = false;
    }
  };

  private openSend = (): void => {
    this.sendOpen = true;
    this.sendPhase = 'confirm';
    this.sendSteps = [];
    this.sendFailure = null;
    this.sentUrl = '';
    void this.loadPreview();
    void this.emailDraft.open();
  };

  private handleMessage = (event: Event): void => {
    this.emailDraft.edit((event as CustomEvent<NcSendMessageDetail>).detail.value);
  };

  /**
   * The document the client will get, fetched when the dialog opens and not
   * before: it is a whole render of the invoice, and the detail view already
   * offers one behind a disclosure for anyone browsing.
   */
  private async loadPreview(): Promise<void> {
    const detail = this.detail;
    if (!detail) return;
    this.previewHtml = '';
    this.previewError = '';
    this.previewLoading = true;
    try {
      this.previewHtml = await this.client.invoicePreviewHtml(detail.number);
    } catch (error) {
      // The server's own sentence — a broken custom template names its path,
      // and that is the thing this dialog exists to catch before a send.
      this.previewError = reasonOf(error, 'Could not build the preview.');
    } finally {
      this.previewLoading = false;
    }
  }

  private closeSend = (): void => {
    this.sendOpen = false;
    this.emailDraft.close();
    // The status, the balance and the Outstanding card all moved if it went out.
    void this.refresh();
  };

  private handleSend = async (): Promise<void> => {
    const detail = this.detail;
    if (!detail) return;

    this.sendPhase = 'sending';
    this.sendWarnings = [];
    this.sendFailure = null;
    this.sendSteps = sendStepViews({ running: 'config' });
    const greeting = this.emailDraft.greeting;
    this.emailDraft.close();

    try {
      const result = await this.client.sendInvoice(
        detail.number,
        greeting === undefined ? {} : { greeting },
      );
      this.sendSteps = sendStepViews({ completed: result.steps });
      this.sendWarnings = [...(result.configWarnings ?? []), ...(result.warnings ?? [])];
      this.sentUrl = result.publicUrl;
      this.sendPhase = 'sent';
      this.detail = result.invoice;
    } catch (error) {
      this.sendSteps = sendStepViews({
        completed: completedSteps(error),
        failed: failedStep(error),
      });
      this.sendFailure = sendFailureMessage(error, detail.number);
      this.sendPhase = 'failed';
    }
  };

  private handleSync = async (): Promise<void> => {
    if (this.busy) return;
    this.busy = true;
    try {
      const result = await this.client.syncInvoices();
      const failed = result.failures.length;
      dispatchNcToast(this, {
        variant: failed > 0 ? 'danger' : 'success',
        message:
          `Checked ${result.invoicesChecked}, recorded ${result.recorded}.` +
          (failed > 0
            ? ` ${failed} could not be checked: ${result.failures
                .map((failure) => `#${failure.number}`)
                .join(', ')}.`
            : ''),
      });
      await this.refresh();
    } catch (error) {
      dispatchNcToast(this, {
        variant: 'danger',
        message: invoicingGuardrailMessage(error, 'invoice'),
      });
    } finally {
      this.busy = false;
    }
  };

  // -- rendering ------------------------------------------------------------

  render() {
    if (this.error) {
      // The filters, the New-invoice button and the Outstanding card all live inside
      // `renderList`, so a failed load leaves no control on screen. The way back
      // to the unfiltered list has to be here, or the only exit is the sidebar.
      return html`
        <wc-empty-state icon="wc-icon-invoice" heading="That did not load">
          <p class="error">${this.error}</p>
          <a
            class="chip"
            data-reset
            href=${'#/invoices'}
            >All invoices</a
          >
        </wc-empty-state>
      `;
    }

    if (this.loading) {
      return html`<wc-spinner size="l" show-label label="Loading invoices"></wc-spinner>`;
    }

    switch (viewOf(this.params)) {
      case 'new':
        return this.renderEditor('create');
      case 'edit':
        return this.renderEditor('edit');
      case 'detail':
        return this.renderDetail();
      default:
        return this.renderList();
    }
  }

  private renderList() {
    const syncConfigured = this.invoicing?.syncConfigured ?? false;
    const status = activeStatusFilter(this.params);
    const shown = rowsWithStatus(this.rows, status);
    const chips = [
      ...statusChips(this.rows, (value) => this.href({ status: value })),
      ...(this.params.get('clientId')
        ? [{ value: 'clear-client', label: 'Clear client filter', href: this.href({ clientId: null }) }]
        : []),
    ];

    return html`
      <header>
        <h1>Invoices</h1>
        <wc-action-pills
          data-list-actions
          .actions=${[
            {
              key: 'sync',
              label: 'Sync now',
              icon: 'refresh',
              disabled: !syncConfigured || this.busy,
              hint: 'Pull paid Stripe checkouts and record them',
              ...(syncConfigured
                ? {}
                : { reason: 'Sync needs stripe_secret_key, which is not set.' }),
            },
            { key: 'new', label: 'New invoice', icon: 'plus', tone: 'primary' },
          ]}
          align="end"
          @nc-action=${this.handleListAction}
        ></wc-action-pills>
      </header>

      ${this.aging
        ? html`<wc-aging-bars
            .buckets=${this.aging.buckets}
            .total=${this.aging.outstanding}
            as-of=${this.aging.asOf}
            href="#/reports?report=aging"
          ></wc-aging-bars>`
        : nothing}
      ${isFilteredList(this.params)
        ? html`<p class="note" data-aging-filtered>
            A/R aging covers every open invoice, so it is hidden while the list is
            filtered to one client. <a href="#/reports?report=aging">View the aging report →</a>
          </p>`
        : nothing}

      <wc-filtered-list label="Invoice filters">
        <span class="label" slot="filters">Status</span>
        <wc-filter-chips slot="filters" .chips=${chips} active=${status}></wc-filter-chips>

        <wc-invoice-table
          .rows=${invoiceTableRows(shown)}
          empty-message=${this.rows.length === 0
            ? 'No invoices yet — start one with New invoice.'
            : 'No invoices with this status.'}
        ></wc-invoice-table>
      </wc-filtered-list>
    `;
  }

  private handleListAction = (event: Event): void => {
    const { key } = (event as CustomEvent<NcActionDetail>).detail;
    if (key === 'sync') void this.handleSync();
    if (key === 'new') this.go({ new: '1' });
  };

  private handleDetailAction = (event: Event): void => {
    const { key } = (event as CustomEvent<NcActionDetail>).detail;
    switch (key) {
      case 'send':
        this.openSend();
        break;
      case 'pay':
        this.openPayment();
        break;
      case 'edit':
        this.go({ edit: '1' });
        break;
      case 'duplicate':
        void this.handleDuplicate();
        break;
      case 'delete':
        void this.handleDelete();
        break;
      case 'void':
        void this.handleVoid();
        break;
    }
  };

  private renderDetail() {
    const detail = this.detail;
    if (!detail) return nothing;

    const sendBlock = this.sendBlockReason(detail);

    return html`
      ${this.actionError
        ? html`<wc-notice-bar
            variant="danger"
            data-action-error
            message=${this.actionError}
            action-label="Dismiss"
            @nc-notice-action=${this.dismissActionError}
          ></wc-notice-bar>`
        : nothing}
      ${this.actionWarnings.map(
        (warning, index) =>
          html`<wc-notice-bar
            variant="warning"
            data-action-warning
            message=${warning}
            action-label="Dismiss"
            @nc-notice-action=${() => this.dismissActionWarning(index)}
          ></wc-notice-bar>`
      )}

      <wc-invoice-summary
        .number=${detail.number}
        status=${detail.status}
        .clientName=${detail.client?.name ?? null}
        .clientEmail=${detail.client?.email ?? null}
        .total=${detail.total}
        .balance=${detailBalance(detail)}
        .currency=${detail.currency}
        .issueDate=${detail.issueDate}
        .dueDate=${detail.dueDate}
        .dueNote=${dueNote(detail, detail.asOf)}
      >
        <wc-action-pills
          slot="actions"
          data-detail-actions
          align="end"
          .actions=${detailActions(detail, { sendBlock, busy: this.busy })}
          @nc-action=${this.handleDetailAction}
        ></wc-action-pills>
      </wc-invoice-summary>

      <wc-panel heading="Line items">
        <wc-line-items
          readonly
          caption="Line items"
          caption-hidden
          .items=${detailLineItems(detail)}
          .total=${detail.total}
          .currency=${detail.currency}
        ></wc-line-items>
      </wc-panel>

      <div class="columns">
        <wc-panel heading="Payments">
          <wc-payment-list
            .payments=${detail.payments}
            .currency=${detail.currency}
          ></wc-payment-list>
        </wc-panel>
        <wc-panel heading="Published">${this.renderPublished(detail)}</wc-panel>
        <wc-panel heading="Reminders">
          <wc-invoice-reminders
            data-reminders
            ?enabled=${detail.reminders.enabled}
            ?busy=${this.busy}
            as-of=${detail.asOf}
            .history=${detail.reminders.history}
            .pending=${detail.reminders.pending}
            .then=${detail.reminders.then ?? null}
            .stopped=${detail.reminders.stopped}
            ?can-turn-on=${this.canTurnOnReminders}
            @nc-reminders-change=${this.handleRemindersChange}
          ></wc-invoice-reminders>
        </wc-panel>
      </div>

      <wc-invoice-preview
        .src=${this.client.invoicePreviewUrl(detail.number, 'html')}
        .pdfSrc=${this.client.invoicePreviewUrl(detail.number, 'pdf')}
        .pdfTarget=${this.client.invoicePreviewTarget(detail.number)}
        .pdfAvailable=${this.pdfExport}
        .missing=${this.invoicing?.missing ?? []}
      ></wc-invoice-preview>

      ${this.renderPaymentDialog(detail)} ${this.renderSendDialog(detail, sendBlock)}
    `;
  }

  private renderPublished(detail: InvoiceDetail) {
    if (!detail.publicUrl && !detail.stripePaymentLinkUrl) {
      return html`<p class="note">
        Nothing published yet. Sending creates the page and the payment link.
      </p>`;
    }

    return html`
      <dl class="link-list">
        ${detail.publicUrl
          ? html`<dt>Invoice page</dt>
              <dd data-public-url>
                <a href=${detail.publicUrl} target="_blank" rel="noreferrer"
                  >${detail.publicUrl}</a
                >
              </dd>`
          : nothing}
        ${detail.stripePaymentLinkUrl
          ? html`<dt>Payment link</dt>
              <dd data-pay-link>
                <a href=${detail.stripePaymentLinkUrl} target="_blank" rel="noreferrer"
                  >${detail.stripePaymentLinkUrl}</a
                >
              </dd>`
          : nothing}
        ${detail.emailGreeting
          ? html`<dt>Message sent</dt>
              <dd class="message" data-email-greeting>${detail.emailGreeting}</dd>`
          : nothing}
      </dl>
    `;
  }

  /**
   * Cautions worth reading before confirming, never refusals. The `/i`-prefix
   * warning is the server's sentence verbatim, off `/api/status`.
   */
  private sendCautions(): string[] {
    const warning = this.invoicing?.publicBaseUrlWarning;
    return warning ? [warning] : [];
  }

  /**
   * Why this installation cannot send, in one sentence, or empty when it can.
   * What the invoice itself rules out is `detailActions`' to say.
   */
  private sendBlockReason(detail: InvoiceDetail): string {
    if (detail.client && detail.client.email === null) {
      return `${detail.client.name} has no email address. Add one on the client before sending.`;
    }
    // A send without the `pdf` feature stops at the render step, because the
    // PDF is attached to the email. Said here rather than discovered three
    // steps in — the preview below still renders.
    if (!this.pdfExport) {
      return 'This build cannot send — PDF support is not compiled in, and the invoice PDF is attached to the email.';
    }
    const invoicing = this.invoicing;
    if (invoicing && !invoicing.sendConfigured) {
      return invoicing.missing.length > 0
        ? `Sending needs ${invoicing.missing.join(', ')}, which ${
            invoicing.missing.length === 1 ? 'is' : 'are'
          } not set.`
        : 'Sending is not configured yet.';
    }
    return '';
  }

  private renderPaymentDialog(detail: InvoiceDetail) {
    const payment = this.payment;
    if (!payment) return nothing;

    return html`
      <wc-manager-dialog
        open
        heading=${`Record a payment against #${detail.number}`}
        confirm-label="Record payment"
        ?busy=${this.busy}
        .error=${this.paymentError}
        @nc-manager-save=${this.handleRecordPayment}
        @nc-manager-cancel=${this.closePayment}
      >
        <wc-payment-form
          .value=${payment}
          .errors=${this.paymentErrors}
          .balance=${detail.balance}
          ?disabled=${this.busy}
          @nc-payment-form-change=${this.handlePaymentChange}
        ></wc-payment-form>
      </wc-manager-dialog>
    `;
  }

  private renderSendDialog(detail: InvoiceDetail, blocked: string) {
    if (!this.sendOpen) return nothing;

    return html`
      <wc-send-dialog
        open
        .number=${detail.number}
        .total=${detail.total}
        .currency=${detail.currency}
        .client=${detail.client?.name ?? ''}
        .recipient=${detail.client?.email ?? ''}
        .publishHost=${hostOf(detail.publicUrl)}
        .subject=${emailSubject(detail.number, this.appStore.status.get()?.companyName ?? '')}
        .previewHtml=${this.previewHtml}
        .previewError=${this.previewError}
        .previewLoading=${this.previewLoading}
        .pdfTarget=${this.client.invoicePreviewTarget(detail.number)}
        .pdfAvailable=${this.pdfExport}
        .configCautions=${[
          ...this.sendCautions(),
          ...(this.emailDraft.messageCaution ? [this.emailDraft.messageCaution] : []),
        ]}
        phase=${this.sendPhase}
        .steps=${this.sendSteps}
        .failure=${this.sendFailure}
        .publicUrl=${this.sentUrl}
        .configWarnings=${this.sendWarnings}
        .blocked=${blocked}
        .message=${this.emailDraft.message}
        .messageLoading=${this.emailDraft.messageLoading}
        @nc-send-message=${this.handleMessage}
        @nc-send-confirm=${this.handleSend}
        @nc-send-close=${this.closeSend}
      >
        ${this.sendPhase === 'confirm'
          ? html`<wc-email-preview
              slot="email-preview"
              .emails=${this.emailDraft.preview?.emails ?? []}
              .linkPlaceholders=${this.emailDraft.preview?.linkPlaceholders ?? []}
              .loading=${this.emailDraft.previewLoading}
              .error=${this.emailDraft.previewError}
              .errorBlocksSend=${this.emailDraft.previewBlocksSend}
            ></wc-email-preview>`
          : nothing}
      </wc-send-dialog>
    `;
  }

  private renderEditor(mode: 'create' | 'edit') {
    const detail = this.detail;
    const heading =
      mode === 'create'
        ? this.nextNumber
          ? `New invoice #${this.nextNumber}`
          : 'New invoice'
        : `Edit invoice #${detail?.number ?? ''}`;

    return html`
      <a
        class="back"
        href=${mode === 'create'
          ? this.href({ new: null })
          : this.href({ edit: null })}
        >← Back</a
      >

      <header>
        <h1>${heading}</h1>
        <div class="actions">
          <wa-button
            data-cancel
            appearance="outlined"
            ?disabled=${this.busy}
            @click=${() => this.go(mode === 'create' ? { new: null } : { edit: null })}
          >
            Cancel
          </wa-button>
          <wa-button
            data-save
            variant="brand"
            ?disabled=${this.busy}
            @click=${mode === 'create' ? this.handleCreate : this.handleSaveEdit}
          >
            ${this.busy ? 'Saving…' : mode === 'create' ? 'Create draft' : 'Save changes'}
          </wa-button>
        </div>
      </header>

      ${this.formError
        ? html`<wc-notice-bar
            variant="danger"
            data-form-error
            message=${this.formError}
          ></wc-notice-bar>`
        : nothing}

      <wc-invoice-form
        mode=${mode}
        .value=${this.form}
        .errors=${this.formErrors}
        .clients=${this.clients.map(
          (client): InvoiceClientOption => ({
            id: client.id,
            name: client.name,
            email: client.email,
          }),
        )}
        ?disabled=${this.busy}
        @nc-invoice-form-change=${this.handleFormChange}
      ></wc-invoice-form>
    `;
  }
}

/** The host an already-published invoice lives on, for the send confirmation. */
function hostOf(url: string | null): string {
  if (!url) return '';
  try {
    return new URL(url).host;
  } catch {
    return '';
  }
}

export function renderInvoices(ctx: ScreenContext): TemplateResult {
  return html`
    <nigel-invoices-screen
      .client=${ctx.client}
      .params=${ctx.params}
      .navigate=${ctx.navigate}
    ></nigel-invoices-screen>
  `;
}

declare global {
  interface HTMLElementTagNameMap {
    'nigel-invoices-screen': NigelInvoicesScreen;
  }
}
