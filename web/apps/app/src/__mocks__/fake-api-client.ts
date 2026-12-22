import type {
  AgingParams,
  ApiClient,
  CashflowParams,
  ExpenseParams,
  ExportTarget,
  FolderReveal,
  ImportSource,
  MenuSource,
  ReconciliationParams,
  RegisterParams,
  ShellChrome,
  ReportDateParams,
  YearParams,
} from "../api/client.js";
import { emailTemplatesFixture } from "../__fixtures__/email-templates.js";
import type {
  DocumentEmailPreviewRequest,
  EmailTemplate,
  EmailTemplateDraft,
  EmailTemplateTestResult,
  EmailGreetingOption,
  EmailPreview,
  EmailPreviewMessage,
} from "../api/types.js";
import type {
  Account,
  AccountPatch,
  AgingReport,
  AppSettings,
  BankSyncMapRequest,
  BankSyncRunRequest,
  BankSyncRunResult,
  BankSyncState,
  BalanceReport,
  CashflowReport,
  CategorizeResult,
  CategoryPatch,
  CategoryRow,
  ChangePasswordRequest,
  Client,
  ClientContact,
  ClientDetail,
  ClientPatch,
  Company,
  ConfirmImportRequest,
  ConflictDetails,
  CountersignRequest,
  CsvProfile,
  DeclineRequest,
  Deleted,
  DocumentActionResult,
  SigningRecordResult,
  DocumentsConfigStatus,
  DocumentDetail,
  DocumentKind,
  DocumentListParams,
  DocumentListRow,
  DocumentPatch,
  DocumentSendRequest,
  DocumentSendResult,
  DocumentStatus,
  DocumentSyncResult,
  DocumentVersionDetail,
  ExpenseBreakdown,
  ExportFormat,
  ExportParams,
  FlaggedTransaction,
  FlaggedTxn,
  ImportConfirmation,
  ImporterFormat,
  ImportListItem,
  ImportPreview,
  ImportRequest,
  InvoiceDetail,
  InvoiceListParams,
  InvoiceListRow,
  InvoicePatch,
  K1PrepReport,
  ManualAcceptRequest,
  ManualChangeRequestInput,
  NewAccountRequest,
  NewCategoryRequest,
  NewClientRequest,
  NewContact,
  NewDocumentRequest,
  NewInvoiceRequest,
  NewRuleRequest,
  NextInvoiceNumber,
  PasswordStateResponse,
  PayInvoiceRequest,
  PingResponse,
  ChangeOwnPasswordRequest,
  LoggedOut,
  LoginRequest,
  LoginResponse,
  MeResponse,
  PasswordChanged,
  UserBody,
  PnlReport,
  ReconcileRequest,
  ReconcileResult,
  ReconciliationRecord,
  RegisterReport,
  RegisterRow,
  RemovePasswordRequest,
  ReportEnvelope,
  ReportSlug,
  ReviewApplyRequest,
  ReviewApplyResponse,
  ReviewUndoRequest,
  RulePatch,
  RuleRow,
  RuleTestRequest,
  RuleTestResult,
  SendResult,
  SetPasswordRequest,
  SetupRequest,
  StatusResponse,
  SyncResult,
  TaxSummary,
  TransactionPatch,
  UndoneImport,
  UnlockResponse,
  UpdateAppSettingsRequest,
  UploadResponse,
  PayResult,
  VoidResult,
  VoidRecipients,
  WithdrawRecipients,
  CancelRequest,
  CancellationEmails,
  CadencePreview,
  ReminderCadence,
  ReminderFirstRun,
  ReminderSettings,
} from "../api/types.js";
import { DOCUMENT_SEND_STEPS, UPLOAD_NOT_FOUND } from "../api/types.js";
import { ApiError, appPasswordChangeRequired, appSignInRequired } from "../api/client.js";

/**
 * The query a register request would carry, in a stable key order so a test
 * can assert on the whole thing rather than field by field.
 */
function registerQuery(params: RegisterParams): string {
  const search = new URLSearchParams();
  for (const key of ["year", "month", "from", "to", "account"] as const) {
    const value = params[key];
    if (value !== undefined) search.set(key, String(value));
  }
  return search.toString();
}

/** A database with nothing in it — the state a fresh `nigel init` leaves. */
export const EMPTY_PNL: PnlReport = {
  income: [],
  expenses: [],
  totalIncome: 0,
  totalExpenses: 0,
  net: 0,
};

export const EMPTY_BALANCE: BalanceReport = {
  accounts: [],
  total: 0,
  ytdNetIncome: 0,
  uncategorizedTotal: 0,
  uncategorizedCount: 0,
};

export const EMPTY_EXPENSES: ExpenseBreakdown = {
  categories: [],
  total: 0,
  topVendors: [],
};

export const EMPTY_TAX: TaxSummary = { lineItems: [] };

export const EMPTY_K1: K1PrepReport = {
  grossReceipts: 0,
  cogs: 0,
  grossProfit: 0,
  otherIncome: 0,
  totalDeductions: 0,
  ordinaryBusinessIncome: 0,
  deductionLines: [],
  scheduleKItems: [],
  otherDeductions: [],
  otherDeductionsTotal: 0,
  autoMapped: [],
  unmapped: [],
  validation: {
    uncategorizedCount: 0,
    officerComp: 0,
    distributions: 0,
    compDistRatio: null,
  },
};

export const DEFAULT_APP_SETTINGS: AppSettings = {
  userName: "Tester",
  updateCheck: true,
  lastUpdateCheck: null,
};

export const EMPTY_IMPORT_PREVIEW: ImportPreview = {
  imported: 0,
  skipped: 0,
  malformed: 0,
  duplicateFile: false,
  sample: [],
  format: null,
  importId: null,
};

export const EMPTY_IMPORT_CONFIRMATION: ImportConfirmation = {
  ...EMPTY_IMPORT_PREVIEW,
  categorized: 0,
  stillFlagged: 0,
  snapshot: "/tmp/nigel/snapshots/pre-import-20250401-120000.db",
};

/** What `GET /api/auth/me` answers in local mode and on a desktop shell. */
export const LOCAL_ME: MeResponse = { mode: 'local', user: null, role: 'admin' };

/** A signed-in admin, from the fixture cast. */
export const ACME_ADMIN: UserBody = {
  id: 1,
  email: 'owner@acme.example',
  displayName: 'Ada Acme',
  role: 'admin',
  totpEnabled: false,
  mustChangePassword: false,
};

export const sharedMe = (user: UserBody): MeResponse => ({
  mode: 'shared',
  user,
  role: user.role,
});

export const UNLOCKED_STATUS: StatusResponse = {
  initialized: true,
  encrypted: false,
  locked: false,
  companyName: "Test Consultancy",
  profile: "business",
  version: "0.0.0-test",
  dataDir: "/tmp/nigel",
  dataDirDisplay: "/tmp/nigel",
  pdfExport: true,
  updateAvailable: null,
};

/** Every documents key set, response form included. */
export const DOCUMENTS_CONFIGURED: DocumentsConfigStatus = {
  sendConfigured: true,
  syncConfigured: true,
  responseForm: true,
  missing: [],
};

export const LOCKED_STATUS: StatusResponse = {
  ...UNLOCKED_STATUS,
  encrypted: true,
  locked: true,
  companyName: null,
};

/** A machine that has never run Nigel: settings.json may exist, books do not. */
export const UNINITIALIZED_STATUS: StatusResponse = {
  ...UNLOCKED_STATUS,
  initialized: false,
  companyName: null,
};

/** No open receivables — the five buckets exist even when they are all zero. */
export const EMPTY_AGING: AgingReport = {
  asOf: "2026-03-15",
  buckets: [
    { label: "current", count: 0, total: 0 },
    { label: "1-30", count: 0, total: 0 },
    { label: "31-60", count: 0, total: 0 },
    { label: "61-90", count: 0, total: 0 },
    { label: "90+", count: 0, total: 0 },
  ],
  invoices: [],
  outstanding: 0,
};

/** The order `GET /api/rules` answers in: priority descending, ties by id. */
function sortRules(rules: RuleRow[]): RuleRow[] {
  return [...rules].sort((a, b) => b.priority - a.priority || a.id - b.id);
}

/**
 * What a create without a `class` gets, the way the server derives it — a
 * fixture that skipped the derivation would answer with a row no endpoint
 * could ever return.
 */
function classForAccountType(accountType: string): string {
  return accountType === "credit_card" || accountType === "line_of_credit"
    ? "liability"
    : "asset";
}

/**
 * A 409 exactly as the server shapes one, for the guardrail paths.
 *
 * Every manager screen has to render four of these, and hand-building the
 * envelope at each call site is how one of them ends up subtly different from
 * what the server actually sends.
 */
export function conflictError(
  reason: string,
  extra: Omit<ConflictDetails, "reason"> & { message?: string } = {},
): ApiError {
  const { message, ...details } = extra;
  return new ApiError({
    code: "conflict",
    rawCode: "conflict",
    message: message ?? `Refused: ${reason}`,
    status: 409,
    details: { reason, ...details },
  });
}

/** A 400 exactly as the server shapes a refused cadence. */
export function badRequest(message: string): ApiError {
  return new ApiError({ code: "bad_request", rawCode: "bad_request", message, status: 400 });
}

/** The default reminder cadence: 3 days before, 7 after, then weekly until paid. */
export const DEFAULT_CADENCE: ReminderCadence = {
  before: [3],
  after: [7],
  every: 7,
  stopAfterDays: null,
};

/** The server's validation, enough of it to drive the screen's refusals. */
export function cadenceRefusal(cadence: ReminderCadence): string | null {
  for (const [days, side, least] of [
    [cadence.before, "before", 1],
    [cadence.after, "after", 0],
  ] as const) {
    for (const [i, day] of days.entries()) {
      if (!Number.isInteger(day) || day < least || day > 365) {
        return `Days ${side} the due date must be whole days from ${least} to 365; ${day} is not.`;
      }
      if (days.indexOf(day) !== i) {
        return `${day} days ${side} the due date is listed twice.`;
      }
    }
  }
  if (cadence.every !== null && (cadence.every < 1 || cadence.every > 365)) {
    return `Reminders repeat every 1 to 365 days; ${cadence.every} is not.`;
  }
  if (cadence.stopAfterDays !== null) {
    if (cadence.every === null) {
      return "A stop applies to repeating reminders: set how often they repeat, or repeat until paid.";
    }
    const first = Math.max(0, ...cadence.after) + cadence.every;
    if (cadence.stopAfterDays < first) {
      return `The first repeat falls ${first} days overdue, so a stop at ${cadence.stopAfterDays} days allows none. Make the stop ${first} days or later.`;
    }
  }
  if (cadence.before.length === 0 && cadence.after.length === 0 && cadence.every === null) {
    return "A cadence needs at least one reminder: a day before or after the due date, or a repeat.";
  }
  return null;
}

function addDays(iso: string, days: number): string {
  const date = new Date(`${iso}T00:00:00Z`);
  date.setUTCDate(date.getUTCDate() + days);
  return date.toISOString().slice(0, 10);
}

function dayList(days: number[]): string {
  const unit = days.length === 1 && days[0] === 1 ? "day" : "days";
  const words = days.map(String);
  const joined =
    words.length < 2 ? words.join("") : `${words.slice(0, -1).join(", ")} and ${words.at(-1)}`;
  return `${joined} ${unit}`;
}

function interval(every: number): string {
  if (every === 1) return "every day";
  if (every === 7) return "every week";
  if (every % 7 === 0) return `every ${every / 7} weeks`;
  return `every ${every} days`;
}

