/**
 * Hand-written TypeScript mirrors of the server's serde structs.
 *
 * The Rust side is `#[serde(rename_all = "camelCase")]` throughout, so field
 * names here match the wire exactly. `docs/api.md` is the contract; every API
 * task keeps this file in step with it in the same commit.
 *
 * Export types arrive with their own task; everything else the SPA reaches for
 * is here.
 */

/** `GET /api/ping` */
export interface PingResponse {
  ok: boolean;
  version: string;
}

/**
 * Which chart of accounts the database keeps books under.
 *
 * Distinct from CSV import profiles (`CsvProfile`) — this is the business
 * versus personal split. It decides whether the K-1 worksheet is offered and
 * how the name field is labelled.
 */
export type BooksProfile = 'business' | 'personal';

/** `GET /api/status` */
export interface StatusResponse {
  initialized: boolean;
  encrypted: boolean;
  locked: boolean;
  /**
   * `local` (no users, or still locked) or `shared` (signed-in users only).
   * A desktop shell is always `local`.
   */
  mode?: 'local' | 'shared';
  companyName: string | null;
  /** Locked databases report `business` until unlocked. */
  profile: BooksProfile;
  version: string;
  /** `null` for a user below admin on a shared server. */
  dataDir: string | null;
  /** `dataDir` with the home directory written as `~`, for showing to a person. */
  dataDirDisplay: string | null;
  /**
   * How this build was distributed; `store` for an app-store build. Optional:
   * a server that does not report it is treated as a direct download.
   */
  distribution?: string;
  /** Whether this build can render PDFs. False means offer text export only. */
  pdfExport: boolean;
  /**
   * The version of a newer release, or null.
   *
   * Filled in by a background check on the server, so it is null on the first
   * status of a run even when an update does exist.
   */
  updateAvailable: string | null;
  /**
   * Which invoicing keys are set, by name. Absent while the database is
   * locked — `/api/status` is ungated, and which integrations an installation
   * has configured is not something to advertise before the gate.
   */
  invoicing?: InvoicingStatus;
  /** Which documents keys are set, by name. Absent while locked, like `invoicing`. */
  documents?: DocumentsConfigStatus;
}

/** `status.documents` — key names only, like `status.invoicing`. */
export interface DocumentsConfigStatus {
  /** Every key a document send needs is present. */
  sendConfigured: boolean;
  /** The R2 credentials and `r2_private_bucket`, which is all a sync needs. */
  syncConfigured: boolean;
  /** `document_response_url` is set, so published pages carry a response form. */
  responseForm: boolean;
  /** The unset keys a send needs. */
  missing: string[];
}

/**
 * `status.invoicing` — key names only. The values never leave the server, so
 * this says what is missing, never what anything is set to.
 */
export interface InvoicingStatus {
  /** All nine send keys are present. */
  sendConfigured: boolean;
  /** `stripe_secret_key` alone, which is all `invoice sync` needs. */
  syncConfigured: boolean;
  /** The unset keys, in `docs/invoicing.md`'s order. */
  missing: string[];
  /**
   * A configured `public_base_url` whose path does not end in `/i`, the prefix
   * Nigel writes every object under. A caution, not a refusal — an edge rewrite
   * can map that prefix onto the domain root — and the sentence carries no
   * configured value. Absent when the key is unset (that is `missing`'s job)
   * or fine.
   */
  publicBaseUrlWarning?: string;
}

/**
 * Which of `year` and `month` a report route accepts.
 *
 * Reported by the response rather than hardcoded per screen, so date controls
 * are built from what the server says it supports.
 */
export type DateGranularity = 'monthAndYear' | 'yearOnly' | 'none';

/** Every report response is wrapped with the date granularity it supports. */
export interface ReportEnvelope<T> {
  granularity: DateGranularity;
  report: T;
}

/** A category and its total, in `PnlReport`. */
export interface PnlItem {
  name: string;
  total: number;
}

/** `GET /api/reports/pnl` */
export interface PnlReport {
  income: PnlItem[];
  expenses: PnlItem[];
  totalIncome: number;
  /** Negative — expenses are stored as negative amounts. */
  totalExpenses: number;
  net: number;
}

/** One account's cash position, in `BalanceReport`. */
export interface AccountBalance {
  name: string;
  accountType: string;
  /** `asset`, `liability`, `equity`, `revenue` or `expense`. */
  class: string;
  /** The register summed with the signs the transactions were imported with. */
  balance: number;
  /**
   * The same figure stated so that more of what the class is reads positive —
   * a liability with money owed reports positive. `total` sums `balance`, not
   * this, so the two are not interchangeable.
   */
  naturalBalance: number;
}

/** `GET /api/reports/balance` */
export interface BalanceReport {
  accounts: AccountBalance[];
  total: number;
  /**
   * This year's revenue and spending, plus every transaction still waiting for
   * a category. Equity moves and transfers stay out of it.
   */
  ytdNetIncome: number;
  /** The part of `ytdNetIncome` that has no category yet. */
  uncategorizedTotal: number;
  /** How many transactions that part came from. */
  uncategorizedCount: number;
}

/** One month of cash movement, in `CashflowReport`. */
export interface CashflowMonth {
  /** `YYYY-MM`. */
  month: string;
  inflows: number;
  /** Negative — the sum of that month's negative amounts. */
  outflows: number;
  net: number;
  runningBalance: number;
}

/**
 * `GET /api/reports/cashflow`
 *
 * Only months with transactions appear; there are no zero-filled gaps.
 */
export interface CashflowReport {
  months: CashflowMonth[];
}

/** `GET /api/reports/flagged` — one transaction awaiting review. */
export interface FlaggedTransaction {
  id: number;
  date: string;
  description: string;
  amount: number;
  accountName: string;
}

/** One category's spending, in `ExpenseBreakdown`. */
export interface ExpenseItem {
  name: string;
  /** Negative, as stored. */
  total: number;
  count: number;
  /** Share of the period's spending, 0-100. */
  pct: number;
}

/** One vendor's spending, in `ExpenseBreakdown`. */
export interface VendorItem {
  vendor: string;
  total: number;
  count: number;
}

/** `GET /api/reports/expenses` */
export interface ExpenseBreakdown {
  categories: ExpenseItem[];
  total: number;
  topVendors: VendorItem[];
}

/** One category mapped to its tax line, in `TaxSummary`. */
export interface TaxItem {
  name: string;
  taxLine: string | null;
  categoryType: string;
  /** The class the summary is ordered by: earned, taken out, then spent. */
  class: string;
  total: number;
}

/** `GET /api/reports/tax` */
export interface TaxSummary {
  lineItems: TaxItem[];
}

/** A category on one 1120-S line, in the K-1 worksheet. */
export interface K1LineItem {
  formLine: string;
  categoryName: string;
  total: number;
}

/**
 * A line 19 deduction, where what is deductible can be less than what was
 * spent — meals are limited to half.
 */
export interface K1OtherDeduction {
  categoryName: string;
  total: number;
  deductible: number;
}

/** The worksheet's sanity checks. */
export interface K1Validation {
  uncategorizedCount: number;
  officerComp: number;
  distributions: number;
  /** Null when there are no distributions to compare against. */
  compDistRatio: number | null;
}

