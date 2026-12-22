import { signal, type Signal } from '../mixins/signal-watcher.js';
import {
  isKnownApiErrorCode,
  UPLOAD_NOT_FOUND,
  type Account,
  type AccountPatch,
  type AgingReport,
  type ApiErrorCode,
  type ApiErrorEnvelope,
  type AppSettings,
  type BalanceReport,
  type BankSyncMapRequest,
  type BankSyncRunRequest,
  type BankSyncRunResult,
  type BankSyncState,
  type CashflowReport,
  type CategorizeResult,
  type CategoryRow,
  type ChangePasswordRequest,
  type ChangeOwnPasswordRequest,
  type LoggedOut,
  type LoginRequest,
  type LoginResponse,
  type MeResponse,
  type PasswordChanged,
  type Client,
  type ClientDetail,
  type ClientPatch,
  type Company,
  type EmailTemplate,
  type EmailTemplateDraft,
  type EmailTemplateTestResult,
  type ConfirmImportRequest,
  type CategoryPatch,
  type CountersignRequest,
  type CsvProfile,
  type DeclineRequest,
  type Deleted,
  type DocumentActionResult,
  type SigningRecordResult,
  type DocumentDetail,
  type DocumentKind,
  type DocumentListParams,
  type DocumentListRow,
  type DocumentPatch,
  type DocumentSendRequest,
  type DocumentEmailPreviewRequest,
  type EmailGreetingOption,
  type EmailPreview,
  type DocumentSendResult,
  type DocumentSyncResult,
  type ExpenseBreakdown,
  type ExportFormat,
  type ExportParams,
  type FlaggedTransaction,
  type FlaggedTxn,
  type ImportConfirmation,
  type ImporterFormat,
  type ImportListItem,
  type ImportPreview,
  type ImportRequest,
  type InvalidPasswordDetails,
  type InvoiceDetail,
  type InvoiceListParams,
  type InvoiceListRow,
  type InvoicePatch,
  type K1PrepReport,
  type ManualAcceptRequest,
  type ManualChangeRequestInput,
  type NewAccountRequest,
  type NewCategoryRequest,
  type NewClientRequest,
  type NewDocumentRequest,
  type NewInvoiceRequest,
  type NewRuleRequest,
  type NextInvoiceNumber,
  type PasswordStateResponse,
  type PayInvoiceRequest,
  type PingResponse,
  type PnlReport,
  type ReconcileRequest,
  type ReconcileResult,
  type ReconciliationRecord,
  type RegisterReport,
  type RegisterRow,
  type RemovePasswordRequest,
  type ReportEnvelope,
  type ReportSlug,
  type ReviewApplyRequest,
  type ReviewApplyResponse,
  type ReviewUndoRequest,
  type RulePatch,
  type RuleRow,
  type RuleTestRequest,
  type RuleTestResult,
  type SendResult,
  type SetPasswordRequest,
  type SetupRequest,
  type StagedUpload,
  type StatusResponse,
  type SyncResult,
  type TaxSummary,
  type TransactionPatch,
  type UndoneImport,
  type UnlockResponse,
  type UpdateAppSettingsRequest,
  type UploadResponse,
  type PayResult,
  type VoidResult,
  type VoidRecipients,
  type WithdrawRecipients,
  type CancelRequest,
  type ReminderSettings,
  type ReminderCadence,
  type CadencePreview,
  type ReminderFirstRun,
} from './types.js';

/**
 * Transport-level state, kept here because it belongs to the transport rather
 * than to any one screen.
 *
 * `appLocked` — a 423 was seen, so the database needs a password.
 * `appUnauthorized` — the session cookie is missing or stale. The SPA cannot
 * mint a token, so all it can do is tell the user to reopen the URL that
 * `nigel serve` printed.
 */
export const appLocked: Signal.State<boolean> = signal(false);
export const appUnauthorized: Signal.State<boolean> = signal(false);

/**
 * Shared mode, and no live session: a 401 whose `details.mode` is `shared`.
 * The SPA can do something about this one — show the sign-in screen — which
 * is why it is not `appUnauthorized`.
 */
export const appSignInRequired: Signal.State<boolean> = signal(false);

/** The signed-in user must replace a temporary password before anything else. */
export const appPasswordChangeRequired: Signal.State<boolean> = signal(false);

/** Status codes the server uses, for responses that carry no envelope. */
const STATUS_CODES: Record<number, ApiErrorCode> = {
  400: 'bad_request',
  401: 'unauthorized',
  403: 'forbidden',
  404: 'not_found',
  409: 'conflict',
  413: 'payload_too_large',
  423: 'locked',
  429: 'too_many_attempts',
  500: 'internal',
  501: 'feature_disabled',
  502: 'upstream_failed',
  503: 'busy',
};

/**
 * 401 codes that answer a form rather than report a missing session: a wrong
 * database password, wrong sign-in credentials, and a sign-in that needs its
 * two-step code.
 */
const NOT_A_DEAD_SESSION: ReadonlySet<ApiErrorCode> = new Set([
  'invalid_password',
  'invalid_credentials',
  'totp_required',
]);

/** A failed API call, normalized from the error envelope. */
export class ApiError extends Error {
  readonly code: ApiErrorCode;
  /** The code exactly as the server sent it, including ones we don't know. */
  readonly rawCode: string;
  /** 0 when the request never reached the server. */
  readonly status: number;
  readonly details?: unknown;

  constructor(init: {
    code: ApiErrorCode;
    rawCode: string;
    message: string;
    status: number;
    details?: unknown;
  }) {
    super(init.message);
    this.name = 'ApiError';
    this.code = init.code;
    this.rawCode = init.rawCode;
    this.status = init.status;
    this.details = init.details;
  }

  get isLocked(): boolean {
    return this.status === 423;
  }

  /**
   * A stale session — deliberately *not* true for a wrong unlock password,
   * which is also a 401 but is the unlock form's business, not a sign that the
   * session went away.
   */
  get isUnauthorized(): boolean {
    return this.status === 401 && !NOT_A_DEAD_SESSION.has(this.code) && !this.isSignInRequired;
  }

  /** Shared mode, with no live session: the sign-in screen is the answer. */
  get isSignInRequired(): boolean {
    if (this.status !== 401 || this.code !== 'unauthorized') return false;
    const details = this.details as { mode?: unknown } | undefined;
    return details?.mode === 'shared';
  }

  /** The server's role check refused this user, as opposed to an origin or other 403. */
  get isRoleForbidden(): boolean {
    if (this.status !== 403 || this.code !== 'forbidden') return false;
    return (this.details as { reason?: unknown } | undefined)?.reason === 'role';
  }

  get isPasswordChangeRequired(): boolean {
    return this.status === 403 && this.code === 'password_change_required';
  }

  /** How long a `429` or `503` asks the caller to wait, or null when it did not say. */
  get retryAfterMs(): number | null {
    if (this.status !== 429 && this.status !== 503) return null;
    const ms = (this.details as { retryAfterMs?: unknown } | undefined)?.retryAfterMs;
    return typeof ms === 'number' && ms >= 0 ? ms : null;
  }

  /**
   * An upload that has expired or was never there, as opposed to any other
   * 404. Worth distinguishing because it is the one 404 a client can fix by
   * itself: send the bytes again and carry on.
   */
  get isUploadExpired(): boolean {
    if (this.status !== 404) return false;
    const details = this.details as { reason?: unknown } | undefined;
    return details?.reason === UPLOAD_NOT_FOUND;
  }