/** The server's summary and sample, for the cadences the tests use. */
export function cadencePreview(cadence: ReminderCadence, due: string): CadencePreview {
  const parts: string[] = [];
  if (cadence.before.length > 0) {
    parts.push(`${dayList([...cadence.before].sort((a, b) => b - a))} before`);
  }
  if (cadence.after.length > 0) {
    parts.push(`${dayList([...cadence.after].sort((a, b) => a - b))} after`);
  }
  const until =
    cadence.stopAfterDays === null ? "until paid" : `until ${cadence.stopAfterDays} days overdue`;
  let summary: string;
  if (cadence.every !== null) {
    const from = cadence.after.length === 0 ? " after the due date" : "";
    parts.push(`then ${interval(cadence.every)}${from} ${until}`);
    summary = parts.join(", ");
  } else {
    summary =
      parts.length < 2
        ? `${parts.join("")}, and no more after that`
        : `${parts.slice(0, -1).join(", ")} and ${parts.at(-1)}, and no more after that`;
  }
  const offsets = [...cadence.before.map((d) => -d), ...cadence.after].sort((a, b) => a - b);
  let more = false;
  if (cadence.every !== null) {
    let next = Math.max(0, ...cadence.after) + cadence.every;
    const inRange = (o: number) => cadence.stopAfterDays === null || o <= cadence.stopAfterDays;
    for (let taken = 0; taken < 3 && inRange(next); taken += 1) {
      offsets.push(next);
      next += cadence.every;
    }
    more = inRange(next);
  }
  return {
    summary,
    sample: {
      due,
      dates: offsets.map((offsetDays) => ({ offsetDays, date: addDays(due, offsetDays) })),
      then: more && cadence.every !== null ? `${interval(cadence.every)} ${until}` : null,
    },
  };
}

/** A 404 exactly as the server shapes one, for the missing-row paths. */
export function notFoundError(message: string): ApiError {
  return new ApiError({
    code: "not_found",
    rawCode: "not_found",
    message,
    status: 404,
  });
}

/**
 * The statuses each document action is allowed from — a local copy of the
 * server's guard table, so the fake's `can*` flags and refusals agree with it.
 */
const DOCUMENT_GUARDS = {
  edit: ["draft"],
  replace: ["draft"],
  send: ["draft"],
  revise: ["sent", "changes_requested"],
  accept: ["sent", "changes_requested"],
  requestChanges: ["sent"],
  decline: ["sent", "changes_requested"],
  countersign: ["accepted"],
  withdraw: ["draft", "sent", "changes_requested"],
} as const satisfies Record<string, readonly DocumentStatus[]>;

type DocumentAction = keyof typeof DOCUMENT_GUARDS;

function documentAllows(
  status: DocumentStatus,
  action: DocumentAction,
): boolean {
  return (DOCUMENT_GUARDS[action] as readonly DocumentStatus[]).includes(
    status,
  );
}

/** The `can*` flags for a status, from the one table. */
export function documentFlags(
  status: DocumentStatus,
): Pick<
  DocumentDetail,
  | "canEdit"
  | "canReplace"
  | "canSend"
  | "canRevise"
  | "canAccept"
  | "canRequestChanges"
  | "canDecline"
  | "canCountersign"
  | "canWithdraw"
  | "canRepublishSigningRecord"
> {
  return {
    canEdit: documentAllows(status, "edit"),
    canReplace: documentAllows(status, "replace"),
    canSend: documentAllows(status, "send"),
    canRevise: documentAllows(status, "revise"),
    canAccept: documentAllows(status, "accept"),
    canRequestChanges: documentAllows(status, "requestChanges"),
    canDecline: documentAllows(status, "decline"),
    canCountersign: documentAllows(status, "countersign"),
    canWithdraw: documentAllows(status, "withdraw"),
    canRepublishSigningRecord: status === "executed",
  };
}

/** The reason code the server's `ensure_allowed` answers for a status. */
function documentRefusal(id: number, status: DocumentStatus): ApiError {
  if (
    status === "withdrawn" ||
    status === "executed" ||
    status === "declined"
  ) {
    return conflictError("document_terminal", {
      message: `Document #${id} is ${status} — nothing more can be done to it.`,
      status,
    });
  }
  if (status === "accepted") {
    return conflictError("document_accepted", {
      message: `Document #${id} is ${status} — the only step left is to countersign it.`,
      status,
    });
  }
  return conflictError("document_wrong_state", {
    message: `Document #${id} is ${status} and cannot do that.`,
    status,
  });
}

export const DEFAULT_DOCUMENT_KINDS: DocumentKind[] = [
  { id: 1, name: "Proposal", active: true, position: 0 },
  { id: 2, name: "Estimate", active: true, position: 1 },
  { id: 3, name: "Agreement", active: true, position: 2 },
];

const FAKE_DOCUMENT_DAY = "2026-10-05";

const INVOICE_PAY_PLACEHOLDER = "[pay link created when sent]";
const DOCUMENT_LINK_PLACEHOLDER = "[link created when sent]";

/** The send route's rule: absent is the saved default, anything else is used trimmed. */
function resolveGreeting(greeting: string | undefined, saved: string): string {
  return (greeting ?? saved).trim();
}

/** The server's placeholder fill: each known `${name}` replaced, others left as typed. */
function fillGreeting(greeting: string, values: Record<string, string>): string {
  return greeting.replace(/\$\{\s*(\w+)\s*\}/g, (token, name: string) => values[name] ?? token);
}

/**
 * An ApiClient that never touches the network.
 *
 * Its existence is the point: if a screen can be driven by this, the api
 * interface really is a seam, and a Tauri or remote-server implementation can
 * take the same place without a component noticing.
 */
export class FakeApiClient implements ApiClient {
  status: StatusResponse = UNLOCKED_STATUS;
  statusError: Error | null = null;
  unlockError: Error | null = null;

  readonly calls: string[] = [];

  async ping(): Promise<PingResponse> {
    this.calls.push("ping");
    return { ok: true, version: this.status.version };
  }

  async getStatus(): Promise<StatusResponse> {
    this.calls.push("getStatus");
    if (this.statusError) throw this.statusError;
    return this.status;
  }

  /** What `me()` answers; a shared-mode client sets a user here. */
  meResponse: MeResponse = LOCAL_ME;
  meError: Error | null = null;
  /** Each sign-in answers the next of these, or succeeds as `signInAs` once they run out. */
  loginErrors: Error[] = [];
  signInAs: UserBody = ACME_ADMIN;
  logoutError: Error | null = null;
  changeOwnPasswordError: Error | null = null;

  async login(input: Omit<LoginRequest, 'client'>): Promise<LoginResponse> {
    this.calls.push(`login:${input.email}${input.code ? `:${input.code}` : ''}`);
    const error = this.loginErrors.shift();
    if (error) throw error;
    this.meResponse = sharedMe(this.signInAs);
    return { user: this.signInAs };
  }

  async logout(): Promise<LoggedOut> {
    this.calls.push('logout');
    if (this.logoutError) throw this.logoutError;
    return { loggedOut: true };
  }

  async me(): Promise<MeResponse> {
    this.calls.push('me');
    if (this.meError) {
      // As the real transport does: a shared-mode 401 raises the gate.
      if (this.meError instanceof ApiError && this.meError.isSignInRequired) {
        appSignInRequired.set(true);
      }
      throw this.meError;
    }
    return this.meResponse;
  }

  async changeOwnPassword(input: ChangeOwnPasswordRequest): Promise<PasswordChanged> {
    this.calls.push(`changeOwnPassword:${input.currentPassword}:${input.newPassword}`);
    if (this.changeOwnPasswordError) throw this.changeOwnPasswordError;
    if (this.meResponse.user) {
      this.meResponse = sharedMe({ ...this.meResponse.user, mustChangePassword: false });
    }
    appPasswordChangeRequired.set(false);
    return { changed: true };
  }

  async unlock(password: string): Promise<UnlockResponse> {
    this.calls.push(`unlock:${password}`);
    if (this.unlockError) throw this.unlockError;
    this.status = { ...this.status, locked: false };
    return { locked: false };
  }

  setupError: Error | null = null;

  async setup(input: SetupRequest): Promise<StatusResponse> {
    this.calls.push(`setup:${JSON.stringify(input)}`);
    if (this.setupError) throw this.setupError;
    this.status = {
      ...this.status,
      initialized: true,
      companyName: input.companyName || null,
      profile: input.profile,
    };
    return this.status;
  }

  // -- reports --------------------------------------------------------------
  //
  // Each fixture and each error is separate, which is the point: the dashboard
  // fetches all four in parallel and a test needs to fail exactly one of them
  // to prove the other three still render.

  pnl: PnlReport = EMPTY_PNL;
  balance: BalanceReport = EMPTY_BALANCE;
  cashflow: CashflowReport = { months: [] };
  flagged: FlaggedTransaction[] = [];

  pnlError: Error | null = null;
  balanceError: Error | null = null;
  cashflowError: Error | null = null;
  flaggedError: Error | null = null;

  async getPnl(
    params: ReportDateParams = {},
  ): Promise<ReportEnvelope<PnlReport>> {
    this.calls.push(`getPnl:${params.year ?? ""}`);
    if (this.pnlError) throw this.pnlError;
    return { granularity: "monthAndYear", report: this.pnl };
  }

  async getBalance(): Promise<ReportEnvelope<BalanceReport>> {
    this.calls.push("getBalance");
    if (this.balanceError) throw this.balanceError;
    return { granularity: "none", report: this.balance };
  }

  async getCashflow(
    params: CashflowParams = {},
  ): Promise<ReportEnvelope<CashflowReport>> {
    this.calls.push(`getCashflow:${params.year ?? ""}`);
    if (this.cashflowError) throw this.cashflowError;
    return { granularity: "monthAndYear", report: this.cashflow };
  }

  async getFlagged(): Promise<ReportEnvelope<FlaggedTransaction[]>> {
    this.calls.push("getFlagged");
    if (this.flaggedError) throw this.flaggedError;
    return { granularity: "none", report: this.flagged };
  }

  expenses: ExpenseBreakdown = EMPTY_EXPENSES;
  tax: TaxSummary = EMPTY_TAX;
  k1: K1PrepReport = EMPTY_K1;

  expensesError: Error | null = null;
  taxError: Error | null = null;
  k1Error: Error | null = null;

  async getExpenses(
    params: ExpenseParams = {},
  ): Promise<ReportEnvelope<ExpenseBreakdown>> {
    this.calls.push(`getExpenses:${registerQuery(params)}`);
    if (this.expensesError) throw this.expensesError;
    return { granularity: "monthAndYear", report: this.expenses };
  }

  async getTax(params: YearParams = {}): Promise<ReportEnvelope<TaxSummary>> {
    this.calls.push(`getTax:${registerQuery(params)}`);
    if (this.taxError) throw this.taxError;
    return { granularity: "yearOnly", report: this.tax };
  }

  async getK1(params: YearParams = {}): Promise<ReportEnvelope<K1PrepReport>> {
    this.calls.push(`getK1:${registerQuery(params)}`);
    if (this.k1Error) throw this.k1Error;
    return { granularity: "yearOnly", report: this.k1 };
  }

  /**
   * Deliberately not the real address, and deliberately not recorded in
   * `calls`.
   *
   * A screen puts whatever this returns into an href without caring what it
   * looks like, so the fake hands back something no server would serve: a
   * screen test then proves the href came from the client, and the real
   * `/api/exports/...` shape is asserted where it belongs, against
   * `FetchApiClient` inside the seam.
   *
   * It stays out of the call log because it reaches no server — logging it
   * would put an entry in the log on every render and make "issued exactly one
   * request" impossible to assert.
   */
  exportUrl(
    report: ReportSlug,
    format: ExportFormat,
    params: ExportParams = {},
  ): string {
    const search = new URLSearchParams({ format });
    for (const key of ["year", "month", "from", "to", "account"] as const) {
      const value = params[key];
      if (value !== undefined) search.set(key, String(value));
    }
    return `fake-export:/${report}?${search.toString()}`;
  }

  exportTarget(
    report: ReportSlug,
    format: ExportFormat,
    params: ExportParams = {},
  ): ExportTarget {
    return { kind: "href", href: this.exportUrl(report, format, params) };
  }

  /** A browser by default; the native-mode screen tests swap this. */
  importSourceValue: ImportSource = { kind: "browser" };