/**
 * `GET /api/reports/k1`
 *
 * `autoMapped` names income categories with no `formLine`, which fall back to
 * gross receipts. `unmapped` holds expense categories with no `formLine`: they
 * have activity but no line to sit on, so they are excluded from every total
 * above and surfaced for the user to map.
 */
export interface K1PrepReport {
  grossReceipts: number;
  cogs: number;
  grossProfit: number;
  otherIncome: number;
  totalDeductions: number;
  ordinaryBusinessIncome: number;
  deductionLines: K1LineItem[];
  scheduleKItems: K1LineItem[];
  otherDeductions: K1OtherDeduction[];
  otherDeductionsTotal: number;
  autoMapped: string[];
  unmapped: K1LineItem[];
  validation: K1Validation;
}

/** The eight reports, as each is spelled in its route. */
export const REPORT_SLUGS = [
  'pnl',
  'expenses',
  'tax',
  'cashflow',
  'balance',
  'flagged',
  'register',
  'k1',
] as const;

export type ReportSlug = (typeof REPORT_SLUGS)[number];

export type ExportFormat = 'pdf' | 'text';

/**
 * Everything an export route can be given. Which of these a given report
 * accepts is the report's business — sending one it does not take is a `400`,
 * not a silently ignored parameter.
 */
export interface ExportParams {
  year?: number;
  month?: string;
  from?: string;
  to?: string;
  account?: string;
}

/** One transaction in the register, and what a transaction edit answers with. */
export interface RegisterRow {
  id: number;
  /** `YYYY-MM-DD`. */
  date: string;
  description: string;
  /** Negative is an expense, positive is income. */
  amount: number;
  category: string | null;
  categoryId: number | null;
  vendor: string | null;
  accountName: string;
  isFlagged: boolean;
}

/**
 * `GET /api/reports/register`
 *
 * Rows come back date ascending, and `total` is the net of the whole result
 * set — not of whatever a client shows after a client-side search.
 */
export interface RegisterReport {
  rows: RegisterRow[];
  total: number;
}

/** `GET /api/accounts` */
export interface Account {
  id: number;
  name: string;
  accountType: string;
  /**
   * Where the account sits in the accounting structure: asset, liability,
   * equity, revenue or expense.
   *
   * A plain string rather than a union, for `RuleRow.matchType`'s reason: every
   * write path validates against the five, but a row written by some other tool
   * cannot be assumed to be one of them, and typing it narrowly would make the
   * form's select quietly retype an account it merely displayed.
   */
  class: string;
  institution: string | null;
  lastFour: string | null;
}

/** `GET /api/categories` — the active chart of accounts. */
export interface CategoryRow {
  id: number;
  name: string;
  categoryType: string;
  /**
   * Where the category sits in the accounting structure: asset, liability,
   * equity, revenue or expense. A plain string for `Account.class`'s reason.
   */
  class: string;
  taxLine: string | null;
  formLine: string | null;
}

/**
 * `PATCH /api/transactions/:id` — a true partial update.
 *
 * An omitted field is left alone. `vendor: null` clears the vendor; there is
 * no `categoryId: null`, because uncategorizing is what the review undo route
 * is for. `flag` is a state rather than a toggle, so retrying a request whose
 * response was lost cannot land the opposite of what was asked for.
 */
export interface TransactionPatch {
  categoryId?: number;
  vendor?: string | null;
  flag?: boolean;
}

/**
 * `POST /api/categorize` — what the rules pass over everything uncategorized
 * did.
 *
 * Both counts are ledger-wide, as `categorize_transactions` scans every
 * transaction with no category rather than any one import's.
 */
export interface CategorizeResult {
  categorized: number;
  stillFlagged: number;
}

/** `POST /api/unlock` */
export interface UnlockRequest {
  password: string;
}

export interface UnlockResponse {
  locked: boolean;
}

// -- signing in ---------------------------------------------------------------

/** A signed-in user's role. The order is `read_only < bookkeeper < admin`. */
export type Role = 'admin' | 'bookkeeper' | 'read_only';

/** `UserBody`: a user as the API shows one, with no hash or secret. */
export interface UserBody {
  id: number;
  email: string;
  displayName: string;
  role: Role;
  totpEnabled: boolean;
  mustChangePassword: boolean;
}

/** `POST /api/auth/login` */
export interface LoginRequest {
  email: string;
  password: string;
  /** The six-digit code, only once the server has answered `totp_required`. */
  code?: string;
  client: 'browser';
}

/** `POST /api/auth/login`, for a `browser` client: the session rides in the cookie. */
export interface LoginResponse {
  user: UserBody;
}

/** `POST /api/auth/logout` */
export interface LoggedOut {
  loggedOut: boolean;
}

/**
 * `GET /api/auth/me`. In local mode, and on a desktop shell, `user` is null
 * and `role` is `admin`; a client keys what it shows off `role`.
 */
export interface MeResponse {
  mode: 'local' | 'shared';
  user: UserBody | null;
  role: Role;
}

/** `POST /api/account/password` */
export interface ChangeOwnPasswordRequest {
  currentPassword: string;
  newPassword: string;
}

/** `POST /api/account/password` */
export interface PasswordChanged {
  changed: boolean;
}

/** `details` on a `429 too_many_attempts` or a `503 busy`. */
export interface RetryAfterDetails {
  retryAfterMs: number;
}

/** `POST /api/setup` — what to do once the books exist. */
export type SetupAction = 'fresh' | 'demo';

/** `POST /api/setup` */
export interface SetupRequest {
  userName: string;
  companyName: string;
  profile: BooksProfile;
  /** Absent or empty leaves the database unencrypted. */
  password?: string;
  action: SetupAction;
}

/** `GET /api/settings/app`, and the body of a successful `PUT`. */
export interface AppSettings {
  userName: string;
  updateCheck: boolean;
  lastUpdateCheck: string | null;
}

/**
 * `PUT /api/settings/app`. Only the update check is web-editable — the user
 * name comes from onboarding and the timestamp is the updater's bookkeeping.
 */
export interface UpdateAppSettingsRequest {
  updateCheck: boolean;
}

/** A bank account a SimpleFIN bridge has reported, and the Nigel account it feeds. */
export interface LinkedBankAccount {
  /** Stable across syncs: the bank, then the bridge's account id. */
  key: string;
  orgName: string;
  name: string;
  currency: string;
  /** The Nigel account it syncs into, or `null` when a sync skips it. */
  account: string | null;
  lastSynced: string | null;
  /**
   * Whether this feed supplies the account's bank-reported balance. One feed
   * per account does; the others bring in transactions only. False when unlinked.
   */
  suppliesBalance: boolean;
}

/** `GET /api/sync`, and the answer to every call that changes the links. */
export interface BankSyncState {
  configured: boolean;
  accounts: LinkedBankAccount[];
  /** Messages the bridge sent with this answer, already sanitized. */
  warnings: string[];
}

/** `PUT /api/sync/accounts/map`. `account: null` stops syncing that bank account. */
export interface BankSyncMapRequest {
  key: string;
  account: string | null;
  /**
   * Whether this feed supplies the account's balance; absent means it does.
   * Refused when another feed already supplies it.
   */
  suppliesBalance?: boolean;
}

/** `POST /api/sync/run`. */
export interface BankSyncRunRequest {
  dryRun?: boolean;
  /** `YYYY-MM-DD`. */
  since?: string;
}

