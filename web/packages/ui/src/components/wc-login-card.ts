import { LitElement, html, css, nothing } from 'lit';
import { customElement, property, query, queryAll } from 'lit/decorators.js';
import '@awesome.me/webawesome/dist/components/input/input.js';
import '@awesome.me/webawesome/dist/components/button/button.js';
import './wc-wordmark.js';
import { controlsCss } from '@nigel/theme';

/** Which question the card is asking. */
export type NcLoginStep = 'credentials' | 'code' | 'change-password' | 'no-access';

/** `nc-sign-in`: the email and password from the first step. */
export interface NcSignInDetail {
  email: string;
  password: string;
}

/** `nc-sign-in-code`: the six digits. */
export interface NcSignInCodeDetail {
  code: string;
}

/**
 * `nc-change-password`. `currentPassword` is present only when the card
 * asked for it, which it does when it was not handed the temporary password
 * the user just signed in with.
 */
export interface NcChangePasswordDetail {
  currentPassword?: string;
  newPassword: string;
}

type Field = HTMLElement & { value: string; focus(): void };

/**
 * The sign-in gate for a shared server: wordmark, Email, Password, Sign in;
 * then a six-digit code when the account has two-step on; then, after a
 * temporary password, a new password typed twice. A signed-in user the books
 * are not open to gets the `no-access` step: who they are, and Sign out.
 *
 * It shows no book or company name — nothing about the books is shown before
 * sign-in. Passwords live in their inputs and in the one event that carries
 * them, are cleared the moment it is sent, and are never reflected to an
 * attribute or kept in a property.
 */
@customElement('wc-login-card')
export class WcLoginCard extends LitElement {
  static styles = [
    controlsCss,
    css`
      :host {
        display: block;
        max-width: 26rem;
        width: 100%;
        box-sizing: border-box;
        padding: var(--wa-space-xl);
        background: var(--wa-color-surface);
        border: 1px solid var(--wa-color-border);
        border-radius: var(--wa-radius-l);
        font-family: var(--wa-font-family-sans);
        color: var(--wa-color-text);
      }

      .brand {
        display: flex;
        justify-content: center;
        margin-bottom: var(--wa-space-l);
      }

      wc-wordmark {
        --nc-wordmark-size: 7px;
        --nc-wordmark-leading: 1.18;
        --nc-wordmark-weight: 600;
      }

      h1 {
        margin: 0 0 var(--wa-space-2xs);
        font-size: var(--wa-font-size-lg);
        font-weight: var(--wa-font-weight-semibold);
      }

      .hint {
        margin: 0 0 var(--wa-space-m);
        color: var(--wa-color-muted);
        font-size: var(--wa-font-size-s);
      }

      .who {
        user-select: text;
        -webkit-user-select: text;
        color: var(--wa-color-text);
      }

      form {
        display: grid;
        gap: var(--wa-space-m);
      }

      .status {
        min-height: 1.25rem;
        font-size: var(--wa-font-size-s);
      }

      .error {
        color: var(--wa-color-danger);
        margin: 0;
      }

      .wait {
        color: var(--wa-color-muted);
        margin: var(--wa-space-2xs) 0 0;
      }

      .actions {
        display: flex;
        gap: var(--wa-space-s);
        justify-content: space-between;
        align-items: center;
      }

      .actions wa-button[type='submit'] {
        margin-inline-start: auto;
      }
    `,
  ];

  @property({ type: String, reflect: true })
  step: NcLoginStep = 'credentials';

  /** The address typed on the first step, kept for the second and for Back. */
  @property({ type: String })
  email = '';

  /** What the server said about the last attempt, or a rule this card checks itself. */
  @property({ type: String })
  error = '';

  /** A request is in flight; the form is disabled until it answers. */
  @property({ type: Boolean, reflect: true })
  busy = false;

  /**
   * Seconds until the server will take another attempt — a rate limit or a
   * busy server. The form stays disabled while it counts.
   */
  @property({ type: Number, attribute: 'wait-seconds' })
  waitSeconds = 0;

  /**
   * On the change-password step, ask for the temporary password too. The app
   * sets this when it was not handed the one the user just signed in with —
   * a reload between the two steps, say.
   */
  @property({ type: Boolean, attribute: 'needs-current' })
  needsCurrent = false;

  @query('form')
  private form?: HTMLFormElement;

  @queryAll('wa-input')
  private fields?: NodeListOf<Field>;

  /** Put the cursor in the first field of the step on show. */
  focusInput(): void {
    void this.updateComplete.then(() => this.fields?.[0]?.focus());
  }

  private field(name: string): Field | undefined {
    return this.form?.querySelector<Field>(`wa-input[name='${name}']`) ?? undefined;
  }

  private clearSecrets(): void {
    for (const name of ['password', 'code', 'current', 'new', 'again']) {
      const field = this.field(name);
      if (field) field.value = '';
    }
  }

  private get blocked(): boolean {
    return this.busy || this.waitSeconds > 0;
  }

  private emit<T>(type: string, detail: T): void {
    this.dispatchEvent(new CustomEvent<T>(type, { detail, bubbles: true, composed: true }));
  }

  private handleSubmit = (event: Event) => {
    event.preventDefault();
    if (this.blocked) return;
    if (this.step === 'credentials') this.submitCredentials();
    else if (this.step === 'code') this.submitCode();
    else if (this.step === 'change-password') this.submitNewPassword();
  };

  private submitCredentials(): void {
    const email = (this.field('email')?.value ?? '').trim();
    const password = this.field('password')?.value ?? '';
    if (email === '' || password === '') return;
    this.clearSecrets();
    this.emit<NcSignInDetail>('nc-sign-in', { email, password });
  }