  invalidPasswordDetails(): InvalidPasswordDetails | null {
    if (this.code !== 'invalid_password') return null;
    const d = this.details as Partial<InvalidPasswordDetails> | undefined;
    if (typeof d?.attemptsRemaining !== 'number' || typeof d?.retryAfterMs !== 'number') {
      return null;
    }
    return { attemptsRemaining: d.attemptsRemaining, retryAfterMs: d.retryAfterMs };
  }
}

/**
 * The whole surface the app is allowed to reach the server through.
 *
 * One method per endpoint, named after it. There is deliberately no generic
 * `request()` here: exposing one would let screens hand-roll URLs, and a Tauri
 * or remote-server implementation of this interface has no URLs to give them.
 * Routes that take more than one parameter take a single typed options object,
 * so adding parameters stays a non-breaking change.
 */
/** Date parameters a `monthAndYear` report accepts. `from` and `to` come as a pair. */
export interface ReportDateParams {
  year?: number;
  /** `YYYY-MM`. */
  month?: string;
  /** `YYYY-MM-DD`, only valid together with `to`. */
  from?: string;
  /** `YYYY-MM-DD`, only valid together with `from`. */
  to?: string;
}

/** Cash flow takes no `from`/`to` — it is grouped by month either way. */
export type CashflowParams = Pick<ReportDateParams, 'year' | 'month'>;

/** The register is the one report that also filters by account, by name. */
export interface RegisterParams extends ReportDateParams {
  account?: string;
}

/** Expenses is grouped by month, so it takes no date range. */
export type ExpenseParams = Pick<ReportDateParams, 'year' | 'month'>;

/** Tax and the K-1 worksheet are annual documents. */
export type YearParams = Pick<ReportDateParams, 'year'>;

/** Reconciliation history, optionally narrowed to one account by name. */
export interface ReconciliationParams {
  account?: string;
}

/**
 * A/R aging is as of today unless told otherwise.
 *
 * The one place aging takes a date: a committed figure-parity fixture cannot
 * survive a bucket boundary crossed overnight.
 */
export interface AgingParams {
  /** `YYYY-MM-DD`, zero padded — anything else is a 400. */
  asOf?: string;
}

/**
 * How a screen reaches an export: an address it can put in an anchor, or an
 * action it must run.
 *
 * The browser downloads better than the app can, so `href` is what every
 * client answers where a plain link works, and the component renders a real
 * anchor. A webview serving the app from a custom URI scheme cannot download
 * from a navigation at all, so a desktop client answers `action` instead and
 * carries the saving itself — `run` closes over whatever name the save needs.
 */
export type ExportTarget =
  | { kind: 'href'; href: string }
  | { kind: 'action'; run: () => Promise<void> };

/** The name the server chose for a download, or the caller's fallback. */
export function filenameFrom(disposition: string | null, fallback: string): string {
  const match = /filename\*?=(?:UTF-8'')?"?([^";]+)"?/i.exec(disposition ?? '');
  return match ? decodeURIComponent(match[1]) : fallback;
}

/**
 * Tauri's window-level drag-and-drop, reduced to the three moments a screen
 * has a use for. `enter` and `over` both mean "a file is over the window",
 * and one highlight is all a screen shows, so both arrive as `over`.
 */
export type DragDropEvent =
  | { type: 'over' }
  | { type: 'leave' }
  | { type: 'drop'; paths: string[] };

/**
 * The native window chrome this client sits inside, if any.
 *
 * `ready` tells the shell the SPA is ready to be seen, so the hidden native
 * window can show already painted. `background` keeps the window's own
 * color on the SPA's resolved palette, so a fast resize shows theme
 * background at the edges rather than the webview's default white; its
 * `source` says whether that palette is an explicit in-app choice, which
 * the window's appearance then follows, or the OS preference, which it
 * leaves the appearance to.
 */
export interface ShellChrome {
  ready(): void;
  background(mode: 'light' | 'dark', source: PaletteSource): void;
}

/** Whether the resolved palette is an in-app choice or the OS preference. */
export type PaletteSource = 'explicit' | 'system';

/**
 * Showing the books folder in the platform's file manager, where the client
 * can: `label` is that platform's name for it ("Reveal in Finder") and `run`
 * opens the folder the open books live in.
 */
export interface FolderReveal {
  label: string;
  run(): Promise<void>;
}

/**
 * Where a statement comes from in this client, in the shape of
 * `ExportTarget`: a discriminant plus whatever the running platform can
 * actually do.
 *
 * A browser has bytes and no path; a native shell has a path and no reason to
 * put the bytes through the webview. This is also the seam a desktop client
 * attached to a *remote* server will use to answer `browser` — a server on
 * another machine cannot see this disk, so path staging must not be offered
 * there.
 */
export type ImportSource =
  | { kind: 'browser' }
  | {
      kind: 'native';
      /** `null` is a cancelled dialog, which is not a failure. */
      pick(): Promise<StagedUpload | null>;
      stagePath(path: string): Promise<StagedUpload>;
      /** Returns its unsubscribe synchronously; a screen disconnects synchronously. */
      onDragDrop(handler: (event: DragDropEvent) => void): () => void;
    };

/**
 * The non-navigation ids the shell's menu emits, mirrored from the desktop
 * crate's `menu::COMMANDS` — its `tests/menu_bar.rs` fails the build when the
 * two drift, so the list stays single-line for that test to read.
 */
export const MENU_COMMAND_IDS = ['import', 'new-invoice', 'find', 'toggle-sidebar'] as const;

/**
 * A selection from the shell's menu bar, mapped to what it asks of the app.
 *
 * `screen` stays a plain string here: the api layer does not know the screen
 * registry, so the consumer validates the id before navigating and drops what
 * it does not recognize — the same forward-compatibility the shell gets by
 * emitting ids it may learn before the SPA does.
 */
export type MenuCommand =
  | { kind: 'navigate'; screen: string }
  | { kind: (typeof MENU_COMMAND_IDS)[number] };

/**
 * Whether this client comes with a menu bar, in the shape of `ImportSource`:
 * a discriminant plus what the platform can do. A browser has no menu bar to
 * offer, so it answers `none` and the app binds nothing.
 */
export type MenuSource =
  | { kind: 'none' }
  | {
      kind: 'native';
      /** Returns its unsubscribe synchronously; the app disconnects synchronously. */
      onCommand(handler: (command: MenuCommand) => void): () => void;
    };

export interface ApiClient {
  ping(): Promise<PingResponse>;
  getStatus(): Promise<StatusResponse>;
  unlock(password: string): Promise<UnlockResponse>;

  /** Create the books. Answers with the status of what it created. */
  setup(input: SetupRequest): Promise<StatusResponse>;

  /**
   * Sign in, in shared mode. A wrong email or password, a wrong code and
   * `totp_required` all come back as an `ApiError` the sign-in form reads;
   * none of them raises a transport signal.
   */
  login(input: Omit<LoginRequest, 'client'>): Promise<LoginResponse>;
  /** End this session. Answers the same in local mode, where there is none. */
  logout(): Promise<LoggedOut>;
  /** Who is signed in, and the mode; answers in both modes. */
  me(): Promise<MeResponse>;
  /** The signed-in user's own password; clears a must-change flag. */
  changeOwnPassword(input: ChangeOwnPasswordRequest): Promise<PasswordChanged>;