export interface BankAccountSync {
  key: string;
  label: string;
  account: string;
  start: string | null;
  imported: number;
  skipped: number;
  malformed: number;
  /** The `imports` row written, or `null` for a preview or nothing new. */
  importId: number | null;
  balance: { balance: number; asOf: string } | null;
}

export interface BankSyncRunResult {
  accounts: BankAccountSync[];
  unmapped: string[];
  warnings: string[];
  dryRun: boolean;
  categorized: number | null;
  stillFlagged: number | null;
  snapshot: string | null;
}

/**
 * `GET`/`PUT /api/settings/company` — the whole letterhead, which both
 * client-facing documents draw their sender block from.
 *
 * One shape rather than five single-field routes: the values are only ever
 * correct together. Every field is trimmed server-side and an empty one clears
 * its key. `logo` is a `data:` URI, refused with a message when it is not a
 * usable PNG or JPEG.
 */
export interface Company {
  name: string;
  address: string;
  phone: string;
  logo: string;
  paymentInstructions: string;
  /** The default opening paragraph of an invoice email. Empty means none. */
  invoiceEmailGreeting: string;
  /** The default opening paragraph of a document email. Empty means none. */
  documentEmailGreeting: string;
  /** The opening paragraph of every payment reminder. Empty means none. */
  reminderEmailGreeting: string;
  /** The closing lines of every invoice, document and reminder email. Empty means none. */
  emailSignOff: string;
}

/** `POST /api/settings/data-dir` — answers with the new database's status. */
export interface DataDirRequest {
  path: string;
}

/** `POST /api/settings/password/set` */
export interface SetPasswordRequest {
  newPassword: string;
}

/** `POST /api/settings/password/change` */
export interface ChangePasswordRequest {
  currentPassword: string;
  newPassword: string;
}

/** `POST /api/settings/password/remove` */
export interface RemovePasswordRequest {
  currentPassword: string;
}

/** What the three password routes answer with. */
export interface PasswordStateResponse {
  encrypted: boolean;
  locked: boolean;
}

/**
 * `GET /api/review/queue` — one transaction waiting to be reviewed, oldest
 * first.
 *
 * Mirrors `reviewer::FlaggedTxn`, which is a different struct from
 * `reports::FlaggedTransaction` above even though the fields line up today:
 * that one is the flagged *report*, this one is the review *queue*. They are
 * kept apart because the two routes are free to diverge, and folding them into
 * one interface would make the next field either route adds a lie about the
 * other.
 */
export interface FlaggedTxn {
  id: number;
  /** `YYYY-MM-DD`. */
  date: string;
  description: string;
  amount: number;
  accountName: string;
}

/**
 * `POST /api/review/:id/apply`
 *
 * `createRule` without a `rulePattern` is a 400 rather than a quietly rule-less
 * success. There is no match type: the data layer writes `contains`, which is
 * also the only kind of rule the interactive reviewer has ever made.
 */
export interface ReviewApplyRequest {
  categoryId: number;
  vendor?: string;
  createRule?: boolean;
  rulePattern?: string;
}

export interface ReviewApplyResponse {
  transactionId: number;
  /** The rule this decision created; null when it created none. */
  ruleId: number | null;
}

/**
 * `POST /api/review/:id/undo`
 *
 * The body is required but `{}` is valid, and means "just put the transaction
 * back". Passing the `ruleId` an apply answered with deletes that rule too —
 * which is what makes the review screen's Back button leave no trace.
 */
export interface ReviewUndoRequest {
  ruleId?: number;
}

/** The match types the categorizer understands. */
export type RuleMatchType = 'contains' | 'starts_with' | 'regex';

/** `POST /api/rules/test` — a dry run; nothing is written. */
export interface RuleTestRequest {
  pattern: string;
  matchType?: RuleMatchType;
}

/** One description a pattern would match, and how many transactions carry it. */
export interface RuleTestMatch {
  description: string;
  count: number;
}

/**
 * What a pattern would match today. Identical descriptions collapse into one
 * entry with a count, busiest first; matching nothing is a 200 with `total: 0`.
 */
export interface RuleTestResult {
  total: number;
  matches: RuleTestMatch[];
}

/**
 * `GET /api/rules` — active rules in the order the categorizer applies them:
 * priority descending, ties by id.
 *
 * `matchType` is a plain string rather than `RuleMatchType`. Every write path
 * validates against the three, but a row written by some other tool cannot be
 * assumed to be one of them, and typing it narrowly would make the manager's
 * select quietly retype a rule it merely displayed.
 */
export interface RuleRow {
  id: number;
  pattern: string;
  matchType: string;
  vendor: string | null;
  /** The category's name, joined for display. */
  category: string;
  categoryId: number;
  priority: number;
  hitCount: number;
}

/** `POST /api/accounts` — `class` absent means the account type decides. */
export interface NewAccountRequest {
  name: string;
  accountType: string;
  class?: string;
  institution?: string | null;
  lastFour?: string | null;
}

/** `PATCH /api/accounts/:id` — name, class, or both. An empty body is a 400. */
export interface AccountPatch {
  name?: string;
  class?: string;
}

/** `POST /api/categories` — `class` absent means the category type decides. */
export interface NewCategoryRequest {
  name: string;
  categoryType: string;
  class?: string;
  taxLine?: string | null;
  formLine?: string | null;
}

/**
 * `PATCH /api/categories/:id` — a true partial update.
 *
 * Omitting a field keeps it; sending `null` clears `taxLine` or `formLine`. A
 * body with no recognized field is a 400, so a save with nothing changed must
 * not be sent at all.
 */
export interface CategoryPatch {
  name?: string;
  categoryType?: string;
  class?: string;
  taxLine?: string | null;
  formLine?: string | null;
}

/** `POST /api/rules` — `matchType` defaults to `contains`, `priority` to 0. */
export interface NewRuleRequest {
  pattern: string;
  categoryId: number;
  vendor?: string | null;
  matchType?: RuleMatchType;
  priority?: number;
}

/** `PATCH /api/rules/:id`. `vendor: null` clears it. */
export interface RulePatch {
  pattern?: string;
  matchType?: RuleMatchType;
  vendor?: string | null;
  categoryId?: number;
  priority?: number;
}

/**
 * What every delete answers with — a body rather than a bare 204, so a client
 * decodes every response the same way.
 */
export interface Deleted {
  id: number;
  deleted: boolean;
}

/**
 * The `details.reason` values a 409 carries.
 *
 * The codes are the contract: a client explains the block in its own words
 * instead of parsing the server's sentence, which is what makes the message
 * translatable and the count formattable.
 */
export const CONFLICT_REASONS = [
  'has_transactions',
  'has_active_rules',
  'duplicate_name',
  'already_inactive',
  'no_transactions',
  'already_encrypted',
  'not_encrypted',
  'has_invoices',
  'void',
  'not_draft',
  'has_payments',
  'already_void',
  'no_balance',
  'client_missing_email',
  'invoice_not_payable',
  'send_not_configured',
  'send_misconfigured',
  'client_archived',
  'not_deletable',
  'from_schedule',
  'has_documents',
  'document_terminal',
  'document_accepted',
  'document_wrong_state',
  'duplicate_document',
  'unchanged_revision',
  'unchanged_pdf',
  'send_in_progress',
  'document_changed',
  'pdf_changed',
  'recipients_changed',
  'signer_count',
  'signer_name_required',
  'version_sent',
  'kind_inactive',
  'file_changed',
  'stale_version',
  'checksum_mismatch',
  'role_not_allowed',
  'sync_not_configured',
  'invalid_public_base_url',
  'void_audience_guessed',
  'cancel_recipients_changed',
  'document_responses_unchecked',
  'payment_processing',
] as const;

