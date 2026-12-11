import { describe, it, expect } from 'vitest';
import { readFileSync, readdirSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

/**
 * iOS Safari zooms the page when someone focuses a field whose text is under
 * 16px, and an SPA never reloads to undo it: zoom in on the sign-in form and
 * the dashboard behind it opens wider than the phone. `@nigel/theme` answers
 * with `--nc-font-size-field-floor`, 16px on a touch screen and nothing under
 * a mouse, and every field has to read it.
 *
 * A Web Awesome field reads it through `--wa-form-control-value-font-size`, so
 * a component that sets that token has to keep the floor in it. A native
 * input, textarea or select that sets its own font has to name the floor (or
 * the token) in the same rule. Both are checked here by scanning the source,
 * across the app and `@nigel/ui`.
 */
const here = dirname(fileURLToPath(import.meta.url));
const appSrc = resolve(here, '../');
const uiSrc = resolve(here, '../../../../packages/ui/src');

/** The client dialog's address field, left to the branch redesigning it. */
const EXEMPT = ['wc-client-form.ts'];

function walk(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      if (entry.name === 'node_modules' || entry.name === 'dist') continue;
      out.push(...walk(full));
    } else if (
      entry.name.endsWith('.ts') &&
      !entry.name.endsWith('.test.ts') &&
      !entry.name.endsWith('.preview.ts') &&
      !EXEMPT.includes(entry.name)
    ) {
      out.push(full);
    }
  }
  return out;
}

const FLOOR = '--nc-font-size-field-floor';

/** An input, textarea or select element selector that takes typed text. */
const TEXT_FIELD =
  /(^|[\s,>+~(])(input|textarea|select)(?![-\w])(?!\[type=['"]?(checkbox|radio|file|range|color))/;

export function fieldRuleOffenders(text: string): string[] {
  const offenders: string[] = [];
  for (const [, selector, body] of text.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    const sel = selector.trim().split('\n').pop()!.trim();
    if (/::(placeholder|part)/.test(sel) || !TEXT_FIELD.test(sel)) continue;
    if (!/(^|[\s;])font(-size)?\s*:/.test(body)) continue;
    if (body.includes(FLOOR) || body.includes('var(--wa-form-control-value-font-size)')) continue;
    offenders.push(sel);
  }
  for (const [decl] of text.matchAll(/--wa-form-control-value-font-size\s*:[^;]*;/g)) {
    if (!decl.includes(FLOOR)) offenders.push(decl);
  }
  return offenders;
}

describe('field font floor', () => {
  it('flags a native field that sets its own font without the floor', () => {
    expect(fieldRuleOffenders('input { font: inherit; }')).toEqual(['input']);
    expect(fieldRuleOffenders("input[type='text'] { font-size: 13px; }")).toHaveLength(1);
    expect(fieldRuleOffenders('--wa-form-control-value-font-size: 13px;')).toHaveLength(1);
  });

  it('passes fields that read the floor, and controls that take no typing', () => {
    expect(
      fieldRuleOffenders('textarea { font: inherit; font-size: max(1em, var(--nc-font-size-field-floor)); }'),
    ).toEqual([]);
    expect(fieldRuleOffenders("input[type='radio'] { font: inherit; }")).toEqual([]);
    expect(fieldRuleOffenders('input::placeholder { font-size: 12px; }')).toEqual([]);
    expect(fieldRuleOffenders('.input-row { font-size: 12px; }')).toEqual([]);
  });

  it('is read by every field in the app and @nigel/ui', () => {
    const offenders = [...walk(appSrc), ...walk(uiSrc)].flatMap((file) =>
      fieldRuleOffenders(readFileSync(file, 'utf8')).map(
        (rule) => `${relative(resolve(here, '../../../..'), file)}: ${rule}`,
      ),
    );
    expect(offenders, 'fields without the 16px touch floor').toEqual([]);
  });
});