  getPnl(params?: ReportDateParams): Promise<ReportEnvelope<PnlReport>>;
  getBalance(): Promise<ReportEnvelope<BalanceReport>>;
  getCashflow(params?: CashflowParams): Promise<ReportEnvelope<CashflowReport>>;
  getFlagged(): Promise<ReportEnvelope<FlaggedTransaction[]>>;
  getRegister(params?: RegisterParams): Promise<ReportEnvelope<RegisterReport>>;
  getExpenses(params?: ExpenseParams): Promise<ReportEnvelope<ExpenseBreakdown>>;
  getTax(params?: YearParams): Promise<ReportEnvelope<TaxSummary>>;
  getK1(params?: YearParams): Promise<ReportEnvelope<K1PrepReport>>;

  /**
   * Where a report's export lives, for a plain download link.
   *
   * This returns a URL instead of bytes because the browser is better at
   * downloading a file than the app is: it streams, it names the file from
   * `Content-Disposition`, and it never holds a PDF in memory. But the address
   * is still built here rather than in a screen — a screen that spells its own
   * endpoint is a screen a Tauri or remote client cannot host, which is the
   * whole reason this interface exists.
   */
  exportUrl(report: ReportSlug, format: ExportFormat, params?: ExportParams): string;

  /**
   * The same export as `exportUrl`, in the form the running client can use.
   * Screens bind this rather than the URL, so a client that cannot download
   * from a link is a different answer here rather than a different screen.
   */
  exportTarget(
    report: ReportSlug,
    format: ExportFormat,
    params?: ExportParams,
  ): ExportTarget;

  getAccounts(): Promise<Account[]>;
  getCategories(): Promise<CategoryRow[]>;
  /** Active rules, priority descending — the order the categorizer applies them. */
  getRules(): Promise<RuleRow[]>;
  /** Partial update; answers with the row as it now stands. */
  patchTransaction(id: number, changes: TransactionPatch): Promise<RegisterRow>;
  /**
   * Re-run the rules over everything uncategorized — `nigel categorize`.
   *
   * The same pass an import ends with, over the whole ledger rather than one
   * file, which is why both counts it answers with are ledger-wide.
   */
  categorize(): Promise<CategorizeResult>;

  createAccount(input: NewAccountRequest): Promise<Account>;
  /** Name, class, or both — `PATCH /api/accounts/:id` takes a partial. */
  updateAccount(id: number, input: AccountPatch): Promise<Account>;
  /** Hard delete, and it takes the account's reconciliations with it. */
  deleteAccount(id: number): Promise<Deleted>;

  createCategory(input: NewCategoryRequest): Promise<CategoryRow>;
  updateCategory(id: number, input: CategoryPatch): Promise<CategoryRow>;
  /** Soft delete: the row stays on the transactions that already use it. */
  deleteCategory(id: number): Promise<Deleted>;

  createRule(input: NewRuleRequest): Promise<RuleRow>;
  updateRule(id: number, input: RulePatch): Promise<RuleRow>;
  /** Soft delete: the row survives for its hit count. */
  deleteRule(id: number): Promise<Deleted>;

  getReviewQueue(): Promise<FlaggedTxn[]>;
  /** One transaction to re-review, as a full register row. */
  getReviewTransaction(id: number): Promise<RegisterRow>;
  applyReview(id: number, input: ReviewApplyRequest): Promise<ReviewApplyResponse>;
  /** Takes a decision back; answers with the restored row. */
  undoReview(id: number, input: ReviewUndoRequest): Promise<RegisterRow>;
  /** A dry run against real descriptions; writes nothing. */
  testRule(input: RuleTestRequest): Promise<RuleTestResult>;

  /**
   * Park a statement on the server. Deliberately no progress callback: `fetch`
   * cannot report upload progress, and promising it here would commit every
   * future implementation to producing something it may not have. A client
   * that can measure it adds an options object without breaking this one.
   */
  uploadImport(file: File): Promise<UploadResponse>;
  /**
   * How this client obtains a statement. Screens branch on the discriminant
   * and never ask which shell they are in.
   */
  importSource(): ImportSource;
  /**
   * The window chrome to drive, or `null` where the browser owns the window.
   * Answered by the client rather than sniffed, for `importSource`'s reason.
   */
  shellChrome(): ShellChrome | null;
  /**
   * How to show the books folder in a file manager, or `null` where the page
   * cannot reach one — a browser tab. Answered by the client for
   * `importSource`'s reason.
   */
  dataDirReveal(): FolderReveal | null;
  /**
   * The menu bar this client runs under, if any. The root container binds it
   * once; screens never see it.
   */
  menuSource(): MenuSource;
  /** A dry run: reports what an import would do, having written nothing. */
  previewImport(input: ImportRequest): Promise<ImportPreview>;
  /** Snapshot, import, categorize — the sequence the TUI has always used. */
  confirmImport(input: ConfirmImportRequest): Promise<ImportConfirmation>;
  /** The built-in importers this build has; Gusto depends on a cargo feature. */
  getImportFormats(): Promise<ImporterFormat[]>;
  getCsvProfiles(): Promise<CsvProfile[]>;
  /** Import history, newest first — what the undo screen offers to roll back. */
  getImports(): Promise<ImportListItem[]>;
  /**
   * Roll one import back: its transactions and its record.
   *
   * By id rather than "the last one", which is all `nigel undo` can address
   * from a terminal. An import that is already gone is a 404, never a
   * successful undo of nothing.
   */
  deleteImport(id: number): Promise<UndoneImport>;

  /**
   * Compare a statement balance against the calculated one — and record the
   * attempt, including a mismatch. That record is the point: it is how the
   * history knows which months have been checked, so this is a POST.
   */
  reconcile(input: ReconcileRequest): Promise<ReconcileResult>;
  /** Recorded attempts, newest month first. An unknown account is a 404. */
  getReconciliations(options?: ReconciliationParams): Promise<ReconciliationRecord[]>;

  getAppSettings(): Promise<AppSettings>;
  updateAppSettings(input: UpdateAppSettingsRequest): Promise<AppSettings>;
  getCompany(): Promise<Company>;
  setCompany(input: Company): Promise<Company>;
  /** Every email a client receives, with its template. */
  getEmailTemplates(): Promise<EmailTemplate[]>;
  /** Save a template; a part equal to the default is not stored. */
  saveEmailTemplate(key: string, draft: EmailTemplateDraft): Promise<EmailTemplate>;
  /** Back to the built-in wording. */
  resetEmailTemplate(key: string): Promise<EmailTemplate>;
  /** The draft filled from a sample record. Writes nothing. */
  previewEmailTemplate(key: string, draft: EmailTemplateDraft): Promise<EmailPreview>;
  /** The sample, marked as a test, emailed to the signed-in operator alone. */
  sendEmailTemplateTest(key: string, draft: EmailTemplateDraft): Promise<EmailTemplateTestResult>;
  /** The books' reminder switch and cadence, with a sample invoice due on `due`. */
  getReminderSettings(due?: string): Promise<ReminderSettings>;
  setReminderCadence(cadence: ReminderCadence): Promise<ReminderSettings>;
  /** A cadence being edited, in words and as dates; stores nothing. */
  previewReminderCadence(cadence: ReminderCadence, due?: string): Promise<CadencePreview>;
  /** What the next run would send with reminders on; sends nothing. */
  getReminderFirstRun(): Promise<ReminderFirstRun>;
  setRemindersEnabled(enabled: boolean): Promise<ReminderSettings>;
  /** Answers with the status of the database it switched to. */
  setDataDir(path: string): Promise<StatusResponse>;
  setPassword(input: SetPasswordRequest): Promise<PasswordStateResponse>;
  changePassword(input: ChangePasswordRequest): Promise<PasswordStateResponse>;
  removePassword(input: RemovePasswordRequest): Promise<PasswordStateResponse>;