export type ConflictReason = (typeof CONFLICT_REASONS)[number];

/** The shape of `error.details` on a 409. Every field is optional by reason. */
export interface ConflictDetails {
  reason?: ConflictReason;
  count?: number;
  name?: string;
  /** `no_transactions` names the account and month it found nothing in. */
  account?: string;
  month?: string;
  /** `not_draft` and `not_deletable` name the status behind the refusal. */
  status?: string;
  /**
   * `not_deletable` carries whether void would be accepted — `ensure_voidable`
   * called, not re-derived — because void refuses a paid invoice too and
   * suggesting it there is advice that fails.
   */
  canVoid?: boolean;
  /** `has_payments` and `no_balance` carry the figures behind the refusal. */
  total?: number;
  paid?: number;
  /** `client_missing_email` names the client whose record needs an address. */
  clientId?: number;
  clientName?: string;
  /** `send_not_configured` names the unset settings — never their values. */
  missing?: string[];
  /**
   * `document_responses_unchecked` names the responses that arrived but
   * could not be recorded; empty when they could not be fetched at all.
   */
  unrecorded?: string[];
  /**
   * `has_payments` from a void that found a payment in Stripe carries what
   * went wrong correcting the client's page afterwards.
   */
  warnings?: string[];
}

/**
 * The `details.reason` values a 404 carries.
 *
 * The same contract as the conflict reasons, and it matters most where one
 * route can answer 404 for two unrelated things: an apply that cannot find its
 * transaction is a row to skip past, an apply that cannot find its category is
 * a decision still waiting to be made.
 */
export const NOT_FOUND_REASONS = [
  'transaction_not_found',
  'category_not_found',
  'account_not_found',
  'upload_not_found',
  'invoice_not_found',
  'client_not_found',
  'document_not_found',
  'kind_not_found',
] as const;

export type NotFoundReason = (typeof NOT_FOUND_REASONS)[number];

/** The shape of `error.details` on a 404. */
export interface NotFoundDetails {
  reason?: NotFoundReason;
}

/**
 * Every error code the server can emit. The client normalizes anything it does
 * not recognize to `unknown` rather than lying about the type — the raw string
 * stays available on `ApiError.rawCode`, so a code the server learns before
 * this list does still reaches a caller that wants to branch on it.
 */
export const API_ERROR_CODES = [
  'bad_request',
  'unauthorized',
  'invalid_password',
  'forbidden',
  'not_found',
  'conflict',
  'locked',
  'payload_too_large',
  'internal',
  'upstream_failed',
  'feature_disabled',
  'invalid_credentials',
  'totp_required',
  'password_change_required',
  'too_many_attempts',
  'busy',
  'greeting_invalid',
] as const;

export type KnownApiErrorCode = (typeof API_ERROR_CODES)[number];
export type ApiErrorCode = KnownApiErrorCode | 'unknown';

export function isKnownApiErrorCode(value: string): value is KnownApiErrorCode {
  return (API_ERROR_CODES as readonly string[]).includes(value);
}

/** The `{"error": {...}}` envelope every failing response carries. */
export interface ApiErrorEnvelope {
  error: {
    code: string;
    message: string;
    details?: unknown;
  };
}

/** `details` on a 401 `invalid_password`. */
export interface InvalidPasswordDetails {
  attemptsRemaining: number;
  retryAfterMs: number;
}

// -- imports ----------------------------------------------------------------

/** `POST /api/imports/upload` — the file is parked, nothing is parsed yet. */
export interface UploadResponse {
  uploadId: string;
  /** The name as stored, reduced to safe characters. */
  filename: string;
  size: number;
}

/**
 * A file the native shell has already spooled.
 *
 * The first three fields are `UploadResponse`'s, because downstream of the
 * `uploadId` there is no difference between a staged file and an uploaded one.
 * `path` is the difference: it is where the file still lives, so a spool that
 * expired can be refilled without asking the user to choose again.
 */
export interface StagedUpload extends UploadResponse {
  path: string;
}

/** Column positions for a CSV no built-in importer can read. */
export interface GenericCsvConfig {
  dateCol: number;
  descCol: number;
  amountCol: number;
  /** A chrono format string, e.g. `%m/%d/%Y`. */
  dateFormat: string;
}

/** One built-in importer. Gusto is absent from builds without its feature. */
export interface ImporterFormat {
  key: string;
  name: string;
  accountTypes: string[];
}

/** A saved column mapping, addressed by the name `format` takes. */
export interface CsvProfile {
  name: string;
  config: GenericCsvConfig;
}

/** One parsed row, as the preview reports it. Mirrors `ParsedRow`. */
export interface ImportSampleRow {
  date: string;
  description: string;
  amount: number;
}

/**
 * The body preview and confirm share.
 *
 * `format` and `mapping` are mutually exclusive — sending both is a 400 rather
 * than a guess. Neither means "detect from the account type and the file".
 */
export interface ImportRequest {
  uploadId: string;
  account: string;
  format?: string;
  mapping?: GenericCsvConfig;
}

export interface ConfirmImportRequest extends ImportRequest {
  /** Remembers `mapping` under this name; requires one. */
  saveProfile?: string;
}

/**
 * `POST /api/imports/preview` — what an import *would* do, having written
 * nothing at all.
 *
 * `format` is what actually resolved: a built-in key, a profile name, or
 * `GENERIC_FORMAT`. It is null only for a duplicate file, which is answered
 * before a format is resolved.
 */
export interface ImportPreview {
  imported: number;
  skipped: number;
  malformed: number;
  duplicateFile: boolean;
  sample: ImportSampleRow[];
  format: string | null;
  /** Always null from preview; the `imports` row id after a confirm. */
  importId: number | null;
}

/** `POST /api/imports/confirm` — the preview shape plus what the write did. */
export interface ImportConfirmation extends ImportPreview {
  categorized: number;
  /** The whole ledger's flagged count, not just this import's. */
  stillFlagged: number;
  /** Absolute path of the pre-import snapshot. */
  snapshot: string;
}

/** What `format` reads back as when an inline `mapping` was used. */
export const GENERIC_FORMAT = 'generic';

/** `details.reason` distinguishing an expired upload from any other 404. */
export const UPLOAD_NOT_FOUND: NotFoundReason = 'upload_not_found';

// -- reconcile and undo -------------------------------------------------------

/** `POST /api/reconcile` */
export interface ReconcileRequest {
  account: string;
  month: string;
  statementBalance: number;
}

/**
 * `POST /api/reconcile` — the comparison, already made.
 *
 * `discrepancy` is the absolute difference rounded to cents, and
 * `isReconciled` is the server's `< 0.01` verdict on it. Neither is
 * recomputed here: a client that re-derived the tolerance would eventually
 * disagree with the record the server just wrote.
 */
export interface ReconcileResult {
  isReconciled: boolean;
  statementBalance: number;
  calculatedBalance: number;
  discrepancy: number;
}

