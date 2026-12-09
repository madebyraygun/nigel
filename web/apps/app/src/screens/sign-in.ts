import { LitElement, html, css } from 'lit';
import { customElement, property, state } from 'lit/decorators.js';
import '@nigel/ui';
import type {
  NcChangePasswordDetail,
  NcLoginStep,
  NcSignInCodeDetail,
  NcSignInDetail,
  WcLoginCard,
} from '@nigel/ui';

import { appSignInRequired } from '../api/index.js';
import { getAppStore, type AppStore } from '../state/app-store.js';
import type { Refusal, SignInInput } from '../state/session.js';

/**
 * Which gate the app is holding: no session, a temporary password to replace,
 * or a signed-in user the server's role check refuses the books.
 */
export type SignInPhase = 'sign-in' | 'change-password' | 'no-access';

/** A sign-in the server took, followed by a `me` that could not be read at all. */
export const ACCOUNT_UNREADABLE = "Signed in, but your account couldn't be loaded. Try again.";

/** A sign-in the server took, followed by a session the browser did not keep. */
export const COOKIE_REFUSED =
  "Signed in, but this browser didn't keep the session. Check that cookies are allowed, and use the https address.";

/**
 * The sign-in gate for a shared server, and the must-change-password step
 * that follows a temporary password.
 *
 * Rendered instead of the app shell, like the unlock gate, so no screen
 * exists that could fetch data before a session does. After a session ends
 * mid-use it sits in front of the shell instead, which `nigel-app` keeps
 * hidden and inert; the hash is left alone either way, so signing back in
 * returns the user to the screen they were on.
 *
 * The password typed on the first step is held here, in memory only, once a
 * step after it needs it: the two-step code is sent with the email and
 * password again, and the change-password step proves the temporary password
 * the user has just typed rather than asking for it a second time. An attempt
 * that is refused or told to wait drops it, and so does every way out.
 */
@customElement('nigel-sign-in-screen')
export class NigelSignInScreen extends LitElement {
  static styles = css`
    :host {
      display: grid;
      place-items: center;
      min-height: 100vh;
      min-height: 100dvh;
      padding: var(--wa-space-l, 16px);
      box-sizing: border-box;
      background: var(--wa-color-bg);
    }
  `;

  @property({ type: String })
  phase: SignInPhase = 'sign-in';

  @state() private step: NcLoginStep = 'credentials';
  @state() private email = '';
  @state() private error = '';
  @state() private busy = false;
  @state() private waitSeconds = 0;

  private heldPassword: string | null = null;
  /** When the server's wait ends, by the clock: ticks only redraw it, so a sleep cannot stretch it. */
  private waitUntil = 0;
  private ticker: ReturnType<typeof setInterval> | null = null;
  private store: AppStore = getAppStore();

  connectedCallback(): void {
    super.connectedCallback();
    // A session that expired mid-use leaves who it belonged to behind; the
    // same person signing back in should not have to type their email again.
    this.email = this.store.session.principal.get()?.user?.email ?? '';
  }

  disconnectedCallback(): void {
    this.stopWait();
    this.heldPassword = null;
    super.disconnectedCallback();
  }

  protected willUpdate(): void {
    if (this.phase === 'change-password' || this.phase === 'no-access') this.step = this.phase;
    else if (this.step === 'change-password' || this.step === 'no-access') {
      this.step = 'credentials';
    }
  }

  protected updated(changed: Map<string, unknown>): void {
    if (changed.has('step')) this.card()?.focusInput();
  }

  private card(): WcLoginCard | null {
    return this.shadowRoot?.querySelector('wc-login-card') ?? null;
  }

  private startWait(ms: number): void {
    this.stopWait();
    this.waitUntil = Date.now() + ms;
    this.waitSeconds = Math.max(1, Math.ceil(ms / 1000));
    this.ticker = setInterval(() => {
      this.waitSeconds = Math.max(0, Math.ceil((this.waitUntil - Date.now()) / 1000));
      if (this.waitSeconds === 0) this.stopWait();
    }, 1000);
  }

  private stopWait(): void {
    if (this.ticker !== null) {
      clearInterval(this.ticker);
      this.ticker = null;
    }
    this.waitSeconds = 0;
  }

  private showRefusal(refusal: Refusal): void {
    this.error = refusal.message;
    if (refusal.kind === 'wait') this.startWait(refusal.retryAfterMs);
  }

  /** Who is signed in, then the status; the gate holds until `me` proves the session. */
  private async continueSignedIn(): Promise<void> {
    await this.store.start();
    if (appSignInRequired.get()) {
      this.heldPassword = null;
      this.step = 'credentials';
      // A `me` that failed outright is not a refused cookie; say which it was.
      const failed = this.store.session.principalError.get();
      this.error = failed ? `${ACCOUNT_UNREADABLE} ${failed}` : COOKIE_REFUSED;
    }
  }

  private async attempt(input: SignInInput): Promise<void> {
    this.busy = true;
    this.error = '';
    const outcome = await this.store.session.signIn(input);

    if (outcome.ok) {
      this.stopWait();
      this.heldPassword = outcome.mustChangePassword ? input.password : null;
      // A different user: the page is starting over, and stays busy until it does.
      if (outcome.restarting) return;
      await this.continueSignedIn();
      this.busy = false;
      return;
    }
    this.busy = false;
    switch (outcome.kind) {
      case 'code':
        this.heldPassword = input.password;
        this.step = 'code';
        return;
      case 'wait':
        this.heldPassword = null;
        this.showRefusal(outcome);
        return;
      case 'refused':
        // A wrong code is tried again with the same password; a wrong password is not kept.
        if (input.code === undefined) this.heldPassword = null;
        this.showRefusal(outcome);
        return;
      default:
        outcome satisfies never;
    }
  }

  private handleSignIn = (event: CustomEvent<NcSignInDetail>) => {
    this.email = event.detail.email;
    void this.attempt({ email: this.email, password: event.detail.password });
  };

  private handleCode = (event: CustomEvent<NcSignInCodeDetail>) => {
    if (this.heldPassword === null) {
      this.step = 'credentials';
      return;
    }
    void this.attempt({ email: this.email, password: this.heldPassword, code: event.detail.code });
  };

  private handleBack = () => {
    this.heldPassword = null;
    this.error = '';
    this.step = 'credentials';
  };

  private handleChangePassword = async (event: CustomEvent<NcChangePasswordDetail>) => {
    const current = event.detail.currentPassword ?? this.heldPassword;
    if (current === null) return;
    this.busy = true;
    this.error = '';
    const outcome = await this.store.session.changeOwnPassword(current, event.detail.newPassword);
    this.busy = false;
    if (!outcome.ok) {
      this.showRefusal(outcome);
      return;
    }
    this.heldPassword = null;
    this.stopWait();
    await this.continueSignedIn();
  };

  private handleSignOut = async () => {
    this.heldPassword = null;
    const outcome = await this.store.session.signOut();
    if (!outcome.ok) this.error = outcome.message;
  };

  render() {
    return html`
      <wc-login-card
        step=${this.step}
        email=${this.email}
        error=${this.error}
        ?busy=${this.busy}
        .waitSeconds=${this.waitSeconds}
        ?needs-current=${this.step === 'change-password' && this.heldPassword === null}
        @nc-sign-in=${this.handleSignIn}
        @nc-sign-in-code=${this.handleCode}
        @nc-sign-in-back=${this.handleBack}
        @nc-change-password=${this.handleChangePassword}
        @nc-sign-out=${this.handleSignOut}
      ></wc-login-card>
    `;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'nigel-sign-in-screen': NigelSignInScreen;
  }
}