  importSource(): ImportSource {
    return this.importSourceValue;
  }

  /** No chrome by default; the chrome-bridge tests hand in a recorder. */
  dataDirRevealValue: FolderReveal | null = null;

  dataDirReveal(): FolderReveal | null {
    return this.dataDirRevealValue;
  }

  shellChromeValue: ShellChrome | null = null;

  shellChrome(): ShellChrome | null {
    return this.shellChromeValue;
  }

  /** No menu bar by default; the shell-mode tests swap this. */
  menuSourceValue: MenuSource = { kind: "none" };

  menuSource(): MenuSource {
    return this.menuSourceValue;
  }

  // -- register -------------------------------------------------------------
  //
  // `patchTransaction` really applies the patch to the fixture and answers
  // with the updated row, because the screen swaps the response in rather than
  // keeping its optimistic copy — a fake that echoed the request back would
  // never catch that.

  register: RegisterReport = { rows: [], total: 0 };
  accounts: Account[] = [];
  categories: CategoryRow[] = [];

  registerError: Error | null = null;
  accountsError: Error | null = null;
  categoriesError: Error | null = null;
  patchError: Error | null = null;

  async getRegister(
    params: RegisterParams = {},
  ): Promise<ReportEnvelope<RegisterReport>> {
    // The whole query, not just the year: the deep-link tests assert on it.
    this.calls.push(`getRegister:${registerQuery(params)}`);
    if (this.registerError) throw this.registerError;
    return { granularity: "monthAndYear", report: this.register };
  }

  async getAccounts(): Promise<Account[]> {
    this.calls.push("getAccounts");
    if (this.accountsError) throw this.accountsError;
    return this.accounts;
  }

  async getCategories(): Promise<CategoryRow[]> {
    this.calls.push("getCategories");
    if (this.categoriesError) throw this.categoriesError;
    return this.categories;
  }

  async patchTransaction(
    id: number,
    changes: TransactionPatch,
  ): Promise<RegisterRow> {
    this.calls.push(`patchTransaction:${id}:${JSON.stringify(changes)}`);
    if (this.patchError) throw this.patchError;

    const row = this.register.rows.find((candidate) => candidate.id === id);
    if (!row) throw new Error(`no transaction ${id} in the fixture`);

    if (changes.categoryId !== undefined) {
      row.categoryId = changes.categoryId;
      row.category =
        this.categories.find((c) => c.id === changes.categoryId)?.name ??
        row.category;
    }
    if (changes.vendor !== undefined) row.vendor = changes.vendor;
    if (changes.flag !== undefined) row.isFlagged = changes.flag;

    return { ...row };
  }

  categorizeResult: CategorizeResult = { categorized: 0, stillFlagged: 0 };
  categorizeError: Error | null = null;

  async categorize(): Promise<CategorizeResult> {
    this.calls.push("categorize");
    if (this.categorizeError) throw this.categorizeError;
    return this.categorizeResult;
  }

  // -- review ---------------------------------------------------------------
  //
  // `applyReview` and `undoReview` really move the fixture between flagged and
  // categorized, because the round trip the Back button makes is the whole
  // point of the feature: a fake that only logged its calls would pass even if
  // undo were wired to the wrong transaction.

  reviewQueue: FlaggedTxn[] = [];
  /** Full rows by id — what re-review by id reads and what undo answers with. */
  reviewRows = new Map<number, RegisterRow>();
  ruleTest: RuleTestResult = { total: 0, matches: [] };

  queueError: Error | null = null;
  reviewTransactionError: Error | null = null;
  applyError: Error | null = null;
  undoError: Error | null = null;
  ruleTestError: Error | null = null;

  /** Rule ids are handed out in order so a test can name the one undo must take. */
  private nextRuleId = 100;

  async getReviewQueue(): Promise<FlaggedTxn[]> {
    this.calls.push("getReviewQueue");
    if (this.queueError) throw this.queueError;
    return this.reviewQueue;
  }

  async getReviewTransaction(id: number): Promise<RegisterRow> {
    this.calls.push(`getReviewTransaction:${id}`);
    if (this.reviewTransactionError) throw this.reviewTransactionError;

    const row = this.reviewRows.get(id);
    if (!row) throw new Error(`no transaction ${id} in the fixture`);
    return { ...row };
  }

  async applyReview(
    id: number,
    input: ReviewApplyRequest,
  ): Promise<ReviewApplyResponse> {
    this.calls.push(`applyReview:${id}:${JSON.stringify(input)}`);
    if (this.applyError) throw this.applyError;

    const row = this.reviewRows.get(id);
    if (row) {
      row.categoryId = input.categoryId;
      row.category =
        this.categories.find((c) => c.id === input.categoryId)?.name ??
        row.category;
      row.vendor = input.vendor ?? null;
      row.isFlagged = false;
    }

    return {
      transactionId: id,
      ruleId: input.createRule ? this.nextRuleId++ : null,
    };
  }

  async undoReview(id: number, input: ReviewUndoRequest): Promise<RegisterRow> {
    this.calls.push(`undoReview:${id}:${JSON.stringify(input)}`);
    if (this.undoError) throw this.undoError;

    const row = this.reviewRows.get(id);
    if (!row) throw new Error(`no transaction ${id} in the fixture`);

    // What `undo_review` does: re-flag the row and clear both fields.
    row.categoryId = null;
    row.category = null;
    row.vendor = null;
    row.isFlagged = true;
    return { ...row };
  }

  async testRule(input: RuleTestRequest): Promise<RuleTestResult> {
    this.calls.push(`testRule:${JSON.stringify(input)}`);
    if (this.ruleTestError) throw this.ruleTestError;
    return this.ruleTest;
  }

  // -- managers -------------------------------------------------------------
  //
  // Every write really moves the fixture, because the screens refetch after a
  // mutation rather than splicing the response in: a fake that only logged its
  // calls would pass even if the refetch were wired to the wrong list.

  rules: RuleRow[] = [];

  rulesError: Error | null = null;
  createAccountError: Error | null = null;
  updateAccountError: Error | null = null;
  deleteAccountError: Error | null = null;
  createCategoryError: Error | null = null;
  updateCategoryError: Error | null = null;
  deleteCategoryError: Error | null = null;
  createRuleError: Error | null = null;
  updateRuleError: Error | null = null;
  deleteRuleError: Error | null = null;

  /** Ids handed out in order, so a test can name the row it expects. */
  private nextId = 900;

  async getRules(): Promise<RuleRow[]> {
    this.calls.push("getRules");
    if (this.rulesError) throw this.rulesError;
    return this.rules;
  }

  async createAccount(input: NewAccountRequest): Promise<Account> {
    this.calls.push(`createAccount:${JSON.stringify(input)}`);
    if (this.createAccountError) throw this.createAccountError;

    const account: Account = {
      id: this.nextId++,
      name: input.name,
      accountType: input.accountType,
      class: input.class ?? classForAccountType(input.accountType),
      institution: input.institution ?? null,
      lastFour: input.lastFour ?? null,
    };
    this.accounts = [...this.accounts, account];
    return account;
  }

  async updateAccount(id: number, input: AccountPatch): Promise<Account> {
    this.calls.push(`updateAccount:${id}:${JSON.stringify(input)}`);
    if (this.updateAccountError) throw this.updateAccountError;

    const account = this.accounts.find((candidate) => candidate.id === id);
    if (!account) throw new Error(`no account ${id} in the fixture`);
    if (input.name !== undefined) account.name = input.name;
    if (input.class !== undefined) account.class = input.class;
    return { ...account };
  }

  async deleteAccount(id: number): Promise<Deleted> {
    this.calls.push(`deleteAccount:${id}`);
    if (this.deleteAccountError) throw this.deleteAccountError;

    this.accounts = this.accounts.filter((account) => account.id !== id);
    return { id, deleted: true };
  }

  async createCategory(input: NewCategoryRequest): Promise<CategoryRow> {
    this.calls.push(`createCategory:${JSON.stringify(input)}`);
    if (this.createCategoryError) throw this.createCategoryError;

    const category: CategoryRow = {
      id: this.nextId++,
      name: input.name,
      categoryType: input.categoryType,
      class:
        input.class ??
        (input.categoryType === "income" ? "revenue" : "expense"),
      taxLine: input.taxLine ?? null,
      formLine: input.formLine ?? null,
    };
    this.categories = [...this.categories, category];
    return category;
  }

  async updateCategory(id: number, input: CategoryPatch): Promise<CategoryRow> {
    this.calls.push(`updateCategory:${id}:${JSON.stringify(input)}`);
    if (this.updateCategoryError) throw this.updateCategoryError;

    const category = this.categories.find((candidate) => candidate.id === id);
    if (!category) throw new Error(`no category ${id} in the fixture`);

    // Absent keeps, null clears — the double_option semantics the route has.
    if (input.name !== undefined) category.name = input.name;
    if (input.categoryType !== undefined)
      category.categoryType = input.categoryType;
    if (input.class !== undefined) category.class = input.class;
    if (input.taxLine !== undefined) category.taxLine = input.taxLine;
    if (input.formLine !== undefined) category.formLine = input.formLine;
    return { ...category };
  }

  async deleteCategory(id: number): Promise<Deleted> {
    this.calls.push(`deleteCategory:${id}`);
    if (this.deleteCategoryError) throw this.deleteCategoryError;

    // Soft-deleted server-side, and the list endpoint omits inactive rows —
    // which from a client's point of view is the same as gone.
    this.categories = this.categories.filter((category) => category.id !== id);
    return { id, deleted: true };
  }

  async createRule(input: NewRuleRequest): Promise<RuleRow> {
    this.calls.push(`createRule:${JSON.stringify(input)}`);
    if (this.createRuleError) throw this.createRuleError;

    const rule: RuleRow = {
      id: this.nextId++,
      pattern: input.pattern,
      matchType: input.matchType ?? "contains",
      vendor: input.vendor ?? null,
      category:
        this.categories.find((c) => c.id === input.categoryId)?.name ??
        "Unknown",
      categoryId: input.categoryId,
      priority: input.priority ?? 0,
      hitCount: 0,
    };
    this.rules = sortRules([...this.rules, rule]);
    return rule;
  }

  async updateRule(id: number, input: RulePatch): Promise<RuleRow> {
    this.calls.push(`updateRule:${id}:${JSON.stringify(input)}`);
    if (this.updateRuleError) throw this.updateRuleError;

    const rule = this.rules.find((candidate) => candidate.id === id);
    if (!rule) throw new Error(`no rule ${id} in the fixture`);

    if (input.pattern !== undefined) rule.pattern = input.pattern;
    if (input.matchType !== undefined) rule.matchType = input.matchType;
    if (input.vendor !== undefined) rule.vendor = input.vendor;
    if (input.priority !== undefined) rule.priority = input.priority;
    if (input.categoryId !== undefined) {
      rule.categoryId = input.categoryId;
      rule.category =
        this.categories.find((c) => c.id === input.categoryId)?.name ??
        rule.category;
    }

    // A priority edit reorders the list, which is the reason the screens
    // refetch instead of splicing the response back in.
    this.rules = sortRules([...this.rules]);
    return { ...rule };
  }

  async deleteRule(id: number): Promise<Deleted> {
    this.calls.push(`deleteRule:${id}`);
    if (this.deleteRuleError) throw this.deleteRuleError;

    this.rules = this.rules.filter((rule) => rule.id !== id);
    return { id, deleted: true };
  }

  // -- imports --------------------------------------------------------------
  //
  // The upload really is remembered and really is consumed: a confirmed import
  // drops its upload, so a screen that reuses a spent id gets the same 404 the
  // server would give it. That is the behaviour the expired-upload retry is
  // built on, and a fake that only logged calls could not exercise it.

  importFormats: ImporterFormat[] = [];
  csvProfiles: CsvProfile[] = [];
  importPreview: ImportPreview = { ...EMPTY_IMPORT_PREVIEW };
  importConfirmation: ImportConfirmation = { ...EMPTY_IMPORT_CONFIRMATION };