/**
 * `GET /api/reconciliations` — one recorded attempt, newest month first.
 *
 * Both balances and `reconciledAt` are nullable because the columns are: a
 * record can predate either figure, and only a reconciled one is stamped.
 */
export interface ReconciliationRecord {
  id: number;
  accountId: number;
  accountName: string;
  month: string;
  statementBalance: number | null;
  calculatedBalance: number | null;
  isReconciled: boolean;
  reconciledAt: string | null;
  notes: string | null;
}

/**
 * `GET /api/imports` — import history, newest first.
 *
 * `transactionCount` is what is still attached to the import, so an import
 * whose rows were removed some other way lists at zero rather than vanishing.
 */
export interface ImportListItem {
  id: number;
  filename: string;
  accountName: string;
  importDate: string;
  transactionCount: number;
  /** How many rows the parser refused; the rows are readable through the API. */
  malformedCount: number;
}

/** `DELETE /api/imports/:id` — what rolling one back removed. */
export interface UndoneImport {
  id: number;
  deletedTransactions: number;
}

// ---------------------------------------------------------------------------
// Invoicing — read side
// ---------------------------------------------------------------------------

/**
 * The six derived statuses. `refresh_status` computes them from `publishedAt`,
 * the payment total and the due date; nothing sets one by hand.
 */
export const INVOICE_STATUSES = [
  'draft',
  'sent',
  'partial',
  'paid',
  'overdue',
  'void',
] as const;

export type InvoiceStatus = (typeof INVOICE_STATUSES)[number];

/** The `invoice_payments.method` CHECK set. */
export const PAYMENT_METHODS = ['stripe', 'ach', 'direct_deposit', 'other'] as const;

export type PaymentMethod = (typeof PAYMENT_METHODS)[number];

/** `GET /api/clients` */
export interface Client {
  id: number;
  name: string;
  email: string | null;
  billingAddress: string | null;
  notes: string | null;
  /** When the client was archived, or `null` while they are active. */
  archivedAt: string | null;
}

/** One row of a client's invoice history. */
export interface ClientInvoiceRow {
  number: number;
  status: string;
  issueDate: string;
  dueDate: string | null;
  total: number;
  paid: number;
}

/**
 * `GET /api/clients/{id}` — the client's own fields flattened beside its
 * history, which is why this extends `Client` rather than nesting one.
 */
/**
 * One address a client can be reached at.
 *
 * Exactly one row per client carries `isBilling`, and that one is the address
 * `Client.email` projects and the invoice's `To`; the rest are copied.
 */
export interface ClientContact {
  id: number;
  clientId: number;
  name: string | null;
  email: string;
  title: string | null;
  isBilling: boolean;
  position: number;
}

/** A contact as it is sent. No `id`: the write replaces the whole list. */
export interface NewContact {
  email: string;
  name?: string | null;
  title?: string | null;
  isBilling?: boolean;
}

export interface ClientDetail extends Client {
  /** Every address, billing first. Not on the list row, which stays one query. */
  contacts: ClientContact[];
  /** Newest number first. */
  invoices: ClientInvoiceRow[];
  /** Open invoices only, clamped per invoice so no overpayment leaks across. */
  outstanding: number;
}

/**
 * `GET /api/invoices` — one row per invoice, number descending.
 *
 * `status` is `string`, not `InvoiceStatus`: the column has no CHECK
 * constraint, so a row written by the InvoiceShelf importer or by hand cannot
 * be assumed to be one of the six. The same deliberate widening
 * `RuleRow.matchType` documents.
 */
export interface InvoiceListRow {
  id: number;
  number: number;
  status: string;
  clientId: number;
  /**
   * Null when the client row is gone — the join is a LEFT JOIN, so an orphaned
   * invoice shows a dash rather than dropping off the list.
   */
  clientName: string | null;
  issueDate: string;
  dueDate: string | null;
  currency: string;
  total: number;
  paid: number;
  balance: number;
}

export interface InvoiceLineItem {
  id: number | null;
  invoiceId: number;
  description: string;
  quantity: number;
  unitAmount: number;
  lineTotal: number;
  position: number;
}

export interface InvoicePayment {
  id: number | null;
  invoiceId: number;
  amount: number;
  paidDate: string;
  method: string;
  stripeCheckoutSessionId: string | null;
}

/** An offset of the reminder cadence the run has dealt with. */
export interface ReminderHistoryEntry {
  /** Days from the due date: negative before it, positive after. */
  offsetDays: number;
  /** The run date that dealt with it (`YYYY-MM-DD`). */
  decidedOn: string;
  /**
   * `sent`; `superseded` when a later reminder stood in for it; or `sending`
   * when a run could not confirm whether the email went — it is not sent again.
   */
  outcome: 'sent' | 'superseded' | 'sending';
}

/** An offset that will still be sent if nothing about the invoice changes. */
export interface PendingReminder {
  offsetDays: number;
  /** The day it falls on (`YYYY-MM-DD`); on or before `asOf` means the next run sends it. */
  dueOn: string;
}

/**
 * Why no reminder is pending. The first that applies, in this order.
 * `no_payment_link` is an invoice that was never sent from Nigel — an import —
 * and so has no page for a reminder to link to.
 */
export type ReminderStop =
  | 'void'
  | 'draft'
  | 'paid'
  | 'no_due_date'
  | 'no_payment_link'
  | 'invoice_off'
  | 'global_off'
  | 'finished';

export interface InvoiceReminders {
  /** The per-invoice switch, set with `setInvoiceReminders`. */
  enabled: boolean;
  /** The books' switch, set with `setRemindersEnabled`. */
  globalEnabled: boolean;
  history: ReminderHistoryEntry[];
  /** Empty whenever `stopped` is set. A repeating cadence lists its next few steps. */
  pending: PendingReminder[];
  /** How the cadence goes on past the last of `pending`, or `null` when it does not. */
  then: string | null;
  stopped: ReminderStop | null;
}

/**
 * `GET /api/invoices/{number}` — the invoice flattened, plus everything a
 * detail screen prints.
 *
 * There is no `token`: it is the only access control on a published invoice and
 * never crosses the wire. `publicUrl` is the address computed from it.
 */
export interface InvoiceDetail {
  id: number;
  number: number;
  clientId: number;
  status: string;
  currency: string;
  issueDate: string;
  dueDate: string | null;
  subtotal: number;
  tax: number;
  total: number;
  notes: string | null;
  terms: string | null;
  stripePaymentLinkId: string | null;
  stripePaymentLinkUrl: string | null;
  publishedAt: string | null;
  voidedAt: string | null;
  client: Client;
  items: InvoiceLineItem[];
  payments: InvoicePayment[];
  paid: number;
  balance: number;
  /** Null when unpublished or when `public_base_url` is unset — never an error. */
  publicUrl: string | null;
  /**
   * The server's own guards, not a re-derivation from `status`: an edit is
   * blocked by recorded payments as well as by status. These disable a control;
   * the 409 is what enforces it.
   */
  canEdit: boolean;
  canSend: boolean;
  canVoid: boolean;
  canPay: boolean;
  /**
   * Whether this invoice is still the draft nobody has seen. Delete is for the
   * one entered by mistake; void is for everything that has left the building.
   */
  canDelete: boolean;
  /**
   * Why `canDelete` is false, or null when it is true — the reason and the
   * sentence the `409` on delete would answer with. `from_schedule` is a draft
   * a recurring schedule generated, which only void can cancel.
   */
  deleteBlocked: DeleteBlocked | null;
  /** The day `status` was derived on (`YYYY-MM-DD`): the request's `asOf`, or the server's today. */
  asOf: string;
  /**
   * The greeting the most recent send opened its email with, as written —
   * placeholders unfilled; null when it had none or was never sent.
   */
  emailGreeting: string | null;
  /** Payment reminders for this invoice, read on `asOf`. */
  reminders: InvoiceReminders;
  /**
   * Present only when settings.json could not be read, so its deprecated
   * `reminder_offsets` were not; this names the file.
   */
  remindersWarning?: string;
}

