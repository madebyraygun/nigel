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

import { getAppStore, type AppStore } from '../state/app-store.js';
import type { SignInInput } from '../state/session.js';

/** Which gate the app is holding: no session, or a temporary password to replace. */
export type SignInPhase = 'sign-in' | 'change-password';

/**
 * The sign-in gate for a shared server, and the must-change-password step
 * that follows a temporary password.
 *
 * Rendered instead of the app shell, like the unlock gate, so no screen
 * exists that could fetch data before a session does. The hash is left
 * alone, so signing in — again, after a session expired mid-use — returns
 * the user to the screen they were on.
 *
 * The password typed on the first step is held here, in memory only, for as
 * long as the steps after it need it: the two-step code is sent with the
 * email and password again, and the change-password step proves the
 * temporary password the user has just typed rather than asking for it a
 * second time. It is dropped as soon as neither needs it.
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
    if (this.phase === 'change-password') this.step = 'change-password';
    else if (this.step === 'change-password') this.step = 'credentials';
  }

  protected updated(changed: Map<string, unknown>): void {
    if (changed.has('step')) this.card()?.focusInput();
  }

  private card(): WcLoginCard | null {
    return this.shadowRoot?.querySelector('wc-login-card') ?? null;
  }

  private startWait(ms: number): void {
    this.stopWait();
    this.waitSeconds = Math.max(1, Math.ceil(ms / 1000));
    this.ticker = setInterval(() => {
      this.waitSeconds = Math.max(0, this.waitSeconds - 1);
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

  private async attempt(input: SignInInput): Promise<void> {
    this.busy = true;
    this.error = '';
    const outcome = await this.store.session.signIn(input);
    this.busy = false;

    if (outcome.ok) {
      this.stopWait();
      if (!outcome.mustChangePassword) this.heldPassword = null;
      // The phase moves off sign-in with the transport signal; the status is
      // what the gates after this one are decided on.
      await this.store.start();
      return;
    }
    switch (outcome.kind) {
      case 'code':
        this.step = 'code';
        return;
      case 'wait':
        this.error = outcome.message;
        this.startWait(outcome.retryAfterMs);
        return;
      case 'refused':
        this.error = outcome.message;
        return;
      default:
        outcome satisfies never;
    }
  }

  private handleSignIn = (event: CustomEvent<NcSignInDetail>) => {
    this.email = event.detail.email;
    this.heldPassword = event.detail.password;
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
      this.error = outcome.message;
      return;
    }
    this.heldPassword = null;
    await this.store.start();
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
