import { describe, it, expect } from 'vitest';
import { typographyCss } from '../src/tokens/typography.js';
import { waContractCss } from '../src/tokens/wa-contract.js';
import { controlsCss } from '../src/controls.js';

describe('field font floor', () => {
  const typography = typographyCss.cssText;

  it('is nothing under a mouse and 16px on a touch screen', () => {
    expect(typography).toMatch(/--nc-font-size-field-floor:\s*0px;/);
    expect(typography).toMatch(
      /@media \(pointer: coarse\)\s*\{\s*:root\s*\{\s*--nc-font-size-field-floor:\s*16px;/,
    );
  });

  it('is what a Web Awesome field sets its value in, at the least', () => {
    expect(waContractCss.cssText).toMatch(
      /--wa-form-control-value-font-size:\s*max\(var\(--wa-font-size-base\),\s*var\(--nc-font-size-field-floor\)\);/,
    );
  });

  it('holds wa-textarea and wa-select, which set their text from the host, to the floor', () => {
    expect(controlsCss.cssText).toMatch(
      /wa-textarea::part\(textarea\),\s*wa-select::part\(display-input\)\s*\{\s*font-size:\s*max\(1em,\s*var\(--nc-font-size-field-floor\)\);/,
    );
  });
});