  /** Whether a SimpleFIN bridge is connected, and its accounts. No network call. */
  getBankSync(): Promise<BankSyncState>;
  /** Claim a setup token and read the bridge's accounts. */
  setupBankSync(token: string): Promise<BankSyncState>;
  /** Ask the bridge for its accounts again, keeping every link. */
  refreshBankAccounts(): Promise<BankSyncState>;
  mapBankAccount(input: BankSyncMapRequest): Promise<BankSyncState>;
  /** Preview (`dryRun`) or run a sync. */
  runBankSync(input?: BankSyncRunRequest): Promise<BankSyncRunResult>;

  /** Invoicing clients, by name. Archived ones are excluded unless asked for. */
  getClients(includeArchived?: boolean): Promise<Client[]>;
  /** One client with its invoice history and open balance — `nigel client show`. */
  getClient(id: number): Promise<ClientDetail>;
  createClient(input: NewClientRequest): Promise<Client>;
  /** Partial: an omitted field is left alone, an explicit `null` clears it. */
  updateClient(id: number, input: ClientPatch): Promise<Client>;
  /** Refused while the client still has invoices, of any status. */
  deleteClient(id: number): Promise<Deleted>;
  /** Hide a client from the working list. Touches no invoice. */
  archiveClient(id: number): Promise<Client>;
  unarchiveClient(id: number): Promise<Client>;

  /** Every invoice, number descending. Filters are omitted when absent. */
  getInvoices(params?: InvoiceListParams): Promise<InvoiceListRow[]>;
  /** By invoice **number**, which is what the user reads off the page. */
  getInvoice(number: number): Promise<InvoiceDetail>;
  getAging(params?: AgingParams): Promise<AgingReport>;
  /** What the next draft will be numbered. Reads the counter, reserves nothing. */
  getNextInvoiceNumber(): Promise<NextInvoiceNumber>;

  createInvoice(input: NewInvoiceRequest): Promise<InvoiceDetail>;
  /** Draft-only, and `items` replaces the whole list when it is present. */
  updateInvoice(number: number, input: InvoicePatch): Promise<InvoiceDetail>;
  /**
   * Copy an invoice into a fresh draft — same client, items, notes, terms and
   * issue-to-due term, a new number, nothing published or paid.
   *
   * Any state duplicates: this reads the invoice's shape, not its status.
   */
  duplicateInvoice(number: number): Promise<InvoiceDetail>;
  /**
   * Cancel an invoice, and take down what it published.
   *
   * The answer is the refreshed detail plus anything the teardown could not
   * reach — a Stripe link still live, a page still up. Those are a normal 200:
   * the invoice is void either way, and failing the request would say otherwise.
   */
  /** Void, emailing whoever it was sent to unless `input.email` is `false`. */
  voidInvoice(number: number, input?: CancelRequest): Promise<VoidResult>;
  /** Who a void would email, for the confirmation to name. */
  voidRecipients(number: number): Promise<VoidRecipients>;
  /**
   * Remove a draft entered by mistake, with its line items.
   *
   * Refused with a 409 once the invoice has been sent, paid or voided — that is
   * what `voidInvoice` is for. The invoice number is not reused.
   */
  deleteInvoice(number: number): Promise<Deleted>;
  payInvoice(number: number, input: PayInvoiceRequest): Promise<PayResult>;
  /**
   * Take one invoice out of the payment-reminder cadence, or put it back.
   *
   * Settles on `enabled` rather than toggling. The installation's own switch
   * is not reachable from here; `reminders.globalEnabled` on the answer says
   * where it stands.
   */
  setInvoiceReminders(number: number, enabled: boolean): Promise<InvoiceDetail>;
  /**
   * Create the Stripe link, publish, email, and record — in one blocking
   * request.
   *
   * Takes no `confirm` argument: the flag is the wire contract rather than
   * something a caller varies, and reaching this method already means the
   * confirmation dialog resolved.
   */
  sendInvoice(number: number, options?: EmailGreetingOption): Promise<SendResult>;
  /**
   * The email a send would deliver, with `options.greeting` in place of the
   * saved default. Publishes, charges and emails nothing.
   */
  invoiceEmailPreview(number: number, options?: EmailGreetingOption): Promise<EmailPreview>;
  /** Pull Stripe payments. Per-invoice failures come back as data. */
  syncInvoices(): Promise<SyncResult>;

  /**
   * Where an invoice's rendered page lives, for an `<iframe>` or a download.
   *
   * An address rather than bytes, for `exportUrl`'s reason: the browser frames
   * and downloads better than the app can, but the address is still the api
   * seam's to spell.
   */
  invoicePreviewUrl(number: number, format: 'html' | 'pdf'): string;

  /** The invoice's PDF, in the form the running client can use. */
  invoicePreviewTarget(number: number): ExportTarget;

  /**
   * The rendered invoice page as HTML, for framing before a send.
   *
   * Bytes rather than an address, unlike `invoicePreviewUrl`: an iframe cannot
   * report a failure, and a broken custom template makes that route answer an
   * error envelope — which the frame would render as JSON in a box, inside the
   * very dialog whose job is to catch exactly that before the send.
   */
  invoicePreviewHtml(number: number): Promise<string>;

  /** Every document, newest change first. Filters are omitted when absent. */
  getDocuments(params?: DocumentListParams): Promise<DocumentListRow[]>;
  getDocument(id: number): Promise<DocumentDetail>;
  /** The active kinds, in their configured order; every kind with `includeInactive`. */
  getDocumentKinds(includeInactive?: boolean): Promise<DocumentKind[]>;
  /** Offer a deactivated kind for new documents again. Refused for an active kind. */
  reactivateDocumentKind(id: number): Promise<DocumentKind>;
  /** File a PDF for a client as a new draft. Sent as multipart. */
  createDocument(input: NewDocumentRequest): Promise<DocumentDetail>;
  /** Retitle or rekind a draft. */
  updateDocument(id: number, input: DocumentPatch): Promise<DocumentDetail>;
  /**
   * Freeze, publish, email and record — in one blocking request. Takes no
   * `confirm` argument: reaching this method means the confirmation resolved.
   */
  sendDocument(id: number, input: DocumentSendRequest): Promise<DocumentSendResult>;
  /** The emails a send to these recipients would deliver. Publishes and emails nothing. */
  documentEmailPreview(id: number, input: DocumentEmailPreviewRequest): Promise<EmailPreview>;
  /** Swap the PDF of a draft's latest, unsent version. Sent as multipart. */
  replaceDocumentPdf(id: number, file: File): Promise<DocumentDetail>;
  /** Add a new draft version from a PDF. Sent as multipart. */
  reviseDocument(id: number, file: File): Promise<DocumentActionResult>;
  acceptDocument(id: number, input: ManualAcceptRequest): Promise<DocumentActionResult>;
  requestDocumentChanges(
    id: number,
    input: ManualChangeRequestInput,
  ): Promise<DocumentActionResult>;
  declineDocument(id: number, input: DeclineRequest): Promise<DocumentActionResult>;
  countersignDocument(id: number, input: CountersignRequest): Promise<DocumentActionResult>;
  /** Withdraw, emailing everyone on the latest sent version unless `input.email` is `false`. */
  withdrawDocument(id: number, input?: CancelRequest): Promise<DocumentActionResult>;
  /** Who a withdrawal would email, for the confirmation to name. */
  withdrawRecipients(id: number): Promise<WithdrawRecipients>;
  /** Regenerate an executed document's signing record and republish it and its pages. Emails nobody. */
  republishSigningRecord(id: number): Promise<SigningRecordResult>;
  /** Fetch and record the responses signers left online. */
  syncDocuments(): Promise<DocumentSyncResult>;

