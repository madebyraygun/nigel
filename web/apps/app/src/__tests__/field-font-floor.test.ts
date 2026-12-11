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
 * a component that sets that token has to keep the floor in it. A rule that
 * sets the font of a text field has to end on a font declaration that names
 * the floor (or the token). A text field is a native input, textarea or
 * select — by element, or by a class or id the same file puts on one — or a
 * Web Awesome field's `::part(input)`, `::part(textarea)` or
 * `::part(display-input)`.
 *
 * This reads source text, not a rendered page. A native field with no font
 * rule at all, or one styled from another file, is not seen here.
 */
const here = dirname(fileURLToPath(import.meta.url));
const appSrc = resolve(here, '../');
const uiSrc = resolve(here, '../../../../packages/ui/src');
const themeSrc = resolve(here, '../../../../packages/theme/src');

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
      !entry.name.endsWith('.preview.ts')
    ) {
      out.push(full);
    }
  }
  return out;
}

const FLOOR = '--nc-font-size-field-floor';
const NOT_TYPED = /type=['"]?(checkbox|radio|file|range|color|hidden)\b/;
const NATIVE_FIELD_TAG = /<(input|textarea|select)\b[^>]*>/g;
const FIELD_PART = /::part\((input|textarea|display-input)\)/;

/** The classes and ids this file puts on a native field that takes typing. */
function fieldHooks(text: string): { classes: Set<string>; ids: Set<string> } {
  const classes = new Set<string>();
  const ids = new Set<string>();
  for (const [tag] of text.matchAll(NATIVE_FIELD_TAG)) {
    if (NOT_TYPED.test(tag)) continue;
    for (const c of tag.match(/\bclass=["']([^"'$]*)["']/)?.[1].split(/\s+/) ?? []) {
      if (c) classes.add(c);
    }
    const id = tag.match(/\bid=["']([^"'$]+)["']/)?.[1];
    if (id) ids.add(id);
  }
  return { classes, ids };
}

function isFieldSelector(selector: string, hooks: ReturnType<typeof fieldHooks>): boolean {
  if (/::placeholder/.test(selector)) return false;
  if (FIELD_PART.test(selector)) return true;
  if (/::part\(/.test(selector)) return false;
  const subject = selector.split(/[\s>+~]+/).pop() ?? '';
  if (NOT_TYPED.test(subject)) return false;
  if (/^(input|textarea|select)(?![-\w])/.test(subject)) return true;
  const classes = [...subject.matchAll(/\.([-\w]+)/g)].map((m) => m[1]);
  const ids = [...subject.matchAll(/#([-\w]+)/g)].map((m) => m[1]);
  return classes.some((c) => hooks.classes.has(c)) || ids.some((i) => hooks.ids.has(i));
}

export function fieldRuleOffenders(source: string): string[] {
  const text = source.replace(/\/\*[\s\S]*?\*\//g, '');
  const hooks = fieldHooks(text);
  const offenders: string[] = [];
  for (const [, prelude, body] of text.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    const selectors = prelude
      .split('`')
      .pop()!
      .split(',')
      .map((s) => s.trim())
      .filter((s) => isFieldSelector(s, hooks));
    if (selectors.length === 0) continue;
    const fonts = body
      .split(';')
      .map((d) => d.trim())
      .filter((d) => /^font(-size)?\s*:/.test(d));
    const last = fonts.at(-1);
    if (last === undefined) continue;
    if (last.includes(FLOOR) || last.includes('var(--wa-form-control-value-font-size)')) continue;
    offenders.push(selectors.join(', '));
  }
  for (const [decl] of text.matchAll(/--wa-form-control-value-font-size\s*:[^;]*;/g)) {
    if (!decl.includes(FLOOR)) offenders.push(decl);
  }
  return offenders;
}

const FLOORED = 'font-size: max(1em, var(--nc-font-size-field-floor))';

describe('field font floor', () => {
  it('flags a native field that sets its own font without the floor', () => {
    expect(fieldRuleOffenders('input { font: inherit; }')).toEqual(['input']);
    expect(fieldRuleOffenders("input[type='text'] { font-size: 13px; }")).toHaveLength(1);
    expect(fieldRuleOffenders('input.native { font: inherit; }')).toHaveLength(1);
    expect(fieldRuleOffenders('--wa-form-control-value-font-size: 13px;')).toHaveLength(1);
  });

  it('flags a class or id the file puts on a native field', () => {
    const source = 'html`<textarea class="notes"></textarea><input id="q" type="text" />`';
    expect(fieldRuleOffenders(`${source} css\`.notes { font: inherit; }\``)).toHaveLength(1);
    expect(fieldRuleOffenders(`${source} css\`#q { font-size: 13px; }\``)).toHaveLength(1);
    expect(fieldRuleOffenders(`${source} css\`.notes { ${FLOORED}; }\``)).toEqual([]);
  });

  it('flags the field wherever it sits in a selector list', () => {
    expect(fieldRuleOffenders('textarea,\n.other { font: inherit; }')).toHaveLength(1);
    expect(fieldRuleOffenders('.a, textarea, .b { font: inherit; }')).toHaveLength(1);
  });

  it("flags a Web Awesome field's text part set without the floor", () => {
    expect(fieldRuleOffenders('wa-input::part(input) { font-size: 13px; }')).toHaveLength(1);
    expect(fieldRuleOffenders('wa-textarea::part(textarea) { font: inherit; }')).toHaveLength(1);
    expect(fieldRuleOffenders('wa-select::part(display-input) { font-size: 1em; }')).toHaveLength(1);
    expect(fieldRuleOffenders(`wa-textarea::part(textarea) { ${FLOORED}; }`)).toEqual([]);
  });

  it('reads the declaration that wins, not a mention', () => {
    expect(
      fieldRuleOffenders('input { /* --nc-font-size-field-floor */ font: inherit; }'),
    ).toHaveLength(1);
    expect(fieldRuleOffenders(`textarea { ${FLOORED}; font: inherit; }`)).toHaveLength(1);
    expect(fieldRuleOffenders(`textarea { font: inherit; ${FLOORED}; }`)).toEqual([]);
  });

  it('passes controls that take no typing, placeholders and look-alike classes', () => {
    expect(fieldRuleOffenders("input[type='radio'] { font: inherit; }")).toEqual([]);
    expect(fieldRuleOffenders('input::placeholder { font-size: 12px; }')).toEqual([]);
    expect(fieldRuleOffenders('.input-row { font-size: 12px; }')).toEqual([]);
    expect(fieldRuleOffenders('wa-button::part(base) { font-size: 12px; }')).toEqual([]);
  });

  it('is read by every field in the app, @nigel/ui and @nigel/theme', () => {
    const offenders = [...walk(appSrc), ...walk(uiSrc), ...walk(themeSrc)].flatMap((file) =>
      fieldRuleOffenders(readFileSync(file, 'utf8')).map(
        (rule) => `${relative(resolve(here, '../../../..'), file)}: ${rule}`,
      ),
    );
    expect(offenders, 'fields without the 16px touch floor').toEqual([]);
  });
});
