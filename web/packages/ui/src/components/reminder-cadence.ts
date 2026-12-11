/**
 * When payment reminders go out, relative to an invoice's due date, as the
 * server stores it: `GET /api/settings/reminders` → `cadence`.
 */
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

/** One date of a sample schedule. */
export interface CadenceSampleDate {
  /** Days from the due date: negative before it, positive after. */
  offsetDays: number;
  /** `YYYY-MM-DD`. */
  date: string;
}

/** The dates an invoice due on `due` would be reminded on. */
export interface CadenceSample {
  due: string;
  dates: CadenceSampleDate[];
  /** How the cadence goes on past the last date, or `null` when it does not. */
  then: string | null;
}

/**
 * A cadence as the editor holds it: the text in each field, so typing `7,`
 * on the way to `7, 3` is never reformatted under the cursor.
 */
export interface CadenceDraft {
  before: string;
  after: string;
  repeat: boolean;
  every: string;
  stop: 'paid' | 'days';
  stopAfterDays: string;
}

/** The editor field a problem belongs to. */
export type CadenceField = 'before' | 'after' | 'every' | 'stopAfterDays';

export type CadenceParse =
  { ok: true; cadence: ReminderCadence } | { ok: false; field: CadenceField; message: string };

const WHOLE = /^\d+$/;

/** The editor's text for a stored cadence. */
export function draftOfCadence(cadence: ReminderCadence): CadenceDraft {
  return {
    before: [...cadence.before].sort((a, b) => b - a).join(', '),
    after: [...cadence.after].sort((a, b) => a - b).join(', '),
    repeat: cadence.every !== null,
    every: cadence.every === null ? '7' : String(cadence.every),
    stop: cadence.stopAfterDays === null ? 'paid' : 'days',
    stopAfterDays: cadence.stopAfterDays === null ? '' : String(cadence.stopAfterDays),
  };
}

function parseList(text: string, field: CadenceField): CadenceParse | number[] {
  const parts = text
    .split(/[,\s]+/)
    .map((part) => part.trim())
    .filter((part) => part !== '');
  for (const part of parts) {
    if (!WHOLE.test(part)) {
      return {
        ok: false,
        field,
        message: `“${part}” is not a whole number of days. Separate several with commas.`,
      };
    }
  }
  return parts.map(Number);
}

function parseDays(text: string, field: CadenceField, what: string): CadenceParse | number {
  const value = text.trim();
  if (!WHOLE.test(value)) {
    return {
      ok: false,
      field,
      message: `${what} needs a whole number of days.`,
    };
  }
  return Number(value);
}

/**
 * The cadence the editor's text describes, or the first field whose text is
 * not one. Only the shape is checked here: ranges, repeats and the rest are
 * the server's to refuse, in its own words.
 */
export function cadenceOfDraft(draft: CadenceDraft): CadenceParse {
  const before = parseList(draft.before, 'before');
  if (!Array.isArray(before)) return before;
  const after = parseList(draft.after, 'after');
  if (!Array.isArray(after)) return after;
  let every: number | null = null;
  let stopAfterDays: number | null = null;
  if (draft.repeat) {
    const parsed = parseDays(draft.every, 'every', 'Repeating');
    if (typeof parsed !== 'number') return parsed;
    every = parsed;
    if (draft.stop === 'days') {
      const stop = parseDays(draft.stopAfterDays, 'stopAfterDays', 'Stopping');
      if (typeof stop !== 'number') return stop;
      stopAfterDays = stop;
    }
  }
  return { ok: true, cadence: { before, after, every, stopAfterDays } };
}

/** Whether two drafts describe the same text in every field that counts. */
export function sameDraft(a: CadenceDraft, b: CadenceDraft): boolean {
  const norm = (d: CadenceDraft) => {
    const parsed = cadenceOfDraft(d);
    if (!parsed.ok) return JSON.stringify(d);
    const { before, after, every, stopAfterDays } = parsed.cadence;
    const sorted = (days: number[]) => [...days].sort((x, y) => x - y);
    return JSON.stringify([sorted(before), sorted(after), every, stopAfterDays]);
  };
  return norm(a) === norm(b);
}