  /** Where a document's signer page or latest PDF lives, for an `<iframe>` or a download. */
  documentPreviewUrl(id: number, format: 'html' | 'pdf'): string;
  /** The latest version's PDF, in the form the running client can use. */
  documentPreviewTarget(id: number): ExportTarget;
  /** An executed document's signing record PDF, in the form the running client can use. */
  documentSigningRecordTarget(id: number): ExportTarget;
  /** An executed document's executed copy, the signed PDF with its signing record appended. */
  documentExecutedCopyTarget(id: number): ExportTarget;
  /** The signer's page as HTML: an iframe cannot report a failed load, bytes can. */
  documentPreviewHtml(id: number): Promise<string>;
}

export interface FetchApiClientOptions {
  baseUrl?: string;
  fetchImpl?: typeof fetch;
}

/**
 * A query string for the parameters that are actually set, or `''`.
 *
 * Omitted rather than sent empty: the server rejects a parameter a route does
 * not support instead of ignoring it, so a stray `month=` would be a 400.
 *
 * Generic over the parameter object so each route can keep a named interface
 * with only its own fields, rather than widening to an index signature that
 * would accept any key at all.
 */
function query<T extends object>(params: T): string {
  const search = new URLSearchParams();
  for (const [key, value] of Object.entries(params)) {
    if (value !== undefined) search.set(key, String(value));
  }
  const rendered = search.toString();
  return rendered ? `?${rendered}` : '';
}

/**
 * The `greeting` key, or nothing. Absent and `""` mean different things on the
 * wire — the saved default versus no greeting — so only `undefined` is dropped.
 */
function greetingField({ greeting }: EmailGreetingOption): EmailGreetingOption {
  return greeting === undefined ? {} : { greeting };
}

function isEnvelope(body: unknown): body is ApiErrorEnvelope {
  if (typeof body !== 'object' || body === null) return false;
  const error = (body as { error?: unknown }).error;
  return (
    typeof error === 'object' &&
    error !== null &&
    typeof (error as { code?: unknown }).code === 'string' &&
    typeof (error as { message?: unknown }).message === 'string'
  );
}

/** Talks to `nigel serve` over HTTP. */
export class FetchApiClient implements ApiClient {
  private readonly baseUrl: string;
  private readonly fetchImpl: typeof fetch;

  constructor(options: FetchApiClientOptions = {}) {
    this.baseUrl = options.baseUrl ?? '/api';
    this.fetchImpl = options.fetchImpl ?? globalThis.fetch.bind(globalThis);
  }

  ping(): Promise<PingResponse> {
    return this.request<PingResponse>('GET', '/ping');
  }

  async getStatus(): Promise<StatusResponse> {
    const status = await this.request<StatusResponse>('GET', '/status');
    // status is the authority on lockedness; everywhere else the signal is
    // only ever raised by a 423.
    appLocked.set(status.locked);
    return status;
  }

  unlock(password: string): Promise<UnlockResponse> {
    return this.request<UnlockResponse>('POST', '/unlock', { password });
  }

  async login(input: Omit<LoginRequest, 'client'>): Promise<LoginResponse> {
    const body: LoginRequest = { ...input, client: 'browser' };
    return this.request<LoginResponse>('POST', '/auth/login', body);
  }

  logout(): Promise<LoggedOut> {
    return this.request<LoggedOut>('POST', '/auth/logout');
  }

  me(): Promise<MeResponse> {
    return this.request<MeResponse>('GET', '/auth/me');
  }

  async changeOwnPassword(input: ChangeOwnPasswordRequest): Promise<PasswordChanged> {
    const answer = await this.request<PasswordChanged>('POST', '/account/password', input);
    appPasswordChangeRequired.set(false);
    return answer;
  }

  async setup(input: SetupRequest): Promise<StatusResponse> {
    const status = await this.request<StatusResponse>('POST', '/setup', input);
    // A password in the plan encrypts the database; this answer is the
    // authority on the resulting lock state the same way getStatus is.
    appLocked.set(status.locked);
    return status;
  }

  getAppSettings(): Promise<AppSettings> {
    return this.request<AppSettings>('GET', '/settings/app');
  }

  updateAppSettings(input: UpdateAppSettingsRequest): Promise<AppSettings> {
    return this.request<AppSettings>('PUT', '/settings/app', input);
  }

  getCompany(): Promise<Company> {
    return this.request<Company>('GET', '/settings/company');
  }

  setCompany(input: Company): Promise<Company> {
    return this.request<Company>('PUT', '/settings/company', input);
  }

  async getEmailTemplates(): Promise<EmailTemplate[]> {
    const list = await this.request<{ emails: EmailTemplate[] }>('GET', '/settings/emails');
    return list.emails;
  }

  saveEmailTemplate(key: string, draft: EmailTemplateDraft): Promise<EmailTemplate> {
    return this.request<EmailTemplate>('PUT', `/settings/emails/${encodeURIComponent(key)}`, draft);
  }

  resetEmailTemplate(key: string): Promise<EmailTemplate> {
    return this.request<EmailTemplate>('DELETE', `/settings/emails/${encodeURIComponent(key)}`);
  }

  previewEmailTemplate(key: string, draft: EmailTemplateDraft): Promise<EmailPreview> {
    return this.request<EmailPreview>(
      'POST',
      `/settings/emails/${encodeURIComponent(key)}/preview`,
      draft,
    );
  }

  sendEmailTemplateTest(key: string, draft: EmailTemplateDraft): Promise<EmailTemplateTestResult> {
    return this.request<EmailTemplateTestResult>(
      'POST',
      `/settings/emails/${encodeURIComponent(key)}/test`,
      draft,
    );
  }

  getReminderSettings(due?: string): Promise<ReminderSettings> {
    const query = due ? `?due=${encodeURIComponent(due)}` : '';
    return this.request<ReminderSettings>('GET', `/settings/reminders${query}`);
  }

  setReminderCadence(cadence: ReminderCadence): Promise<ReminderSettings> {
    return this.request<ReminderSettings>('PUT', '/settings/reminders/cadence', cadence);
  }