  uploadError: Error | null = null;
  previewError: Error | null = null;
  confirmError: Error | null = null;
  formatsError: Error | null = null;
  csvProfilesError: Error | null = null;

  /** Thrown once, then cleared — for the retry paths that must recover. */
  previewErrorOnce: Error | null = null;
  confirmErrorOnce: Error | null = null;

  /** Upload ids handed out in order, so a test can name the one it expects. */
  private nextUploadId = 1;
  /** Ids the server would still recognize. */
  readonly liveUploads = new Set<string>();

  async uploadImport(file: File): Promise<UploadResponse> {
    // The name and size only — never the bytes, which no assertion wants and
    // which would make a failure message unreadable.
    this.calls.push(`uploadImport:${file.name}`);
    if (this.uploadError) throw this.uploadError;

    const uploadId = `upload-${this.nextUploadId++}`;
    this.liveUploads.add(uploadId);
    return { uploadId, filename: file.name, size: file.size };
  }

  async previewImport(input: ImportRequest): Promise<ImportPreview> {
    this.calls.push(`previewImport:${JSON.stringify(input)}`);
    if (this.previewErrorOnce) {
      const error = this.previewErrorOnce;
      this.previewErrorOnce = null;
      throw error;
    }
    if (this.previewError) throw this.previewError;
    this.assertUploadLives(input.uploadId);

    return { ...this.importPreview };
  }

  async confirmImport(
    input: ConfirmImportRequest,
  ): Promise<ImportConfirmation> {
    this.calls.push(`confirmImport:${JSON.stringify(input)}`);
    if (this.confirmErrorOnce) {
      const error = this.confirmErrorOnce;
      this.confirmErrorOnce = null;
      throw error;
    }
    if (this.confirmError) throw this.confirmError;
    this.assertUploadLives(input.uploadId);

    // A confirmed upload is deleted server-side, so reusing the id must fail.
    this.liveUploads.delete(input.uploadId);
    if (input.saveProfile && input.mapping) {
      this.csvProfiles = [
        ...this.csvProfiles.filter(
          (profile) => profile.name !== input.saveProfile,
        ),
        { name: input.saveProfile, config: input.mapping },
      ];
    }

    return { ...this.importConfirmation };
  }

  async getImportFormats(): Promise<ImporterFormat[]> {
    this.calls.push("getImportFormats");
    if (this.formatsError) throw this.formatsError;
    return this.importFormats;
  }

  async getCsvProfiles(): Promise<CsvProfile[]> {
    this.calls.push("getCsvProfiles");
    if (this.csvProfilesError) throw this.csvProfilesError;
    return this.csvProfiles;
  }

  private assertUploadLives(uploadId: string): void {
    if (this.liveUploads.has(uploadId)) return;
    throw new ApiError({
      code: "not_found",
      rawCode: "not_found",
      message: "That upload is no longer here. Choose the file again.",
      status: 404,
      details: { reason: UPLOAD_NOT_FOUND },
    });
  }

  // -- settings -------------------------------------------------------------
  //
  // These record the method name only. `unlock` above records its argument
  // because the boot-order test asserts on it; there is no reason to put a
  // password anywhere else, even in a test double.

  appSettings: AppSettings = DEFAULT_APP_SETTINGS;
  settingsError: Error | null = null;
  company: Company = {
    name: "Test Consultancy",
    address: "",
    phone: "",
    logo: "",
    paymentInstructions: "",
    invoiceEmailGreeting: "",
    documentEmailGreeting: "",
    reminderEmailGreeting: "",
    emailSignOff: "",
  } satisfies Company;
  /** The books' reminder switch and cadence. */
  remindersEnabled = false;
  reminderCadence: ReminderCadence | null = null;
  /** What `getReminderFirstRun` answers. */
  reminderFirstRun: ReminderFirstRun = {
    enabled: false,
    summary: "",
    reminders: [
      {
        number: 1251,
        clientName: "Acme Co",
        dueDate: "2026-04-06",
        balance: 1200,
        currency: "USD",
        offsetDays: 28,
      },
    ],
    skipped: [],
    finished: [],
  };
  /** The sample's due date when none is asked for. */
  reminderSampleDue = "2027-01-15";
  /** Thrown by every reminders call when set. */
  remindersError: Error | null = null;

  private reminderSettings(due?: string): ReminderSettings {
    const cadence = this.reminderCadence ?? DEFAULT_CADENCE;
    return {
      enabled: this.remindersEnabled,
      cadence,
      source: this.reminderCadence ? "books" : "default",
      defaultCadence: DEFAULT_CADENCE,
      ...cadencePreview(cadence, due ?? this.reminderSampleDue),
    };
  }

  async getReminderSettings(due?: string): Promise<ReminderSettings> {
    this.calls.push(`getReminderSettings${due ? `:${due}` : ""}`);
    if (this.remindersError) throw this.remindersError;
    return this.reminderSettings(due);
  }

  async setReminderCadence(cadence: ReminderCadence): Promise<ReminderSettings> {
    this.calls.push(`setReminderCadence:${JSON.stringify(cadence)}`);
    if (this.remindersError) throw this.remindersError;
    const refusal = cadenceRefusal(cadence);
    if (refusal) throw badRequest(refusal);
    this.reminderCadence = {
      ...cadence,
      before: [...cadence.before].sort((a, b) => a - b),
      after: [...cadence.after].sort((a, b) => a - b),
    };
    return this.reminderSettings();
  }

  async previewReminderCadence(cadence: ReminderCadence, due?: string): Promise<CadencePreview> {
    this.calls.push(`previewReminderCadence:${JSON.stringify(cadence)}`);
    if (this.remindersError) throw this.remindersError;
    const refusal = cadenceRefusal(cadence);
    if (refusal) throw badRequest(refusal);
    return cadencePreview(cadence, due ?? this.reminderSampleDue);
  }

  async getReminderFirstRun(): Promise<ReminderFirstRun> {
    this.calls.push("getReminderFirstRun");
    if (this.remindersError) throw this.remindersError;
    return {
      ...this.reminderFirstRun,
      enabled: this.remindersEnabled,
      summary: this.reminderSettings().summary,
    };
  }

  async setRemindersEnabled(enabled: boolean): Promise<ReminderSettings> {
    this.calls.push(`setRemindersEnabled:${enabled}`);
    if (this.remindersError) throw this.remindersError;
    this.remindersEnabled = enabled;
    return this.reminderSettings();
  }

  /** Only `setCompany` throws this, so a save failure can be told from a load one. */
  companyError: Error | null = null;
  /** Only `getCompany` throws this, which is the other half of that pair. */
  companyLoadError: Error | null = null;

  async getAppSettings(): Promise<AppSettings> {
    this.calls.push("getAppSettings");
    if (this.settingsError) throw this.settingsError;
    return this.appSettings;
  }

  async updateAppSettings(
    input: UpdateAppSettingsRequest,
  ): Promise<AppSettings> {
    this.calls.push("updateAppSettings");
    if (this.settingsError) throw this.settingsError;
    this.appSettings = { ...this.appSettings, updateCheck: input.updateCheck };
    return this.appSettings;
  }

  async getCompany(): Promise<Company> {
    this.calls.push("getCompany");
    if (this.companyLoadError) throw this.companyLoadError;
    if (this.settingsError) throw this.settingsError;
    return this.company;
  }

  async setCompany(input: Company): Promise<Company> {
    this.calls.push("setCompany");
    if (this.companyError) throw this.companyError;
    if (this.settingsError) throw this.settingsError;
    this.company = { ...input };
    this.status = { ...this.status, companyName: input.name };
    return this.company;
  }

  emailTemplates: EmailTemplate[] = emailTemplatesFixture();
  /** Thrown by the list. */
  emailTemplatesLoadError: Error | null = null;
  /** Thrown by save, so a refusal can be shown. */
  emailTemplateSaveError: Error | null = null;
  /** Thrown by the preview. */
  emailTemplatePreviewError: Error | null = null;
  /** Thrown by the test. */
  emailTemplateTestError: Error | null = null;
  /** Where a test goes: the signed-in operator. */
  operatorEmail = "owner@initech.example";
  /** Every test the fake sent, with its recipient. */
  sentTests: { key: string; to: string; draft: EmailTemplateDraft }[] = [];

  private emailTemplate(key: string): EmailTemplate {
    const found = this.emailTemplates.find((t) => t.key === key);
    if (!found) throw new Error(`no email ${key}`);
    return found;
  }

  async getEmailTemplates(): Promise<EmailTemplate[]> {
    this.calls.push("getEmailTemplates");
    if (this.emailTemplatesLoadError) throw this.emailTemplatesLoadError;
    return this.emailTemplates.map((t) => ({ ...t }));
  }

  async saveEmailTemplate(
    key: string,
    draft: EmailTemplateDraft,
  ): Promise<EmailTemplate> {
    this.calls.push(`saveEmailTemplate:${key}`);
    if (this.emailTemplateSaveError) throw this.emailTemplateSaveError;
    const current = this.emailTemplate(key);
    const subject = draft.subject.trim();
    const body = draft.body.trim();
    const saved = {
      ...current,
      subject,
      body,
      edited: subject !== current.defaultSubject || body !== current.defaultBody,
    };
    this.emailTemplates = this.emailTemplates.map((t) => (t.key === key ? saved : t));
    return { ...saved };
  }

  async resetEmailTemplate(key: string): Promise<EmailTemplate> {
    this.calls.push(`resetEmailTemplate:${key}`);
    const current = this.emailTemplate(key);
    const reset = {
      ...current,
      subject: current.defaultSubject,
      body: current.defaultBody,
      edited: false,
    };
    this.emailTemplates = this.emailTemplates.map((t) => (t.key === key ? reset : t));
    return { ...reset };
  }

  private sampleFill(text: string, dueStatus = "3 days overdue"): string {
    const values: Record<string, string> = {
      greeting: "",
      signOff: "Thanks,\nInitech",
      firstName: "Pat",
      companyName: this.company.name,
      invoiceNumber: "1001",
      dueStatus,
      dueSummary: "Invoice 1001 was due 2026-12-02 \u2014 3 days ago.",
      payLink: "[link created when sent]",
      subject: "",
    };
    return text
      .replace(/\$\{\s*(\w+)\s*\}/g, (_, name: string) => values[name] ?? "")
      .replace(/\n{3,}/g, "\n\n")
      .trim();
  }

  async previewEmailTemplate(
    key: string,
    draft: EmailTemplateDraft,
  ): Promise<EmailPreview> {
    this.calls.push(`previewEmailTemplate:${key}:${JSON.stringify(draft)}`);
    if (this.emailPreviewGate) await this.emailPreviewGate;
    if (this.emailTemplatePreviewError) throw this.emailTemplatePreviewError;
    this.emailTemplate(key);
    const stages: [string | undefined, string][] =
      key === "reminder"
        ? [
            ["3 days before the due date", "due in 3 days"],
            ["3 days overdue", "3 days overdue"],
          ]
        : [[undefined, "3 days overdue"]];
    return {
      emails: stages.map(([label, dueStatus]) => ({
        ...(label ? { label } : {}),
        role: "client" as const,
        to: "Pat Example <pat@cedar.example>",
        cc: [],
        subject: this.sampleFill(draft.subject, dueStatus),
        body: this.sampleFill(draft.body, dueStatus),
        attachments: [],
      })),
      linkPlaceholders: ["[link created when sent]"],
    };
  }

  async sendEmailTemplateTest(
    key: string,
    draft: EmailTemplateDraft,
  ): Promise<EmailTemplateTestResult> {
    this.calls.push(`sendEmailTemplateTest:${key}`);
    if (this.emailTemplateTestError) throw this.emailTemplateTestError;
    const preview = await this.previewEmailTemplate(key, draft);
    const email = {
      ...preview.emails[preview.emails.length - 1]!,
      to: this.operatorEmail,
      subject: `[Test] ${preview.emails[0]!.subject}`,
    };
    this.sentTests.push({ key, to: this.operatorEmail, draft });
    return { sentTo: this.operatorEmail, email };
  }