/** A delete the detail already knows the server would refuse. */
export interface DeleteBlocked {
  /** `not_deletable` or `from_schedule`. */
  reason: string;
  message: string;
}

/**
 * `POST /api/invoices/{number}/void` — the refreshed detail, plus whatever the
 * void could not take down.
 *
 * The detail's own fields are flattened, so this reads as an `InvoiceDetail`
 * everywhere one is expected. Both extra fields are absent in the ordinary case:
 * a draft with no payment link and nothing published leaves nothing live.
 */
export interface VoidResult extends InvoiceDetail {
  /**
   * The Stripe payment link that is **still live** and needs a person —
   * deactivation was refused, or no `stripe_secret_key` is configured. Absent
   * when the link was deactivated or there never was one.
   */
  paymentLinkUrl?: string;
  /** The sentences `nigel invoice void` prints, verbatim. */
  teardownWarnings?: string[];
  /** Who was emailed that the invoice is cancelled, and who was not. */
  emails: CancellationEmails;
}

/** One person a void or a withdrawal emails. */
export interface CancelAddressee {
  /** `signer`, `collaborator` or `cc` for a document; `to` or `cc` for an invoice. */
  role: string;
  name: string | null;
  email: string;
}

/** Who a cancellation emailed, and who it could not, with each reason. */
export interface CancellationEmails {
  emailed: CancelAddressee[];
  /**
   * `unconfirmed` is a send that failed in a way that may still have
   * delivered it, such as a timeout; the mail service's log says whether it went.
   */
  notEmailed: (CancelAddressee & { reason: string; unconfirmed: boolean })[];
  /** The operator asked for no email. */
  skipped: boolean;
  /** How the emails were written, e.g. a saved template that could not be read. */
  notes: string[];
}

/** What a void or a withdrawal is asked to email. */
export interface CancelRequest {
  /**
   * `false` emails nobody. `true` emails the people it reaches, even a void's
   * guessed list. Absent emails them too, but refuses a guessed list.
   */
  email?: boolean;
  /** Replaces "Hello" and their name; an empty string sends no greeting. */
  message?: string;
  note?: string;
  /** The addresses the confirmation listed; a different list now refuses (409). */
  expected?: string[];
  /** Withdraw only: go ahead when the online responses could not be checked. */
  skipResponseCheck?: boolean;
}

/** `GET /api/invoices/{number}/void-recipients`. */
export interface VoidRecipients {
  recipients: CancelAddressee[];
  /** The list is the client's contacts today, not a record of the send. */
  guessed: boolean;
  notice?: string;
  /** The sentence saying why nobody would be emailed, when `recipients` is empty. */
  nobody?: string;
  /** How the email opens unless a message replaces it, e.g. "Hi <their first name>,". */
  opening: string;
  /** What to know before confirming, such as Stripe that could not be checked. */
  cautions: string[];
  /** A saved template that would leave a note out. */
  noteCaution?: string;
}

/** `GET /api/documents/{id}/withdraw-recipients`. */
export interface WithdrawRecipients {
  recipients: CancelAddressee[];
  /** The sentence saying why nobody would be emailed, when `recipients` is empty. */
  nobody?: string;
  /** How the email opens unless a message replaces it. */
  opening: string;
  /** A saved template that would leave a note out. */
  noteCaution?: string;
}

/**
 * What `POST /api/invoices/{n}/pay` answers: the refreshed invoice, flattened,
 * plus whatever the republish behind it could not do. Absent when there was
 * nothing to correct, which is the ordinary case.
 */
export interface PayResult extends InvoiceDetail {
  republishWarnings?: string[];
}

export interface AgingBucket {
  label: string;
  count: number;
  total: number;
}

export interface AgingInvoice {
  number: number;
  client: string;
  /** The date the bucket aged from: the due date, or the issue date if none. */
  dueDate: string;
  daysPastDue: number;
  bucket: string;
  total: number;
  paid: number;
  balance: number;
}

/** `GET /api/invoices/aging` */
export interface AgingReport {
  asOf: string;
  /** Always five, in fixed order. */
  buckets: AgingBucket[];
  /** Open invoices, most overdue first. */
  invoices: AgingInvoice[];
  outstanding: number;
}

/**
 * `GET /api/invoices` filters. An absent one is omitted from the query string
 * entirely rather than sent empty.
 */
export interface InvoiceListParams {
  /** A status word, or `open` for sent/partial/overdue. */
  status?: string;
  clientId?: number;
}

/** `GET /api/invoices/next-number` — reads the counter, reserves nothing. */
export interface NextInvoiceNumber {
  number: number;
}

// ---------------------------------------------------------------------------
// Invoicing — write side
// ---------------------------------------------------------------------------

/** `POST /api/clients` */
export interface NewClientRequest {
  name: string;
  email?: string | null;
  billingAddress?: string | null;
  notes?: string | null;
  /** Replaces the whole list. Sending it with `email` is a 400. */
  contacts?: NewContact[];
}

/**
 * `PATCH /api/clients/{id}` — an omitted field is left alone and an explicit
 * `null` clears it, so the two must stay distinguishable all the way to the
 * request body. An all-absent patch is a 400.
 */
export interface ClientPatch {
  name?: string;
  email?: string | null;
  billingAddress?: string | null;
  notes?: string | null;
  /** Absent leaves the list alone, present replaces it whole — like `items`. */
  contacts?: NewContact[];
}

/**
 * One line of an invoice as it is sent. No `id` and no `position`: the server
 * derives positions from the array order, and the whole list is replaced.
 */
export interface NewLineItem {
  description: string;
  quantity: number;
  unitAmount: number;
}

/**
 * `POST /api/invoices` — answers 201 with the created draft's whole
 * `InvoiceDetail`. `currency` defaults to `USD` server-side.
 */
export interface NewInvoiceRequest {
  clientId: number;
  issueDate: string;
  dueDate?: string | null;
  currency?: string;
  items: NewLineItem[];
  notes?: string | null;
  terms?: string | null;
}

/**
 * `PATCH /api/invoices/{number}` — draft-only, and `items` is a **whole-list
 * replacement**: sending it at all means "these are the line items now".
 */
export interface InvoicePatch {
  issueDate?: string;
  dueDate?: string | null;
  currency?: string;
  notes?: string | null;
  terms?: string | null;
  items?: NewLineItem[];
}

/**
 * `POST /api/invoices/{number}/pay`. An omitted `amount` records the whole
 * outstanding balance, exactly as omitting `--amount` does; `method` defaults
 * to `direct_deposit`.
 */
export interface PayInvoiceRequest {
  date: string;
  amount?: number;
  method?: PaymentMethod;
}