  previewReminderCadence(cadence: ReminderCadence, due?: string): Promise<CadencePreview> {
    return this.request<CadencePreview>('POST', '/settings/reminders/preview', {
      cadence,
      ...(due ? { due } : {}),
    });
  }

  getReminderFirstRun(): Promise<ReminderFirstRun> {
    return this.request<ReminderFirstRun>('GET', '/settings/reminders/first-run');
  }

  setRemindersEnabled(enabled: boolean): Promise<ReminderSettings> {
    return this.request<ReminderSettings>('PUT', '/settings/reminders/enabled', { enabled });
  }

  async setDataDir(path: string): Promise<StatusResponse> {
    const status = await this.request<StatusResponse>('POST', '/settings/data-dir', {
      path,
    });
    // The switch can land on an encrypted database, so this answer moves the
    // lock signal the same way getStatus does.
    appLocked.set(status.locked);
    return status;
  }

  getPnl(params: ReportDateParams = {}): Promise<ReportEnvelope<PnlReport>> {
    return this.request<ReportEnvelope<PnlReport>>(
      'GET',
      `/reports/pnl${query(params)}`,
    );
  }

  getBalance(): Promise<ReportEnvelope<BalanceReport>> {
    return this.request<ReportEnvelope<BalanceReport>>('GET', '/reports/balance');
  }

  getCashflow(
    params: CashflowParams = {},
  ): Promise<ReportEnvelope<CashflowReport>> {
    return this.request<ReportEnvelope<CashflowReport>>(
      'GET',
      `/reports/cashflow${query(params)}`,
    );
  }

  getFlagged(): Promise<ReportEnvelope<FlaggedTransaction[]>> {
    return this.request<ReportEnvelope<FlaggedTransaction[]>>(
      'GET',
      '/reports/flagged',
    );
  }

  getRegister(params: RegisterParams = {}): Promise<ReportEnvelope<RegisterReport>> {
    return this.request<ReportEnvelope<RegisterReport>>(
      'GET',
      `/reports/register${query(params)}`,
    );
  }

  getExpenses(params: ExpenseParams = {}): Promise<ReportEnvelope<ExpenseBreakdown>> {
    return this.request<ReportEnvelope<ExpenseBreakdown>>(
      'GET',
      `/reports/expenses${query(params)}`,
    );
  }

  getTax(params: YearParams = {}): Promise<ReportEnvelope<TaxSummary>> {
    return this.request<ReportEnvelope<TaxSummary>>(
      'GET',
      `/reports/tax${query(params)}`,
    );
  }

  getK1(params: YearParams = {}): Promise<ReportEnvelope<K1PrepReport>> {
    return this.request<ReportEnvelope<K1PrepReport>>(
      'GET',
      `/reports/k1${query(params)}`,
    );
  }

  exportUrl(
    report: ReportSlug,
    format: ExportFormat,
    params: ExportParams = {},
  ): string {
    return `${this.baseUrl}/exports/${report}${query({ format, ...params })}`;
  }

  exportTarget(
    report: ReportSlug,
    format: ExportFormat,
    params: ExportParams = {},
  ): ExportTarget {
    return { kind: 'href', href: this.exportUrl(report, format, params) };
  }

  getAccounts(): Promise<Account[]> {
    return this.request<Account[]>('GET', '/accounts');
  }

  getCategories(): Promise<CategoryRow[]> {
    return this.request<CategoryRow[]>('GET', '/categories');
  }

  getRules(): Promise<RuleRow[]> {
    return this.request<RuleRow[]>('GET', '/rules');
  }

  patchTransaction(id: number, changes: TransactionPatch): Promise<RegisterRow> {
    return this.request<RegisterRow>('PATCH', `/transactions/${id}`, changes);
  }

  categorize(): Promise<CategorizeResult> {
    return this.request<CategorizeResult>('POST', '/categorize');
  }

  createAccount(input: NewAccountRequest): Promise<Account> {
    return this.request<Account>('POST', '/accounts', input);
  }

  updateAccount(id: number, input: AccountPatch): Promise<Account> {
    return this.request<Account>('PATCH', `/accounts/${id}`, input);
  }

  deleteAccount(id: number): Promise<Deleted> {
    return this.request<Deleted>('DELETE', `/accounts/${id}`);
  }

  createCategory(input: NewCategoryRequest): Promise<CategoryRow> {
    return this.request<CategoryRow>('POST', '/categories', input);
  }

  updateCategory(id: number, input: CategoryPatch): Promise<CategoryRow> {
    return this.request<CategoryRow>('PATCH', `/categories/${id}`, input);
  }

  deleteCategory(id: number): Promise<Deleted> {
    return this.request<Deleted>('DELETE', `/categories/${id}`);
  }

  createRule(input: NewRuleRequest): Promise<RuleRow> {
    return this.request<RuleRow>('POST', '/rules', input);
  }

  updateRule(id: number, input: RulePatch): Promise<RuleRow> {
    return this.request<RuleRow>('PATCH', `/rules/${id}`, input);
  }

  deleteRule(id: number): Promise<Deleted> {
    return this.request<Deleted>('DELETE', `/rules/${id}`);
  }

  getReviewQueue(): Promise<FlaggedTxn[]> {
    return this.request<FlaggedTxn[]>('GET', '/review/queue');
  }

  getReviewTransaction(id: number): Promise<RegisterRow> {
    return this.request<RegisterRow>('GET', `/review/${id}`);
  }

  applyReview(id: number, input: ReviewApplyRequest): Promise<ReviewApplyResponse> {
    return this.request<ReviewApplyResponse>('POST', `/review/${id}/apply`, input);
  }

  undoReview(id: number, input: ReviewUndoRequest): Promise<RegisterRow> {
    return this.request<RegisterRow>('POST', `/review/${id}/undo`, input);
  }

  testRule(input: RuleTestRequest): Promise<RuleTestResult> {
    return this.request<RuleTestResult>('POST', '/rules/test', input);
  }

  uploadImport(file: File): Promise<UploadResponse> {
    const form = new FormData();
    form.append('file', file, file.name);
    return this.request<UploadResponse>('POST', '/imports/upload', form);
  }

  importSource(): ImportSource {
    return { kind: 'browser' };
  }

  shellChrome(): ShellChrome | null {
    return null;
  }

  dataDirReveal(): FolderReveal | null {
    return null;
  }

  menuSource(): MenuSource {
    return { kind: 'none' };
  }

  previewImport(input: ImportRequest): Promise<ImportPreview> {
    return this.request<ImportPreview>('POST', '/imports/preview', input);
  }

  confirmImport(input: ConfirmImportRequest): Promise<ImportConfirmation> {
    return this.request<ImportConfirmation>('POST', '/imports/confirm', input);
  }

  getImportFormats(): Promise<ImporterFormat[]> {
    return this.request<ImporterFormat[]>('GET', '/imports/formats');
  }

  getCsvProfiles(): Promise<CsvProfile[]> {
    return this.request<CsvProfile[]>('GET', '/csv-profiles');
  }

  getImports(): Promise<ImportListItem[]> {
    return this.request<ImportListItem[]>('GET', '/imports');
  }

  deleteImport(id: number): Promise<UndoneImport> {
    return this.request<UndoneImport>('DELETE', `/imports/${id}`);
  }

  reconcile(input: ReconcileRequest): Promise<ReconcileResult> {
    return this.request<ReconcileResult>('POST', '/reconcile', input);
  }