  async setDataDir(path: string): Promise<StatusResponse> {
    this.calls.push("setDataDir");
    if (this.settingsError) throw this.settingsError;
    this.status = { ...this.status, dataDir: path, dataDirDisplay: path };
    return this.status;
  }

  async setPassword(
    _input: SetPasswordRequest,
  ): Promise<PasswordStateResponse> {
    this.calls.push("setPassword");
    if (this.settingsError) throw this.settingsError;
    this.status = { ...this.status, encrypted: true, locked: false };
    return { encrypted: true, locked: false };
  }

  async changePassword(
    _input: ChangePasswordRequest,
  ): Promise<PasswordStateResponse> {
    this.calls.push("changePassword");
    if (this.settingsError) throw this.settingsError;
    return { encrypted: true, locked: false };
  }

  async removePassword(
    _input: RemovePasswordRequest,
  ): Promise<PasswordStateResponse> {
    this.calls.push("removePassword");
    if (this.settingsError) throw this.settingsError;
    this.status = { ...this.status, encrypted: false, locked: false };
    return { encrypted: false, locked: false };
  }

  // -- bank sync ------------------------------------------------------------

  bankSync: BankSyncState = { configured: false, accounts: [], warnings: [] };
  bankSyncRun: BankSyncRunResult = {
    accounts: [],
    unmapped: [],
    warnings: [],
    dryRun: false,
    categorized: null,
    stillFlagged: null,
    snapshot: null,
  };
  /** Thrown by every bank-sync call but the read. */
  bankSyncError: Error | null = null;
  bankSyncLoadError: Error | null = null;

  async getBankSync(): Promise<BankSyncState> {
    this.calls.push("getBankSync");
    if (this.bankSyncLoadError) throw this.bankSyncLoadError;
    return this.bankSync;
  }

  async setupBankSync(token: string): Promise<BankSyncState> {
    this.calls.push(`setupBankSync:${token}`);
    if (this.bankSyncError) throw this.bankSyncError;
    this.bankSync = { ...this.bankSync, configured: true };
    return this.bankSync;
  }

  async refreshBankAccounts(): Promise<BankSyncState> {
    this.calls.push("refreshBankAccounts");
    if (this.bankSyncError) throw this.bankSyncError;
    return this.bankSync;
  }

  async mapBankAccount(input: BankSyncMapRequest): Promise<BankSyncState> {
    this.calls.push(`mapBankAccount:${input.key}:${input.account ?? "null"}`);
    if (this.bankSyncError) throw this.bankSyncError;
    this.bankSync = {
      ...this.bankSync,
      accounts: this.bankSync.accounts.map((a) =>
        a.key === input.key
          ? {
              ...a,
              account: input.account,
              suppliesBalance:
                input.account !== null && (input.suppliesBalance ?? true),
            }
          : a,
      ),
    };
    return this.bankSync;
  }

  async runBankSync(
    input: BankSyncRunRequest = {},
  ): Promise<BankSyncRunResult> {
    this.calls.push(`runBankSync:${input.dryRun ? "dry" : "real"}`);
    if (this.bankSyncError) throw this.bankSyncError;
    return { ...this.bankSyncRun, dryRun: input.dryRun ?? false };
  }

  // -- reconcile and undo ---------------------------------------------------
  //
  // `reconcile` really appends a record, because the server really does — it
  // stores the attempt whichever way the comparison went, and that is what the
  // screen's history refresh is showing. A fake that only returned the verdict
  // would pass even if the refresh were never wired up.

  imports: ImportListItem[] = [];
  reconciliations: ReconciliationRecord[] = [];

  /** What the ledger sums to per account name, for `reconcile` to compare against. */
  calculatedBalances: Record<string, number> = {};
  /** `account|month` pairs the server would answer with a 409. */
  readonly emptyMonths = new Set<string>();

  importsError: Error | null = null;
  deleteImportError: Error | null = null;
  reconcileError: Error | null = null;
  reconciliationsError: Error | null = null;

  private nextReconciliationId = 700;

  async getImports(): Promise<ImportListItem[]> {
    this.calls.push("getImports");
    if (this.importsError) throw this.importsError;
    return this.imports;
  }

  async deleteImport(id: number): Promise<UndoneImport> {
    this.calls.push(`deleteImport:${id}`);
    if (this.deleteImportError) throw this.deleteImportError;

    const item = this.imports.find((candidate) => candidate.id === id);
    if (!item) throw notFoundError(`No import with ID ${id}`);

    this.imports = this.imports.filter((candidate) => candidate.id !== id);
    return { id, deletedTransactions: item.transactionCount };
  }

  async reconcile(input: ReconcileRequest): Promise<ReconcileResult> {
    this.calls.push(`reconcile:${JSON.stringify(input)}`);
    if (this.reconcileError) throw this.reconcileError;
    this.assertAccountExists(input.account);

    if (this.emptyMonths.has(`${input.account}|${input.month}`)) {
      throw conflictError("no_transactions", {
        message: `No transactions for ${input.account} in ${input.month}`,
        account: input.account,
        month: input.month,
      });
    }

    const calculatedBalance = this.calculatedBalances[input.account] ?? 0;
    const difference = Math.abs(calculatedBalance - input.statementBalance);
    const isReconciled = difference < 0.01;
    // The server rounds the reported discrepancy to cents; the verdict is
    // taken on the unrounded difference, which is why both appear here.
    const discrepancy = Math.round(difference * 100) / 100;

    this.reconciliations = [
      {
        id: this.nextReconciliationId++,
        accountId: this.accounts.find((a) => a.name === input.account)?.id ?? 0,
        accountName: input.account,
        month: input.month,
        statementBalance: input.statementBalance,
        calculatedBalance,
        isReconciled,
        reconciledAt: isReconciled ? "2025-03-01 12:00:00" : null,
        notes: null,
      },
      ...this.reconciliations,
    ];

    return {
      isReconciled,
      statementBalance: input.statementBalance,
      calculatedBalance,
      discrepancy,
    };
  }

  async getReconciliations(
    options: ReconciliationParams = {},
  ): Promise<ReconciliationRecord[]> {
    const search = new URLSearchParams();
    if (options.account !== undefined) search.set("account", options.account);
    this.calls.push(`getReconciliations:${search.toString()}`);
    if (this.reconciliationsError) throw this.reconciliationsError;

    if (options.account !== undefined)
      this.assertAccountExists(options.account);
    const rows =
      options.account === undefined
        ? this.reconciliations
        : this.reconciliations.filter(
            (row) => row.accountName === options.account,
          );
    return [...rows].sort(
      (a, b) => b.month.localeCompare(a.month) || b.id - a.id,
    );
  }

  /** The server's `ensure_account_exists`: a wrong question, not an empty answer. */
  private assertAccountExists(name: string): void {
    // An empty fixture means the test did not care about accounts, so the
    // guard stays out of its way rather than 404-ing every call.
    if (this.accounts.length === 0) return;
    if (this.accounts.some((account) => account.name === name)) return;
    throw notFoundError(`Unknown account: ${name}`);
  }

  // -- invoicing ------------------------------------------------------------
  //
  // The list and the details are separate fixtures because the screens fetch
  // them separately, and a mutation has to be observable as *both* a write and
  // the refetch that follows it. Only the guardrails the screens render are
  // modelled here — a duplicate name, a blocked client delete, and whatever a
  // test primes into the matching `*Error` — because reimplementing the data
  // layer's rules in a double would mean two places for them to be wrong.

  clients: Client[] = [];
  clientDetails: Record<number, ClientDetail> = {};
  /**
   * Contacts per client. Kept beside `clients` rather than folded into
   * `clientDetails`, so a test can prime a list without writing out a whole
   * detail — and so a client seeded with only an `email` still answers the one
   * contact the projection implies.
   */
  clientContacts: Record<number, ClientContact[]> = {};
  invoices: InvoiceListRow[] = [];
  invoiceDetails: Record<number, InvoiceDetail> = {};
  aging: AgingReport = EMPTY_AGING;
  nextInvoiceNumber = 1253;
  sendResult: SendResult | null = null;
  /** Configuration warnings a successful send comes back with. */
  sendConfigWarnings: string[] = [];
  /** What a send went ahead despite — a logo that could not be published. */
  sendWarnings: string[] = [];
  syncResult: SyncResult = { recorded: 0, invoicesChecked: 0, failures: [] };

  /** Names a create or rename would collide with, as `add_client` sees them. */
  readonly takenClientNames = new Set<string>();
  /** How many invoices bill each client, for the `has_invoices` block. */
  readonly clientInvoiceCounts: Record<number, number> = {};

  clientsError: Error | null = null;
  clientError: Error | null = null;
  createClientError: Error | null = null;
  updateClientError: Error | null = null;
  deleteClientError: Error | null = null;
  archiveClientError: Error | null = null;

  invoicesError: Error | null = null;
  invoiceError: Error | null = null;
  agingError: Error | null = null;
  nextNumberError: Error | null = null;
  createInvoiceError: Error | null = null;
  updateInvoiceError: Error | null = null;
  duplicateInvoiceError: Error | null = null;
  voidInvoiceError: Error | null = null;
  deleteInvoiceError: Error | null = null;
  /** What a void could not take down, as the route reports it. */
  voidTeardown: { paymentLinkUrl?: string; teardownWarnings?: string[] } = {};
  /** What `voidRecipients` answers, and what a void reports it emailed. */
  voidAudience: VoidRecipients = {
    recipients: [],
    guessed: false,
    nobody: "Nobody will be emailed: it was never sent.",
    opening: "Hi <their first name>,",
    cautions: [],
  };
  /** What `withdrawRecipients` answers, and what a withdrawal reports it emailed. */
  withdrawAudience: WithdrawRecipients = {
    recipients: [],
    nobody: "Nobody will be emailed: it was never sent.",
    opening: "Hi <their first name>,",
  };
  /** Refusals the next withdrawals throw, one each, before `withdrawDocumentError`. */
  withdrawDocumentRefusals: Error[] = [];
  /** Overrides the emails report a void or withdrawal answers. */
  cancelEmails: CancellationEmails | null = null;
  /** The body of each void and withdrawal, in order. */
  cancelRequests: CancelRequest[] = [];

  private emailsFor(recipients: VoidRecipients['recipients'], input: CancelRequest): CancellationEmails {
    if (this.cancelEmails) return this.cancelEmails;
    if (input.email === false) return { emailed: [], notEmailed: [], skipped: true, notes: [] };
    return { emailed: recipients, notEmailed: [], skipped: false, notes: [] };
  }

  async voidRecipients(number: number): Promise<VoidRecipients> {
    this.calls.push(`voidRecipients:${number}`);
    return this.voidAudience;
  }

  async withdrawRecipients(id: number): Promise<WithdrawRecipients> {
    this.calls.push(`withdrawRecipients:${id}`);
    return this.withdrawAudience;
  }
  /** What the republish behind a payment could not do, as the route reports it. */
  payRepublish: { republishWarnings?: string[] } = {};
  payInvoiceError: Error | null = null;
  setInvoiceRemindersError: Error | null = null;
  previewHtmlError: Error | null = null;
  sendInvoiceError: Error | null = null;
  syncError: Error | null = null;

  private nextClientId = 900;

  async getClients(includeArchived = false): Promise<Client[]> {
    this.calls.push(includeArchived ? "getClients:all" : "getClients");
    if (this.clientsError) throw this.clientsError;
    return [...this.clients]
      .filter((client) => includeArchived || client.archivedAt === null)
      .sort((a, b) => a.name.localeCompare(b.name));
  }

  async archiveClient(id: number): Promise<Client> {
    this.calls.push(`archiveClient:${id}`);
    if (this.archiveClientError) throw this.archiveClientError;
    return this.setArchived(id, "2026-08-11");
  }