/**
 * `POST /api/invoices/{number}/send`.
 *
 * The confirmation is part of the contract, not a convention of whichever
 * screen sends it: without `confirm: true` the server answers 400
 * `confirmation_required` and nothing happens.
 */
export interface SendInvoiceRequest extends EmailGreetingOption {
  confirm: true;
}

/**
 * The greeting a send or preview opens its email with. Absent means the saved
 * default, `""` means none, and anything else is used as typed (trimmed).
 */
export interface EmailGreetingOption {
  greeting?: string;
}

/** One email a send would deliver, as the email-preview routes render it. */
export interface EmailPreviewMessage {
  /** What sets this message apart when its role does not, such as a reminder's stage. */
  label?: string;
  role: 'client' | 'signer' | 'collaborator' | 'cc';
  /** `Name <email>` or a bare address. */
  to: string;
  /** Copied contacts; empty for documents. */
  cc: string[];
  subject: string;
  /** The plain-text body, placeholders included literally. */
  body: string;
  attachments: string[];
}

/**
 * `POST /api/invoices/{number}/email-preview` and
 * `POST /api/documents/{id}/email-preview` — what a send would email, built by
 * the same functions the send uses. Nothing is published, charged or emailed.
 */
export interface EmailPreview {
  /** One per recipient. */
  emails: EmailPreviewMessage[];
  /** Every stand-in for a link that only exists after the send. */
  linkPlaceholders: string[];
}

/** One placeholder an email template may name. */
export interface EmailTemplatePlaceholder {
  name: string;
  description: string;
  /** The body must name it: the link the email exists to deliver. */
  required: boolean;
  /** The subject may name it too. */
  inSubject: boolean;
}

/**
 * `GET /api/settings/emails` — one email a client receives, with the template
 * in effect and the built-in wording it started from.
 */
export interface EmailTemplate {
  key: string;
  label: string;
  description: string;
  /** Either part differs from the built-in wording. */
  edited: boolean;
  subject: string;
  body: string;
  defaultSubject: string;
  defaultBody: string;
  placeholders: EmailTemplatePlaceholder[];
  /**
   * Why the saved template cannot be used and what that holds back; the
   * subject and body are then the saved text, to fix or reset.
   */
  problem?: string;
}

/** The subject and body of a template as edited. */
export interface EmailTemplateDraft {
  subject: string;
  body: string;
}

/** `POST /api/settings/emails/{key}/test` — the test as sent, and to whom. */
export interface EmailTemplateTestResult {
  sentTo: string;
  email: EmailPreviewMessage;
}

/** The document preview's request: the draft greeting and the recipients as they stand. */
export interface DocumentEmailPreviewRequest extends EmailGreetingOption {
  /** Absent means the default signer. */
  signer?: DocumentRecipientInput;
  collaborators?: DocumentRecipientInput[];
  /** Absent copies the last sent version's CCs; `[]` copies nobody. */
  cc?: DocumentRecipientInput[];
  /** The checksum of the PDF on screen; the send is refused as `pdf_changed` if the draft now holds another. */
  checksum?: string;
}

/** The stages of a send, in execution order. */
export const SEND_STEPS = [
  'config',
  'load',
  'precheck',
  'payment_link',
  'render',
  'publish',
  'email',
  'record',
] as const;

export type SendStep = (typeof SEND_STEPS)[number];

/** What a step that did not fail did. `reused` is a resend's Stripe link. */
export type SendStepOutcome = 'ok' | 'reused';

export interface SendStepResult {
  step: SendStep;
  outcome: SendStepOutcome;
}

/**
 * What a completed send answers with.
 *
 * The invoice is the refreshed detail — the status has just moved — and the
 * trace is what lets a screen say what happened rather than just "done".
 */
export interface SendResult {
  invoice: InvoiceDetail;
  publicUrl: string;
  paymentLinkUrl: string | null;
  steps: SendStepResult[];
  /**
   * Configuration the send went ahead with but the operator should look at —
   * a from address that is not on the Mailgun domain. The invoice went out;
   * these are not failures.
   */
  configWarnings: string[];
  /**
   * What the send went ahead despite — a letterhead logo that could not be
   * published beside the page, which leaves the page carrying it inline.
   * Always present; empty when there is nothing to say.
   */
  warnings: string[];
}

/** One invoice the gateway refused during a sync. */
export interface SyncFailure {
  number: number;
  message: string;
}

/**
 * `POST /api/invoices/sync` — pull Stripe payments and record them.
 *
 * Per-invoice failures are data, not an error: a deleted payment link 404s
 * forever and must not hide the payments the run did record. Only a run where
 * every invoice failed answers with an error.
 */
export interface SyncResult {
  recorded: number;
  invoicesChecked: number;
  failures: SyncFailure[];
}

/**
 * `error.details` on a send that stopped, whatever status it came back as.
 *
 * `emailSent` is the field the wording turns on: every failure before the email
 * is safe to retry, and one after it is not — the client already has the
 * invoice. `missing` belongs to `send_not_configured` and is key names only.
 */
export interface SendErrorDetails {
  reason?: ConflictReason | 'send_failed' | 'confirmation_required';
  step?: SendStep;
  /** `stripe`, `r2` or `mailgun` — set only on a 502. */
  service?: string;
  completed?: SendStep[];
  emailSent?: boolean;
  invoiceStatus?: string;
  /** Unset invoicing settings, by name. */
  missing?: string[];
  clientId?: number;
  clientName?: string;
}

export type DocumentStatus =
  | 'draft'
  | 'sent'
  | 'changes_requested'
  | 'accepted'
  | 'declined'
  | 'executed'
  | 'withdrawn';

/** `cc` is someone copied on the signing: a read-only page, never a response. */
export type RecipientRole = 'signer' | 'collaborator' | 'cc';

/** A kind a document is filed under. Kinds are rows, so the list is the server's. */
export interface DocumentKind {
  id: number;
  name: string;
  active: boolean;
  position: number;
}

export interface DocumentListRow {
  id: number;
  title: string;
  kind: string;
  clientId: number;
  clientName: string | null;
  status: DocumentStatus;
  latestVersion: number;
  sentAt: string | null;
  updatedAt: string;
}

/**
 * Someone a version was sent to. `pageUrl` is their published page, `null`
 * until the version is sent or when no documents base URL is configured.
 */
export interface DocumentRecipient {
  id: number;
  versionId: number;
  role: RecipientRole;
  name: string;
  email: string;
  position: number;
  pageUrl: string | null;
}

export interface DocumentSignature {
  id: number;
  versionId: number;
  recipientId: number | null;
  role: 'client' | 'countersign';
  name: string;
  email: string | null;
  method: 'online' | 'manual';
  signedAt: string;
  typedName: string | null;
  title: string | null;
  ip: string | null;
  userAgent: string | null;
  checksum: string;
}

export interface DocumentReminder {
  id: number;
  versionId: number;
  role: 'signer' | 'collaborator' | 'cc';
  name: string;
  email: string;
  sentAt: string;
}

export interface DocumentChangeRequest {
  id: number;
  versionId: number;
  recipientId: number | null;
  name: string;
  email: string | null;
  method: 'online' | 'manual';
  requestedAt: string;
  note: string;
  ip: string | null;
  userAgent: string | null;
  checksum: string;
}