  getReconciliations(
    options: ReconciliationParams = {},
  ): Promise<ReconciliationRecord[]> {
    return this.request<ReconciliationRecord[]>(
      'GET',
      `/reconciliations${query(options)}`,
    );
  }

  setPassword(input: SetPasswordRequest): Promise<PasswordStateResponse> {
    return this.request<PasswordStateResponse>('POST', '/settings/password/set', input);
  }

  changePassword(input: ChangePasswordRequest): Promise<PasswordStateResponse> {
    return this.request<PasswordStateResponse>(
      'POST',
      '/settings/password/change',
      input,
    );
  }

  removePassword(input: RemovePasswordRequest): Promise<PasswordStateResponse> {
    return this.request<PasswordStateResponse>(
      'POST',
      '/settings/password/remove',
      input,
    );
  }

  getBankSync(): Promise<BankSyncState> {
    return this.request<BankSyncState>('GET', '/sync');
  }

  setupBankSync(token: string): Promise<BankSyncState> {
    return this.request<BankSyncState>('POST', '/sync/setup', { token });
  }

  refreshBankAccounts(): Promise<BankSyncState> {
    return this.request<BankSyncState>('POST', '/sync/accounts/refresh', {});
  }

  mapBankAccount(input: BankSyncMapRequest): Promise<BankSyncState> {
    return this.request<BankSyncState>('PUT', '/sync/accounts/map', input);
  }

  runBankSync(input: BankSyncRunRequest = {}): Promise<BankSyncRunResult> {
    return this.request<BankSyncRunResult>('POST', '/sync/run', input);
  }

  getClients(includeArchived = false): Promise<Client[]> {
    const params = includeArchived ? { includeArchived: true } : {};
    return this.request<Client[]>('GET', `/clients${query(params)}`);
  }

  getClient(id: number): Promise<ClientDetail> {
    return this.request<ClientDetail>('GET', `/clients/${id}`);
  }

  createClient(input: NewClientRequest): Promise<Client> {
    return this.request<Client>('POST', '/clients', input);
  }

  updateClient(id: number, input: ClientPatch): Promise<Client> {
    return this.request<Client>('PATCH', `/clients/${id}`, input);
  }

  deleteClient(id: number): Promise<Deleted> {
    return this.request<Deleted>('DELETE', `/clients/${id}`);
  }

  archiveClient(id: number): Promise<Client> {
    return this.request<Client>('POST', `/clients/${id}/archive`);
  }

  unarchiveClient(id: number): Promise<Client> {
    return this.request<Client>('POST', `/clients/${id}/unarchive`);
  }

  getInvoices(params: InvoiceListParams = {}): Promise<InvoiceListRow[]> {
    return this.request<InvoiceListRow[]>('GET', `/invoices${query(params)}`);
  }

  getInvoice(number: number): Promise<InvoiceDetail> {
    return this.request<InvoiceDetail>('GET', `/invoices/${number}`);
  }

  getAging(params: AgingParams = {}): Promise<AgingReport> {
    return this.request<AgingReport>('GET', `/invoices/aging${query(params)}`);
  }

  getNextInvoiceNumber(): Promise<NextInvoiceNumber> {
    return this.request<NextInvoiceNumber>('GET', '/invoices/next-number');
  }

  createInvoice(input: NewInvoiceRequest): Promise<InvoiceDetail> {
    return this.request<InvoiceDetail>('POST', '/invoices', input);
  }

  updateInvoice(number: number, input: InvoicePatch): Promise<InvoiceDetail> {
    return this.request<InvoiceDetail>('PATCH', `/invoices/${number}`, input);
  }

  duplicateInvoice(number: number): Promise<InvoiceDetail> {
    return this.request<InvoiceDetail>('POST', `/invoices/${number}/duplicate`, {});
  }

  voidInvoice(number: number, input: CancelRequest = {}): Promise<VoidResult> {
    return this.request<VoidResult>('POST', `/invoices/${number}/void`, input);
  }

  voidRecipients(number: number): Promise<VoidRecipients> {
    return this.request<VoidRecipients>('GET', `/invoices/${number}/void-recipients`);
  }

  deleteInvoice(number: number): Promise<Deleted> {
    return this.request<Deleted>('DELETE', `/invoices/${number}`);
  }

  payInvoice(number: number, input: PayInvoiceRequest): Promise<PayResult> {
    return this.request<InvoiceDetail>('POST', `/invoices/${number}/pay`, input);
  }

  setInvoiceReminders(number: number, enabled: boolean): Promise<InvoiceDetail> {
    return this.request<InvoiceDetail>('PUT', `/invoices/${number}/reminders`, { enabled });
  }

  sendInvoice(number: number, options: EmailGreetingOption = {}): Promise<SendResult> {
    return this.request<SendResult>('POST', `/invoices/${number}/send`, {
      confirm: true,
      ...greetingField(options),
    });
  }

  invoiceEmailPreview(number: number, options: EmailGreetingOption = {}): Promise<EmailPreview> {
    return this.request<EmailPreview>(
      'POST',
      `/invoices/${number}/email-preview`,
      greetingField(options),
    );
  }

  syncInvoices(): Promise<SyncResult> {
    return this.request<SyncResult>('POST', '/invoices/sync', {});
  }

  invoicePreviewUrl(number: number, format: 'html' | 'pdf'): string {
    const suffix = format === 'pdf' ? 'preview.pdf' : 'preview';
    return `${this.baseUrl}/invoices/${number}/${suffix}`;
  }

  invoicePreviewTarget(number: number): ExportTarget {
    return { kind: 'href', href: this.invoicePreviewUrl(number, 'pdf') };
  }

  invoicePreviewHtml(number: number): Promise<string> {
    // The same address `invoicePreviewUrl` spells, so there is one literal.
    return this.fetchText(this.invoicePreviewUrl(number, 'html'));
  }

  getDocuments(params: DocumentListParams = {}): Promise<DocumentListRow[]> {
    return this.request<DocumentListRow[]>('GET', `/documents${query(params)}`);
  }

  getDocument(id: number): Promise<DocumentDetail> {
    return this.request<DocumentDetail>('GET', `/documents/${id}`);
  }

  getDocumentKinds(includeInactive = false): Promise<DocumentKind[]> {
    const params = includeInactive ? { includeInactive: true } : {};
    return this.request<DocumentKind[]>('GET', `/document-kinds${query(params)}`);
  }

  reactivateDocumentKind(id: number): Promise<DocumentKind> {
    return this.request<DocumentKind>('POST', `/document-kinds/${id}/reactivate`);
  }

  createDocument(input: NewDocumentRequest): Promise<DocumentDetail> {
    const form = new FormData();
    form.append('clientId', String(input.clientId));
    form.append('kind', input.kind);
    form.append('title', input.title);
    form.append('file', input.file);
    return this.request<DocumentDetail>('POST', '/documents', form);
  }

  updateDocument(id: number, input: DocumentPatch): Promise<DocumentDetail> {
    return this.request<DocumentDetail>('PATCH', `/documents/${id}`, input);
  }

  sendDocument(id: number, input: DocumentSendRequest): Promise<DocumentSendResult> {
    const { greeting, ...recipients } = input;
    return this.request<DocumentSendResult>('POST', `/documents/${id}/send`, {
      confirm: true,
      ...recipients,
      ...greetingField({ greeting }),
    });
  }