  async unarchiveClient(id: number): Promise<Client> {
    this.calls.push(`unarchiveClient:${id}`);
    if (this.archiveClientError) throw this.archiveClientError;
    return this.setArchived(id, null);
  }

  private setArchived(id: number, archivedAt: string | null): Client {
    const current = this.clients.find((candidate) => candidate.id === id);
    if (!current) throw notFoundError(`No client with ID ${id}`);
    const updated: Client = { ...current, archivedAt };
    this.clients = this.clients.map((c) => (c.id === id ? updated : c));
    return updated;
  }

  async getClient(id: number): Promise<ClientDetail> {
    this.calls.push(`getClient:${id}`);
    if (this.clientError) throw this.clientError;
    const detail = this.clientDetails[id] ?? this.syntheticDetail(id);
    if (!detail) throw notFoundError(`No client with ID ${id}`);
    return detail;
  }

  /** The detail the server would build from the rows this fake holds. */
  private syntheticDetail(id: number): ClientDetail | undefined {
    const client = this.clients.find((candidate) => candidate.id === id);
    if (!client) return undefined;
    return {
      ...client,
      contacts: this.contactsOf(id),
      invoices: [],
      outstanding: 0,
    };
  }

  /**
   * A client seeded with only an `email` has exactly one billing contact
   * carrying it and nothing else — which is what the server's projection
   * means, and all it can mean. Nothing here invents a name or a title the
   * real detail route would not answer.
   */
  private contactsOf(id: number): ClientContact[] {
    const primed = this.clientContacts[id];
    if (primed) return primed;
    const client = this.clients.find((candidate) => candidate.id === id);
    if (!client?.email) return [];
    return [
      {
        id: id * 100,
        clientId: id,
        email: client.email,
        name: null,
        title: null,
        isBilling: true,
        position: 0,
      },
    ];
  }

  /** Store a whole list and project its billing address onto the client row. */
  private writeContacts(id: number, contacts: NewContact[]): void {
    const billingIndex = Math.max(
      contacts.findIndex((contact) => contact.isBilling),
      0,
    );
    this.clientContacts[id] = contacts.map((contact, index) => ({
      id: id * 100 + index,
      clientId: id,
      email: contact.email,
      name: contact.name ?? null,
      title: contact.title ?? null,
      isBilling: index === billingIndex,
      position: index,
    }));
    const email =
      this.clientContacts[id].find((c) => c.isBilling)?.email ?? null;
    this.clients = this.clients.map((c) => (c.id === id ? { ...c, email } : c));
  }

  async createClient(input: NewClientRequest): Promise<Client> {
    this.calls.push(`createClient:${input.name}`);
    if (this.createClientError) throw this.createClientError;
    this.assertNameFree(input.name);

    const created: Client = {
      id: this.nextClientId++,
      name: input.name,
      email: input.email ?? null,
      billingAddress: input.billingAddress ?? null,
      notes: input.notes ?? null,
      archivedAt: null,
    };
    this.clients = [...this.clients, created];
    if (input.contacts) this.writeContacts(created.id, input.contacts);
    return this.clients.find((c) => c.id === created.id) ?? created;
  }

  async updateClient(id: number, input: ClientPatch): Promise<Client> {
    this.calls.push(`updateClient:${id}:${JSON.stringify(input)}`);
    if (this.updateClientError) throw this.updateClientError;

    const current = this.clients.find((candidate) => candidate.id === id);
    if (!current) throw notFoundError(`No client with ID ${id}`);
    if (input.name !== undefined && input.name !== current.name) {
      this.assertNameFree(input.name);
    }

    const updated: Client = {
      ...current,
      ...(input.name === undefined ? {} : { name: input.name }),
      ...(input.email === undefined ? {} : { email: input.email }),
      ...(input.billingAddress === undefined
        ? {}
        : { billingAddress: input.billingAddress }),
      ...(input.notes === undefined ? {} : { notes: input.notes }),
    };
    this.clients = this.clients.map((c) => (c.id === id ? updated : c));
    if (input.contacts) this.writeContacts(id, input.contacts);
    return this.clients.find((c) => c.id === id) ?? updated;
  }

  async deleteClient(id: number): Promise<Deleted> {
    this.calls.push(`deleteClient:${id}`);
    if (this.deleteClientError) throw this.deleteClientError;

    const count = this.clientInvoiceCounts[id] ?? 0;
    if (count > 0) {
      throw conflictError("has_invoices", {
        message: `Cannot delete: client has ${count} invoices`,
        count,
      });
    }
    if (!this.clients.some((candidate) => candidate.id === id)) {
      throw notFoundError(`No client with ID ${id}`);
    }
    this.clients = this.clients.filter((candidate) => candidate.id !== id);
    return { id, deleted: true };
  }

  private assertNameFree(name: string): void {
    if (!this.takenClientNames.has(name)) return;
    throw conflictError("duplicate_name", {
      message: `A client named "${name}" already exists`,
      name,
    });
  }

  async getInvoices(params: InvoiceListParams = {}): Promise<InvoiceListRow[]> {
    const search = new URLSearchParams();
    if (params.status !== undefined) search.set("status", params.status);
    if (params.clientId !== undefined)
      search.set("clientId", String(params.clientId));
    this.calls.push(`getInvoices:${search.toString()}`);
    if (this.invoicesError) throw this.invoicesError;

    const open = new Set(["sent", "partial", "overdue"]);
    return this.invoices.filter((row) => {
      if (params.clientId !== undefined && row.clientId !== params.clientId)
        return false;
      if (params.status === undefined) return true;
      if (params.status === "open") return open.has(row.status);
      return row.status === params.status;
    });
  }

  async getInvoice(number: number): Promise<InvoiceDetail> {
    this.calls.push(`getInvoice:${number}`);
    if (this.invoiceError) throw this.invoiceError;
    return this.detail(number);
  }

  async getAging(params: AgingParams = {}): Promise<AgingReport> {
    this.calls.push(`getAging:${params.asOf ?? ""}`);
    if (this.agingError) throw this.agingError;
    return this.aging;
  }

  async getNextInvoiceNumber(): Promise<NextInvoiceNumber> {
    this.calls.push("getNextInvoiceNumber");
    if (this.nextNumberError) throw this.nextNumberError;
    return { number: this.nextInvoiceNumber };
  }

  async createInvoice(input: NewInvoiceRequest): Promise<InvoiceDetail> {
    this.calls.push(`createInvoice:${JSON.stringify(input)}`);
    if (this.createInvoiceError) throw this.createInvoiceError;

    const number = this.nextInvoiceNumber++;
    const total = input.items.reduce(
      (sum, item) => sum + item.quantity * item.unitAmount,
      0,
    );
    const client = this.clients.find((c) => c.id === input.clientId);
    if (!client) throw notFoundError(`No client with ID ${input.clientId}`);

    const created: InvoiceDetail = {
      id: number,
      number,
      clientId: input.clientId,
      status: "draft",
      currency: input.currency ?? "USD",
      issueDate: input.issueDate,
      dueDate: input.dueDate ?? null,
      subtotal: total,
      tax: 0,
      total,
      notes: input.notes ?? null,
      terms: input.terms ?? null,
      stripePaymentLinkId: null,
      stripePaymentLinkUrl: null,
      publishedAt: null,
      voidedAt: null,
      client,
      items: input.items.map((item, index) => ({
        id: index + 1,
        invoiceId: number,
        description: item.description,
        quantity: item.quantity,
        unitAmount: item.unitAmount,
        lineTotal: item.quantity * item.unitAmount,
        position: index,
      })),
      payments: [],
      paid: 0,
      balance: total,
      publicUrl: null,
      canEdit: true,
      canSend: client.email !== null,
      canVoid: true,
      canPay: true,
      canDelete: true,
      asOf: "2026-03-15",
      deleteBlocked: null,
      emailGreeting: null,
      reminders: {
        enabled: true,
        globalEnabled: false,
        history: [],
        pending: [],
        then: null,
        stopped: "draft",
      },
    };
    this.invoiceDetails[number] = created;
    return created;
  }

  async updateInvoice(
    number: number,
    input: InvoicePatch,
  ): Promise<InvoiceDetail> {
    this.calls.push(`updateInvoice:${number}:${JSON.stringify(input)}`);
    if (this.updateInvoiceError) throw this.updateInvoiceError;

    const current = this.detail(number);
    const items = input.items ?? current.items;
    const total = items.reduce(
      (sum, item) => sum + item.quantity * item.unitAmount,
      0,
    );
    const updated: InvoiceDetail = {
      ...current,
      ...(input.issueDate === undefined ? {} : { issueDate: input.issueDate }),
      ...(input.dueDate === undefined ? {} : { dueDate: input.dueDate }),
      ...(input.currency === undefined ? {} : { currency: input.currency }),
      ...(input.notes === undefined ? {} : { notes: input.notes }),
      ...(input.terms === undefined ? {} : { terms: input.terms }),
      items: items.map((item, index) => ({
        id: index + 1,
        invoiceId: current.id,
        description: item.description,
        quantity: item.quantity,
        unitAmount: item.unitAmount,
        lineTotal: item.quantity * item.unitAmount,
        position: index,
      })),
      subtotal: total,
      total,
      balance: total - current.paid,
    };
    this.invoiceDetails[number] = updated;
    return updated;
  }

  async voidInvoice(number: number, input: CancelRequest = {}): Promise<VoidResult> {
    this.calls.push(`voidInvoice:${number}`);
    this.cancelRequests.push(input);
    if (this.voidInvoiceError) throw this.voidInvoiceError;

    const updated: InvoiceDetail = {
      ...this.detail(number),
      status: "void",
      voidedAt: "2026-03-15",
      canEdit: false,
      canSend: false,
      canVoid: false,
      canPay: false,
      canDelete: false,
      deleteBlocked: {
        reason: "not_deletable",
        message:
          "Cannot delete: invoice has been sent, paid or voided — only an unsent draft with no payments can be deleted",
      },
    };
    this.invoiceDetails[number] = updated;
    return {
      ...updated,
      ...this.voidTeardown,
      emails: this.emailsFor(this.voidAudience.recipients, input),
    };
  }

  async duplicateInvoice(number: number): Promise<InvoiceDetail> {
    this.calls.push(`duplicateInvoice:${number}`);
    if (this.duplicateInvoiceError) throw this.duplicateInvoiceError;

    const source = this.detail(number);
    const created: InvoiceDetail = {
      ...source,
      id: this.nextInvoiceNumber,
      number: this.nextInvoiceNumber,
      status: "draft",
      publishedAt: null,
      voidedAt: null,
      stripePaymentLinkId: null,
      stripePaymentLinkUrl: null,
      publicUrl: null,
      payments: [],
      paid: 0,
      balance: source.total,
      canEdit: true,
      canSend: source.client?.email != null && source.total > 0,
      canVoid: true,
      canPay: true,
      canDelete: true,
      deleteBlocked: null,
    };
    this.nextInvoiceNumber += 1;
    this.invoiceDetails[created.number] = created;
    return created;
  }

  async deleteInvoice(number: number): Promise<Deleted> {
    this.calls.push(`deleteInvoice:${number}`);
    if (this.deleteInvoiceError) throw this.deleteInvoiceError;

    const detail = this.detail(number);
    if (detail.deleteBlocked?.reason === "from_schedule") {
      throw conflictError("from_schedule", {
        message: detail.deleteBlocked.message,
        status: detail.status,
        canVoid: detail.canVoid,
      });
    }
    if (!detail.canDelete) {
      // The shape the route sends: the code and the sentence are the data
      // layer's, plus the two facts the sentence branches on.
      throw conflictError("not_deletable", {
        message:
          "Cannot delete: invoice has been sent, paid or voided — only an unsent draft with no payments can be deleted",
        status: detail.status,
        canVoid: detail.canVoid,
      });
    }
    delete this.invoiceDetails[number];
    this.invoices = this.invoices.filter((row) => row.number !== number);
    return { id: detail.id, deleted: true };
  }