  private submitCode(): void {
    const code = (this.field('code')?.value ?? '').replace(/\s+/g, '');
    if (code === '') return;
    this.clearSecrets();
    this.emit<NcSignInCodeDetail>('nc-sign-in-code', { code });
  }

  private submitNewPassword(): void {
    const current = this.needsCurrent ? (this.field('current')?.value ?? '') : undefined;
    const newPassword = this.field('new')?.value ?? '';
    const again = this.field('again')?.value ?? '';
    if (newPassword === '' || (this.needsCurrent && current === '')) return;
    if (newPassword !== again) {
      const field = this.field('again');
      if (field) field.value = '';
      this.error = 'The two passwords don’t match. Type the new one again.';
      field?.focus();
      return;
    }
    this.clearSecrets();
    this.emit<NcChangePasswordDetail>(
      'nc-change-password',
      current === undefined ? { newPassword } : { currentPassword: current, newPassword },
    );
  }

  private handleBack = () => {
    this.clearSecrets();
    this.emit<void>('nc-sign-in-back', undefined);
  };

  private handleSignOut = () => {
    this.clearSecrets();
    this.emit<void>('nc-sign-out', undefined);
  };

  private renderWait() {
    const s = this.waitSeconds;
    const when = s >= 60 ? `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}` : `${s}s`;
    return html`<p class="wait">You can try again in ${when}.</p>`;
  }

  private renderStatus() {
    return html`
      ${this.error ? html`<p class="error">${this.error}</p>` : nothing}
      ${this.waitSeconds > 0 ? this.renderWait() : nothing}
    `;
  }

  private renderCredentials() {
    return html`
      <h1>Sign in</h1>
      <p class="hint">Use the email and password your administrator gave you.</p>
      <wa-input
        name="email"
        type="email"
        label="Email"
        autocomplete="username"
        spellcheck="false"
        value=${this.email}
        ?disabled=${this.blocked}
      ></wa-input>
      <wa-input
        name="password"
        type="password"
        label="Password"
        autocomplete="current-password"
        password-toggle
        ?disabled=${this.blocked}
      ></wa-input>
    `;
  }

  private renderCode() {
    return html`
      <h1>Two-step verification</h1>
      <p class="hint">
        Enter the six-digit code from your authenticator app for
        <span class="who">${this.email}</span>.
      </p>
      <wa-input
        name="code"
        label="Code"
        autocomplete="one-time-code"
        inputmode="numeric"
        maxlength="8"
        spellcheck="false"
        ?disabled=${this.blocked}
      ></wa-input>
    `;
  }

  private renderChangePassword() {
    return html`
      <h1>Choose your password</h1>
      <p class="hint">
        You signed in with a temporary password. Choose your own to continue — at least
        12 characters.
      </p>
      ${this.needsCurrent
        ? html`<wa-input
            name="current"
            type="password"
            label="Temporary password"
            autocomplete="current-password"
            spellcheck="false"
            ?disabled=${this.blocked}
          ></wa-input>`
        : nothing}
      <wa-input
        name="new"
        type="password"
        label="New password"
        autocomplete="new-password"
        password-toggle
        ?disabled=${this.blocked}
      ></wa-input>
      <wa-input
        name="again"
        type="password"
        label="Type it again"
        autocomplete="new-password"
        ?disabled=${this.blocked}
      ></wa-input>
    `;
  }

  private renderNoAccess() {
    return html`
      <h1>No access yet</h1>
      <p class="hint">
        You're signed in as <span class="who">${this.email}</span>, but your account can't open
        these books yet. Ask an admin.
      </p>
    `;
  }

  private renderActions() {
    if (this.step === 'credentials') {
      return html`<div class="actions">
        <wa-button type="submit" variant="brand" ?disabled=${this.blocked}>
          ${this.busy ? 'Signing in…' : 'Sign in'}
        </wa-button>
      </div>`;
    }
    if (this.step === 'code') {
      return html`<div class="actions">
        <wa-button ?disabled=${this.busy} @click=${this.handleBack}>Back</wa-button>
        <wa-button type="submit" variant="brand" ?disabled=${this.blocked}>
          ${this.busy ? 'Checking…' : 'Verify'}
        </wa-button>
      </div>`;
    }
    if (this.step === 'no-access') {
      return html`<div class="actions">
        <wa-button variant="brand" ?disabled=${this.busy} @click=${this.handleSignOut}>
          Sign out
        </wa-button>
      </div>`;
    }
    return html`<div class="actions">
      <wa-button appearance="plain" ?disabled=${this.busy} @click=${this.handleSignOut}>
        Sign out
      </wa-button>
      <wa-button type="submit" variant="brand" ?disabled=${this.blocked}>
        ${this.busy ? 'Saving…' : 'Save and continue'}
      </wa-button>
    </div>`;
  }

  render() {
    const body =
      this.step === 'credentials'
        ? this.renderCredentials()
        : this.step === 'code'
          ? this.renderCode()
          : this.step === 'no-access'
            ? this.renderNoAccess()
            : this.renderChangePassword();
    return html`
      <div class="brand"><wc-wordmark diagonal></wc-wordmark></div>
      <form @submit=${this.handleSubmit} novalidate>
        ${body}
        <div class="status" role="status" aria-live="polite">${this.renderStatus()}</div>
        ${this.renderActions()}
      </form>
    `;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'wc-login-card': WcLoginCard;
  }
  interface HTMLElementEventMap {
    'nc-sign-in': CustomEvent<NcSignInDetail>;
    'nc-sign-in-code': CustomEvent<NcSignInCodeDetail>;
    'nc-change-password': CustomEvent<NcChangePasswordDetail>;
    'nc-sign-in-back': CustomEvent<void>;
    'nc-sign-out': CustomEvent<void>;
  }
}