  documentEmailPreview(id: number, input: DocumentEmailPreviewRequest): Promise<EmailPreview> {
    const { greeting, ...recipients } = input;
    return this.request<EmailPreview>('POST', `/documents/${id}/email-preview`, {
      ...recipients,
      ...greetingField({ greeting }),
    });
  }

  replaceDocumentPdf(id: number, file: File): Promise<DocumentDetail> {
    const form = new FormData();
    form.append('file', file);
    return this.request<DocumentDetail>('POST', `/documents/${id}/replace`, form);
  }

  reviseDocument(id: number, file: File): Promise<DocumentActionResult> {
    const form = new FormData();
    form.append('file', file);
    return this.request<DocumentActionResult>('POST', `/documents/${id}/revise`, form);
  }

  acceptDocument(id: number, input: ManualAcceptRequest): Promise<DocumentActionResult> {
    return this.request<DocumentActionResult>('POST', `/documents/${id}/accept`, input);
  }

  requestDocumentChanges(
    id: number,
    input: ManualChangeRequestInput,
  ): Promise<DocumentActionResult> {
    return this.request<DocumentActionResult>(
      'POST',
      `/documents/${id}/request-changes`,
      input,
    );
  }

  declineDocument(id: number, input: DeclineRequest): Promise<DocumentActionResult> {
    return this.request<DocumentActionResult>('POST', `/documents/${id}/decline`, input);
  }

  countersignDocument(id: number, input: CountersignRequest): Promise<DocumentActionResult> {
    return this.request<DocumentActionResult>('POST', `/documents/${id}/countersign`, input);
  }

  withdrawDocument(id: number, input: CancelRequest = {}): Promise<DocumentActionResult> {
    return this.request<DocumentActionResult>('POST', `/documents/${id}/withdraw`, input);
  }

  withdrawRecipients(id: number): Promise<WithdrawRecipients> {
    return this.request<WithdrawRecipients>('GET', `/documents/${id}/withdraw-recipients`);
  }

  republishSigningRecord(id: number): Promise<SigningRecordResult> {
    return this.request<SigningRecordResult>('POST', `/documents/${id}/signing-record`, {});
  }

  syncDocuments(): Promise<DocumentSyncResult> {
    return this.request<DocumentSyncResult>('POST', '/documents/sync', {});
  }

  documentPreviewUrl(id: number, format: 'html' | 'pdf'): string {
    const suffix = format === 'pdf' ? 'preview.pdf' : 'preview';
    return `${this.baseUrl}/documents/${id}/${suffix}`;
  }

  documentPreviewTarget(id: number): ExportTarget {
    return { kind: 'href', href: this.documentPreviewUrl(id, 'pdf') };
  }

  protected documentSigningRecordUrl(id: number): string {
    return `${this.baseUrl}/documents/${id}/signing-record.pdf`;
  }

  documentSigningRecordTarget(id: number): ExportTarget {
    return { kind: 'href', href: this.documentSigningRecordUrl(id) };
  }

  protected documentExecutedCopyUrl(id: number): string {
    return `${this.baseUrl}/documents/${id}/executed.pdf`;
  }

  /**
   * The server can refuse an executed copy it cannot build, and a plain link
   * would save that refusal as the PDF, so the browser fetches the bytes first
   * and raises the server's envelope when it fails.
   */
  documentExecutedCopyTarget(id: number): ExportTarget {
    const url = this.documentExecutedCopyUrl(id);
    return { kind: 'action', run: () => this.download(url, `document-${id}-executed.pdf`) };
  }

  documentPreviewHtml(id: number): Promise<string> {
    return this.fetchText(this.documentPreviewUrl(id, 'html'));
  }

  /** A rendered page as text, raising the server's envelope when it fails. */
  private async fetchText(url: string): Promise<string> {
    return (await this.fetchOk(url)).text();
  }

  /** Saves a file through a blob link once the server has answered with it. */
  private async download(url: string, fallbackName: string): Promise<void> {
    const response = await this.fetchOk(url);
    const name = filenameFrom(response.headers.get('content-disposition'), fallbackName);
    const href = URL.createObjectURL(await response.blob());
    const anchor = document.createElement('a');
    anchor.href = href;
    anchor.download = name;
    anchor.hidden = true;
    document.body.append(anchor);
    anchor.click();
    anchor.remove();
    setTimeout(() => URL.revokeObjectURL(href), 0);
  }

  /** A GET that raises the server's envelope when it fails. */
  private async fetchOk(url: string): Promise<Response> {
    let response: Response;
    try {
      response = await this.fetchImpl(url, { credentials: 'same-origin' });
    } catch {
      throw new ApiError({
        code: 'unknown',
        rawCode: 'network_error',
        message: 'Could not reach the nigel server.',
        status: 0,
      });
    }
    if (!response.ok) throw this.toApiError(await this.errorFrom(response));
    appUnauthorized.set(false);
    return response;
  }

  private async request<T>(method: string, path: string, body?: unknown): Promise<T> {
    // A FormData body carries its own content type, and only the browser can
    // generate the multipart boundary that belongs with it. Naming the header
    // here would send a body the server cannot parse.
    const isForm = body instanceof FormData;

    let response: Response;
    try {
      response = await this.fetchImpl(`${this.baseUrl}${path}`, {
        method,
        // The session cookie is HttpOnly and same-site. Behind the vite dev
        // proxy the browser's origin is the vite one, where /auth set the
        // cookie, so same-origin is right in both deployments.
        credentials: 'same-origin',
        headers: isForm ? undefined : { 'Content-Type': 'application/json' },
        body: body === undefined ? undefined : isForm ? body : JSON.stringify(body),
      });
    } catch (cause) {
      throw new ApiError({
        code: 'unknown',
        rawCode: 'network_error',
        message: 'Could not reach the nigel server.',
        status: 0,
      });
    }

    if (!response.ok) {
      throw this.toApiError(await this.errorFrom(response));
    }

    appUnauthorized.set(false);
    if (response.status === 204) return undefined as T;

    const text = await response.text();
    if (text.length === 0) return undefined as T;
    return JSON.parse(text) as T;
  }

  private async errorFrom(response: Response): Promise<ApiError> {
    let parsed: unknown;
    try {
      parsed = await response.json();
    } catch {
      parsed = undefined;
    }

    if (isEnvelope(parsed)) {
      const rawCode = parsed.error.code;
      return new ApiError({
        code: isKnownApiErrorCode(rawCode) ? rawCode : 'unknown',
        rawCode,
        message: parsed.error.message,
        status: response.status,
        details: parsed.error.details,
      });
    }

    const code = STATUS_CODES[response.status] ?? 'unknown';
    return new ApiError({
      code,
      rawCode: code,
      message: response.statusText || `Request failed with status ${response.status}.`,
      status: response.status,
    });
  }

  /** Raise the transport signals this failure implies, then hand it back. */
  private toApiError(error: ApiError): ApiError {
    if (error.isLocked) appLocked.set(true);
    if (error.isUnauthorized) appUnauthorized.set(true);
    if (error.isSignInRequired) appSignInRequired.set(true);
    if (error.isPasswordChangeRequired) appPasswordChangeRequired.set(true);
    return error;
  }
}