  /**
   * The switch as the route settles it: off stops the invoice and empties
   * `pending`; on clears that stop and leaves the rest of the state alone.
   */
  async setInvoiceReminders(
    number: number,
    enabled: boolean,
  ): Promise<InvoiceDetail> {
    this.calls.push(`setInvoiceReminders:${number}:${enabled}`);
    if (this.setInvoiceRemindersError) throw this.setInvoiceRemindersError;

    const current = this.detail(number);
    const reminders = current.reminders;
    const updated: InvoiceDetail = {
      ...current,
      reminders: enabled
        ? {
            ...reminders,
            enabled: true,
            stopped: reminders.stopped === "invoice_off" ? null : reminders.stopped,
          }
        : { ...reminders, enabled: false, pending: [], then: null, stopped: "invoice_off" },
    };
    this.invoiceDetails[number] = updated;
    return updated;
  }

  async payInvoice(
    number: number,
    input: PayInvoiceRequest,
  ): Promise<PayResult> {
    this.calls.push(`payInvoice:${number}:${JSON.stringify(input)}`);
    if (this.payInvoiceError) throw this.payInvoiceError;

    const current = this.detail(number);
    const amount = input.amount ?? current.balance;
    const paid = current.paid + amount;
    const balance = current.total - paid;
    const updated: InvoiceDetail = {
      ...current,
      paid,
      balance,
      status: balance <= 0.005 ? "paid" : "partial",
      canPay: balance > 0.005,
      payments: [
        ...current.payments,
        {
          id: current.payments.length + 1,
          invoiceId: current.id,
          amount,
          paidDate: input.date,
          method: input.method ?? "direct_deposit",
          stripeCheckoutSessionId: null,
        },
      ],
    };
    this.invoiceDetails[number] = updated;
    return { ...updated, ...this.payRepublish };
  }

  async sendInvoice(
    number: number,
    options: EmailGreetingOption = {},
  ): Promise<SendResult> {
    this.calls.push(
      options.greeting === undefined
        ? `sendInvoice:${number}`
        : `sendInvoice:${number}:${JSON.stringify(options)}`,
    );
    if (this.sendInvoiceError) throw this.sendInvoiceError;
    if (this.sendResult) return this.sendResult;

    const sent: InvoiceDetail = {
      ...this.detail(number),
      emailGreeting:
        resolveGreeting(options.greeting, this.company.invoiceEmailGreeting) ||
        null,
      status: "sent",
      publishedAt: "2026-03-15 09:00:00",
      canEdit: false,
      publicUrl: `https://billing.example.test/i/token${number}/index.html`,
    };
    this.invoiceDetails[number] = sent;
    return {
      invoice: sent,
      publicUrl: sent.publicUrl ?? "",
      paymentLinkUrl: "https://buy.stripe.test/link",
      steps: [
        { step: "config", outcome: "ok" },
        { step: "load", outcome: "ok" },
        { step: "precheck", outcome: "ok" },
        { step: "payment_link", outcome: "ok" },
        { step: "render", outcome: "ok" },
        { step: "publish", outcome: "ok" },
        { step: "email", outcome: "ok" },
        { step: "record", outcome: "ok" },
      ],
      configWarnings: this.sendConfigWarnings,
      warnings: this.sendWarnings,
    };
  }

  async syncInvoices(): Promise<SyncResult> {
    this.calls.push("syncInvoices");
    if (this.syncError) throw this.syncError;
    return this.syncResult;
  }

  invoicePreviewUrl(number: number, format: "html" | "pdf"): string {
    return `/preview/${number}.${format}`;
  }

  invoicePreviewTarget(number: number): ExportTarget {
    return { kind: "href", href: this.invoicePreviewUrl(number, "pdf") };
  }

  /** Thrown by both email-preview calls. */
  emailPreviewError: Error | null = null;
  /** When set, both email-preview calls wait for it, so a test can see the loading state. */
  emailPreviewGate: Promise<void> | null = null;

  async invoiceEmailPreview(
    number: number,
    options: EmailGreetingOption = {},
  ): Promise<EmailPreview> {
    this.calls.push(`invoiceEmailPreview:${number}:${JSON.stringify(options)}`);
    if (this.emailPreviewGate) await this.emailPreviewGate;
    if (this.emailPreviewError) throw this.emailPreviewError;
    const detail = this.detail(number);
    const company = this.company.name;
    const greeting = resolveGreeting(
      options.greeting,
      this.company.invoiceEmailGreeting,
    );
    const subject = `Invoice #${number} from ${company}`;
    const recap = `${subject} for ${detail.currency} ${detail.total.toFixed(2)}${
      detail.dueDate ? `, due ${detail.dueDate}` : ""
    }.`;
    const body = [
      fillGreeting(greeting, {
        firstName: detail.client.name.split(/\s+/)[0] ?? "",
        fullName: detail.client.name,
        clientName: detail.client.name,
        companyName: company,
        invoiceNumber: String(number),
        amountDue: `${detail.currency} ${detail.total.toFixed(2)}`,
        dueDate: detail.dueDate ?? "",
      }),
      recap,
      `View and pay online: ${INVOICE_PAY_PLACEHOLDER}`,
      "The invoice PDF is attached.",
      `Thank you,\n${company}`,
    ]
      .filter((block) => block !== "")
      .join("\n\n");
    return {
      emails: [
        {
          role: "client",
          to: `${detail.client.name} <${detail.client.email ?? ""}>`,
          subject,
          body,
          cc: [],
          attachments: ['invoice.pdf'],
        },
      ],
      linkPlaceholders: [INVOICE_PAY_PLACEHOLDER],
    };
  }

  async invoicePreviewHtml(number: number): Promise<string> {
    this.calls.push(`invoicePreviewHtml:${number}`);
    if (this.previewHtmlError) throw this.previewHtmlError;
    return `<h1>Invoice #${number}</h1>`;
  }

  private detail(number: number): InvoiceDetail {
    const detail = this.invoiceDetails[number];
    if (!detail) throw notFoundError(`No invoice #${number}`);
    return detail;
  }

  // -- documents ------------------------------------------------------------
  //
  // The transitions are modelled — send, request changes, revise, accept,
  // countersign, decline, withdraw — so a screen test can walk a document
  // through its whole life and see each refetch answer the new status.

  documents: DocumentListRow[] = [];
  documentDetails: Record<number, DocumentDetail> = {};
  documentKinds: DocumentKind[] = DEFAULT_DOCUMENT_KINDS;
  /** Configuration warnings a successful document send comes back with. */
  documentSendConfigWarnings: string[] = [];
  /** What every document action went ahead despite. */
  documentWarnings: string[] = [];
  documentSyncResult: DocumentSyncResult = {
    documentsChecked: 0,
    recorded: 0,
    lines: [],
    failures: [],
  };

  documentsError: Error | null = null;
  documentError: Error | null = null;
  documentKindsError: Error | null = null;
  createDocumentError: Error | null = null;
  updateDocumentError: Error | null = null;
  sendDocumentError: Error | null = null;
  /** The send commits, but the server's reload of the document fails. */
  sendDocumentReloadFails = false;
  reviseDocumentError: Error | null = null;
  replaceDocumentPdfError: Error | null = null;
  acceptDocumentError: Error | null = null;
  requestDocumentChangesError: Error | null = null;
  declineDocumentError: Error | null = null;
  countersignDocumentError: Error | null = null;
  withdrawDocumentError: Error | null = null;
  republishSigningRecordError: Error | null = null;
  signingRecordPublished = true;
  syncDocumentsError: Error | null = null;
  documentPreviewHtmlError: Error | null = null;
  executedCopyError: Error | null = null;

  private nextDocumentId = 700;
  private nextDocumentRowId = 1;

  async getDocuments(
    params: DocumentListParams = {},
  ): Promise<DocumentListRow[]> {
    const search = new URLSearchParams();
    if (params.clientId !== undefined)
      search.set("clientId", String(params.clientId));
    if (params.status !== undefined) search.set("status", params.status);
    if (params.kind !== undefined) search.set("kind", params.kind);
    this.calls.push(`getDocuments:${search.toString()}`);
    if (this.documentsError) throw this.documentsError;
    return this.documents.filter(
      (row) =>
        (params.clientId === undefined || row.clientId === params.clientId) &&
        (params.status === undefined || row.status === params.status) &&
        (params.kind === undefined ||
          row.kind.toLowerCase() === params.kind.toLowerCase()),
    );
  }

  async getDocument(id: number): Promise<DocumentDetail> {
    this.calls.push(`getDocument:${id}`);
    if (this.documentError) throw this.documentError;
    return this.document(id);
  }

  async getDocumentKinds(includeInactive = false): Promise<DocumentKind[]> {
    this.calls.push("getDocumentKinds");
    if (this.documentKindsError) throw this.documentKindsError;
    return this.documentKinds.filter((kind) => includeInactive || kind.active);
  }

  async reactivateDocumentKind(id: number): Promise<DocumentKind> {
    this.calls.push(`reactivateDocumentKind:${id}`);
    const kind = this.documentKinds.find((k) => k.id === id);
    if (!kind) throw notFoundError(`Document kind not found: id ${id}`);
    if (kind.active) {
      throw conflictError("already_active", {
        message: "That document kind is already active.",
      });
    }
    const updated: DocumentKind = { ...kind, active: true };
    this.documentKinds = this.documentKinds.map((k) =>
      k.id === id ? updated : k,
    );
    return updated;
  }

  async createDocument(input: NewDocumentRequest): Promise<DocumentDetail> {
    this.calls.push(
      `createDocument:${JSON.stringify({
        clientId: input.clientId,
        kind: input.kind,
        title: input.title,
        file: input.file.name,
      })}`,
    );
    if (this.createDocumentError) throw this.createDocumentError;

    const client = this.clients.find((c) => c.id === input.clientId);
    if (!client) throw notFoundError(`No client with ID ${input.clientId}`);
    const kind = this.activeKind(input.kind);
    const id = this.nextDocumentId++;
    const created: DocumentDetail = {
      id,
      clientId: client.id,
      kindId: kind.id,
      kind: kind.name,
      title: input.title,
      declinedAt: null,
      declineNote: null,
      withdrawnAt: null,
      createdAt: FAKE_DOCUMENT_DAY,
      updatedAt: FAKE_DOCUMENT_DAY,
      status: "draft",
      clientName: client.name,
      versions: [this.newVersion(id, 1)],
      ...documentFlags("draft"),
    };
    this.documentDetails[id] = created;
    this.documents = [this.listRow(created), ...this.documents];
    return created;
  }

  async updateDocument(
    id: number,
    input: DocumentPatch,
  ): Promise<DocumentDetail> {
    this.calls.push(`updateDocument:${id}:${JSON.stringify(input)}`);
    if (this.updateDocumentError) throw this.updateDocumentError;
    const kind =
      input.kind === undefined ? undefined : this.activeKind(input.kind);
    return this.transition(id, "edit", (current) => ({
      ...current,
      ...(input.title === undefined ? {} : { title: input.title }),
      ...(kind === undefined ? {} : { kind: kind.name, kindId: kind.id }),
    }));
  }