export interface DocumentVersionDetail {
  id: number;
  documentId: number;
  number: number;
  checksum: string;
  sentAt: string | null;
  createdAt: string;
  /** The executed copy kept locally: the signed PDF with the full signing record appended. */
  executedChecksum: string | null;
  /** The executed copy published beside the version, with the redacted record appended. */
  executedPublicChecksum: string | null;
  recipients: DocumentRecipient[];
  /** The people the version copies, each with a read-only page. Absent from an older server. */
  ccs?: DocumentRecipient[];
  signatures: DocumentSignature[];
  changeRequests: DocumentChangeRequest[];
  /** The reminders emailed about the version, oldest first. Absent from an older server. */
  reminders?: DocumentReminder[];
  /** The version's PDF is absent from the data directory. */
  fileMissing: boolean;
  /**
   * The greeting the version's emails opened with, as written — placeholders
   * unfilled; null when there was none.
   */
  emailGreeting: string | null;
}

/**
 * One document with every version and what may be done to it next.
 *
 * The `can*` flags are the server's guard table, so a screen offers exactly
 * the actions the server would accept.
 */
export interface DocumentDetail {
  id: number;
  clientId: number;
  kindId: number;
  kind: string;
  title: string;
  declinedAt: string | null;
  declineNote: string | null;
  withdrawnAt: string | null;
  createdAt: string;
  updatedAt: string;
  status: DocumentStatus;
  clientName: string;
  versions: DocumentVersionDetail[];
  canEdit: boolean;
  /** The latest version is unsent and the client is not archived, so its PDF can be swapped for another. */
  canReplace: boolean;
  canSend: boolean;
  canRevise: boolean;
  canAccept: boolean;
  canRequestChanges: boolean;
  canDecline: boolean;
  canCountersign: boolean;
  canWithdraw: boolean;
  /** The document is executed, so its signing record can be regenerated and republished. */
  canRepublishSigningRecord: boolean;
}

/** `GET /api/documents` filters. Omitted when absent, like the invoice list's. */
export interface DocumentListParams {
  clientId?: number;
  status?: string;
  kind?: string;
}

/** `POST /api/documents`, sent as multipart. */
export interface NewDocumentRequest {
  clientId: number;
  kind: string;
  title: string;
  file: File;
}

export interface DocumentPatch {
  title?: string;
  kind?: string;
}

export interface DocumentRecipientInput {
  name: string;
  email: string;
}

/** The recipients of a send. The client adds `confirm: true` on the wire. */
export interface DocumentSendRequest extends EmailGreetingOption {
  signer: DocumentRecipientInput;
  collaborators: DocumentRecipientInput[];
  /** Absent copies the last sent version's CCs; `[]` copies nobody. */
  cc?: DocumentRecipientInput[];
}

/** The stages of a document send, in execution order. */
export const DOCUMENT_SEND_STEPS = [
  'config',
  'load',
  'render',
  'freeze',
  'publish',
  'manifest',
  'email',
  'record',
  'cc',
] as const;

export type DocumentSendStep = (typeof DOCUMENT_SEND_STEPS)[number];

/** A recipient's page as it was emailed. */
export interface RecipientLink {
  role: RecipientRole;
  name: string;
  email: string;
  url: string;
}

export interface DocumentSendResult {
  /** `null` when the reload after the committed send failed; `warnings` says so. */
  document: DocumentDetail | null;
  steps: { step: DocumentSendStep; outcome: SendStepOutcome }[];
  links: RecipientLink[];
  configWarnings: string[];
  warnings: string[];
}

/**
 * `error.details` on a document send that stopped. `emailed` names who was
 * mailed a link before it stopped; the rollback closed those links.
 */
export interface DocumentSendErrorDetails {
  reason?: string;
  step?: DocumentSendStep;
  completed?: DocumentSendStep[];
  emailed?: string[];
  documentStatus?: DocumentStatus;
  cleanupWarnings?: string[];
  service?: 'r2' | 'mailgun';
  missing?: string[];
}

/** A response given outside the published page. `date` defaults to today. */
export interface ManualAcceptRequest {
  name: string;
  /** The role they sign in, e.g. "Director of Operations". */
  title?: string;
  date?: string;
}

export interface ManualChangeRequestInput {
  name: string;
  note: string;
  date?: string;
}

export interface DeclineRequest {
  note?: string;
  date?: string;
}

export interface CountersignRequest {
  name: string;
  title?: string;
  date?: string;
}

/**
 * A document after an action whose republish is best-effort: the action
 * stood, and `warnings` says what could not be published. The document's
 * fields are absent when the reload after the action failed, which
 * `warnings` then says.
 */
export type DocumentActionResult = Partial<DocumentDetail> & {
  warnings: string[];
  /** For a withdrawal: who was emailed, and who was not. */
  emails?: CancellationEmails;
};

/** `POST /api/documents/{id}/signing-record`: the action's result, and whether the record reached the public bucket. */
export type SigningRecordResult = DocumentActionResult & {
  published: boolean;
  executedCopyPublished: boolean;
};

export interface DocumentSyncLine {
  documentId: number;
  title: string;
  recorded: string[];
  refused: string[];
  warnings: string[];
  status: DocumentStatus;
}

/** `POST /api/documents/sync`. Per-document failures are data, not an error. */
export interface DocumentSyncResult {
  documentsChecked: number;
  recorded: number;
  lines: DocumentSyncLine[];
  failures: { documentId: number; message: string }[];
}

/** When payment reminders go out, relative to an invoice's due date. */
export interface ReminderCadence {
  /** Days before the due date, smallest first. */
  before: number[];
  /** Days after the due date, smallest first. */
  after: number[];
  /** Repeat this many days apart after the last `after` day; `null` for no repeat. */
  every: number | null;
  /** Repeats end once an invoice is this many days overdue; `null` repeats until paid. */
  stopAfterDays: number | null;
}

/** The dates an invoice due on `due` would be reminded on. */
export interface CadenceSample {
  due: string;
  dates: { offsetDays: number; date: string }[];
  /** How the cadence goes on past the last date, or `null` when it does not. */
  then: string | null;
}

/** `POST /api/settings/reminders/preview` — a cadence in words and as dates. */
export interface CadencePreview {
  summary: string;
  sample: CadenceSample;
}

/** `GET /api/settings/reminders` — the books' switch and cadence. */
export interface ReminderSettings extends CadencePreview {
  enabled: boolean;
  cadence: ReminderCadence;
  /** `settings` is settings.json's deprecated `reminder_offsets`. */
  source: 'books' | 'settings' | 'default';
  defaultCadence: ReminderCadence;
  /** Present when settings.json could not be read. */
  warning?: string;
  /** On the save that adopted a cadence for these books: the open invoices it marked finished. */
  finished?: { number: number; clientName: string }[];
}

/** `GET /api/settings/reminders/first-run` — what the next run would send with reminders on. */
export interface ReminderFirstRun {
  enabled: boolean;
  summary: string;
  reminders: {
    number: number;
    clientName: string;
    dueDate: string;
    balance: number;
    currency: string;
    offsetDays: number;
    /** Why it would not go, when it would not. */
    problem?: string;
  }[];
  skipped: { number: number; clientName: string; reason: string }[];
  /** Open invoices turning reminders on would mark finished: past the last step of the former cadence. */
  finished: { number: number; clientName: string; reason: string }[];
}