  async sendDocument(
    id: number,
    input: DocumentSendRequest,
  ): Promise<DocumentSendResult> {
    this.calls.push(`sendDocument:${id}:${JSON.stringify(input)}`);
    if (this.sendDocumentError) throw this.sendDocumentError;

    const recipients = [
      { ...input.signer, role: "signer" as const },
      ...input.collaborators.map((c) => ({
        ...c,
        role: "collaborator" as const,
      })),
    ];
    const greeting = resolveGreeting(
      input.greeting,
      this.company.documentEmailGreeting,
    );
    const document = this.transition(id, "send", (current) =>
      this.withLatest(current, "sent", (version) => ({
        ...version,
        sentAt: FAKE_DOCUMENT_DAY,
        emailGreeting: greeting || null,
        recipients: recipients.map((recipient, position) => ({
          id: this.nextDocumentRowId++,
          versionId: version.id,
          role: recipient.role,
          name: recipient.name,
          email: recipient.email,
          position,
          pageUrl: `https://docs.example.test/d/doc${id}/r${position}/index.html`,
        })),
      })),
    );
    const sent = document.versions[document.versions.length - 1];
    const reloadWarning =
      "Warning: that went through, but Nigel could not reload the document (Database error: database is locked); refresh to see it.";
    return {
      document: this.sendDocumentReloadFails ? null : document,
      steps: DOCUMENT_SEND_STEPS.map((step) => ({
        step,
        outcome: "ok" as const,
      })),
      links: sent.recipients.map((recipient) => ({
        role: recipient.role,
        name: recipient.name,
        email: recipient.email,
        url: recipient.pageUrl ?? "",
      })),
      configWarnings: this.documentSendConfigWarnings,
      warnings: this.sendDocumentReloadFails
        ? [...this.documentWarnings, reloadWarning]
        : this.documentWarnings,
    };
  }

  async documentEmailPreview(
    id: number,
    input: DocumentEmailPreviewRequest,
  ): Promise<EmailPreview> {
    this.calls.push(`documentEmailPreview:${id}:${JSON.stringify(input)}`);
    if (this.emailPreviewGate) await this.emailPreviewGate;
    if (this.emailPreviewError) throw this.emailPreviewError;
    const detail = this.document(id);
    const company = this.company.name;
    const greeting = resolveGreeting(
      input.greeting,
      this.company.documentEmailGreeting,
    );
    const latest = detail.versions[detail.versions.length - 1];
    const billing = (this.clientContacts[detail.clientId] ?? []).find(
      (contact) => contact.isBilling,
    );
    const signer = input.signer ?? {
      name: billing?.name ?? detail.clientName,
      email: billing?.email ?? "",
    };
    const subject = `${detail.kind}: ${detail.title} from ${company}`;
    const attachment = `${detail.title.replace(/[^A-Za-z0-9]+/g, "-")}-v${latest?.number ?? 1}.pdf`;
    const email = (
      role: "signer" | "collaborator",
      recipient: { name: string; email: string },
    ): EmailPreviewMessage => ({
      role,
      to: `${recipient.name} <${recipient.email}>`,
      subject,
      body: [
        fillGreeting(greeting, {
          firstName: recipient.name.split(/\s+/)[0] ?? "",
          fullName: recipient.name,
          clientName: detail.clientName,
          companyName: company,
          documentTitle: detail.title,
        }) || `Hello ${recipient.name},`,
        role === "signer"
          ? `${company} has sent you \u201c${detail.title}\u201d to review and accept.`
          : `${company} has shared \u201c${detail.title}\u201d with you for review.`,
        `Your personal link: ${DOCUMENT_LINK_PLACEHOLDER}`,
        "The PDF is attached.",
        `Thank you,\n${company}`,
      ]
        .filter((block) => block !== "")
        .join("\n\n"),
      cc: [],
      attachments: [attachment],
    });
    return {
      emails: [
        email("signer", signer),
        ...(input.collaborators ?? []).map((c) => email("collaborator", c)),
      ],
      linkPlaceholders: [DOCUMENT_LINK_PLACEHOLDER],
    };
  }

  async replaceDocumentPdf(id: number, file: File): Promise<DocumentDetail> {
    this.calls.push(`replaceDocumentPdf:${id}:${file.name}`);
    if (this.replaceDocumentPdfError) throw this.replaceDocumentPdfError;
    return this.transition(id, "replace", (current) => {
      const latest = current.versions[current.versions.length - 1];
      const replaced: DocumentVersionDetail = {
        ...latest,
        checksum: `sha256:${String(this.nextDocumentRowId++).padStart(64, "f")}`,
      };
      return {
        ...current,
        versions: [...current.versions.slice(0, -1), replaced],
      };
    });
  }

  async reviseDocument(id: number, file: File): Promise<DocumentActionResult> {
    this.calls.push(`reviseDocument:${id}:${file.name}`);
    if (this.reviseDocumentError) throw this.reviseDocumentError;
    return this.withWarnings(
      this.transition(id, "revise", (current) => ({
        ...current,
        status: "draft",
        versions: [
          ...current.versions,
          this.newVersion(id, current.versions.length + 1),
        ],
      })),
    );
  }

  async acceptDocument(
    id: number,
    input: ManualAcceptRequest,
  ): Promise<DocumentActionResult> {
    this.calls.push(`acceptDocument:${id}:${JSON.stringify(input)}`);
    if (this.acceptDocumentError) throw this.acceptDocumentError;
    return this.withWarnings(
      this.transition(id, "accept", (current) =>
        this.withSignature(current, "accepted", "client", input),
      ),
    );
  }

  async requestDocumentChanges(
    id: number,
    input: ManualChangeRequestInput,
  ): Promise<DocumentActionResult> {
    this.calls.push(`requestDocumentChanges:${id}:${JSON.stringify(input)}`);
    if (this.requestDocumentChangesError)
      throw this.requestDocumentChangesError;
    return this.withWarnings(
      this.transition(id, "requestChanges", (current) =>
        this.withLatest(current, "changes_requested", (version) => ({
          ...version,
          changeRequests: [
            ...version.changeRequests,
            {
              id: this.nextDocumentRowId++,
              versionId: version.id,
              recipientId: null,
              name: input.name,
              email: null,
              method: "manual",
              requestedAt: input.date ?? FAKE_DOCUMENT_DAY,
              note: input.note,
              ip: null,
              userAgent: null,
              checksum: version.checksum,
            },
          ],
        })),
      ),
    );
  }

  async declineDocument(
    id: number,
    input: DeclineRequest,
  ): Promise<DocumentActionResult> {
    this.calls.push(`declineDocument:${id}:${JSON.stringify(input)}`);
    if (this.declineDocumentError) throw this.declineDocumentError;
    return this.withWarnings(
      this.transition(id, "decline", (current) => ({
        ...current,
        status: "declined",
        declinedAt: input.date ?? FAKE_DOCUMENT_DAY,
        declineNote: input.note ?? null,
      })),
    );
  }

  async countersignDocument(
    id: number,
    input: CountersignRequest,
  ): Promise<DocumentActionResult> {
    this.calls.push(`countersignDocument:${id}:${JSON.stringify(input)}`);
    if (this.countersignDocumentError) throw this.countersignDocumentError;
    return this.withWarnings(
      this.transition(id, "countersign", (current) =>
        this.withSignature(current, "executed", "countersign", input),
      ),
    );
  }

  async republishSigningRecord(id: number): Promise<SigningRecordResult> {
    this.calls.push(`republishSigningRecord:${id}`);
    if (this.republishSigningRecordError)
      throw this.republishSigningRecordError;
    return {
      ...this.withWarnings(this.document(id)),
      published: this.signingRecordPublished,
      executedCopyPublished: this.signingRecordPublished,
    };
  }

  async withdrawDocument(id: number, input: CancelRequest = {}): Promise<DocumentActionResult> {
    this.calls.push(`withdrawDocument:${id}`);
    this.cancelRequests.push(input);
    const refusal = this.withdrawDocumentRefusals.shift();
    if (refusal) throw refusal;
    if (this.withdrawDocumentError) throw this.withdrawDocumentError;
    return {
      ...this.withWarnings(
        this.transition(id, "withdraw", (current) => ({
          ...current,
          status: "withdrawn",
          withdrawnAt: FAKE_DOCUMENT_DAY,
        })),
      ),
      emails: this.emailsFor(this.withdrawAudience.recipients, input),
    };
  }

  async syncDocuments(): Promise<DocumentSyncResult> {
    this.calls.push("syncDocuments");
    if (this.syncDocumentsError) throw this.syncDocumentsError;
    return this.documentSyncResult;
  }

  documentPreviewUrl(id: number, format: "html" | "pdf"): string {
    return `/document-preview/${id}.${format}`;
  }

  documentPreviewTarget(id: number): ExportTarget {
    return { kind: "href", href: this.documentPreviewUrl(id, "pdf") };
  }

  documentSigningRecordTarget(id: number): ExportTarget {
    return { kind: "href", href: `/document-signing-record/${id}.pdf` };
  }

  documentExecutedCopyTarget(id: number): ExportTarget {
    return {
      kind: "action",
      run: async () => {
        this.calls.push(`downloadExecutedCopy:${id}`);
        if (this.executedCopyError) throw this.executedCopyError;
      },
    };
  }

  async documentPreviewHtml(id: number): Promise<string> {
    this.calls.push(`documentPreviewHtml:${id}`);
    if (this.documentPreviewHtmlError) throw this.documentPreviewHtmlError;
    return `<h1>${this.document(id).title}</h1>`;
  }

  private document(id: number): DocumentDetail {
    const detail = this.documentDetails[id];
    if (!detail) throw notFoundError(`No document #${id}`);
    return detail;
  }

  private activeKind(name: string): DocumentKind {
    const kind = this.documentKinds.find((k) => k.name === name);
    if (kind?.active) return kind;
    throw conflictError("kind_inactive", {
      message: `No active document kind named ${name}`,
    });
  }

  /**
   * Refuse an action the guard table does not allow from the current status,
   * otherwise apply it, recompute the flags and keep the list row in step.
   */
  private transition(
    id: number,
    action: DocumentAction,
    apply: (current: DocumentDetail) => DocumentDetail,
  ): DocumentDetail {
    const current = this.document(id);
    if (!documentAllows(current.status, action))
      throw documentRefusal(id, current.status);
    const next = apply(current);
    const updated: DocumentDetail = {
      ...next,
      updatedAt: FAKE_DOCUMENT_DAY,
      ...documentFlags(next.status),
    };
    this.documentDetails[id] = updated;
    const row = this.listRow(updated);
    this.documents = this.documents.map((candidate) =>
      candidate.id === id ? row : candidate,
    );
    return updated;
  }

  private withLatest(
    current: DocumentDetail,
    status: DocumentStatus,
    change: (version: DocumentVersionDetail) => DocumentVersionDetail,
  ): DocumentDetail {
    const last = current.versions.length - 1;
    return {
      ...current,
      status,
      versions: current.versions.map((version, index) =>
        index === last ? change(version) : version,
      ),
    };
  }

  private withSignature(
    current: DocumentDetail,
    status: DocumentStatus,
    role: "client" | "countersign",
    input: { name: string; date?: string },
  ): DocumentDetail {
    return this.withLatest(current, status, (version) => ({
      ...version,
      signatures: [
        ...version.signatures,
        {
          id: this.nextDocumentRowId++,
          versionId: version.id,
          recipientId: null,
          role,
          name: input.name,
          email: null,
          method: "manual",
          signedAt: input.date ?? FAKE_DOCUMENT_DAY,
          typedName: null,
          title: null,
          ip: null,
          userAgent: null,
          checksum: version.checksum,
        },
      ],
    }));
  }

  private withWarnings(document: DocumentDetail): DocumentActionResult {
    return { ...document, warnings: this.documentWarnings };
  }

  private newVersion(
    documentId: number,
    number: number,
  ): DocumentVersionDetail {
    return {
      id: this.nextDocumentRowId++,
      documentId,
      number,
      checksum: `sha256:${String(documentId * 100 + number).padStart(64, "0")}`,
      sentAt: null,
      createdAt: FAKE_DOCUMENT_DAY,
      recipients: [],
      signatures: [],
      changeRequests: [],
      fileMissing: false,
      executedChecksum: null,
      executedPublicChecksum: null,
      emailGreeting: null,
    };
  }

  private listRow(detail: DocumentDetail): DocumentListRow {
    const latest = detail.versions[detail.versions.length - 1];
    return {
      id: detail.id,
      title: detail.title,
      kind: detail.kind,
      clientId: detail.clientId,
      clientName: detail.clientName,
      status: detail.status,
      latestVersion: latest?.number ?? 0,
      sentAt: latest?.sentAt ?? null,
      updatedAt: detail.updatedAt,
    };
  }
}
