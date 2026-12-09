import { confirmDialog } from '@nigel/ui';
import { signal } from '../mixins/signal-watcher.js';

/**
 * Edits a screen holds that are not stored yet, and what to ask before they
 * are thrown away.
 *
 * A screen with a draft sets this while the draft differs from what is stored
 * and clears it when it does not, or when it goes away. `nigel-app` asks
 * `confirmDiscard` before anything that would remount the screen — a route
 * change from the sidebar, the palette or the address bar, or Refresh.
 * Closing the window is the screen's own `beforeunload`, since no dialog of
 * ours can run then.
 */
export interface UnsavedChanges {
  /** The question, e.g. "Discard unsaved letterhead changes?". */
  heading: string;
  /** What is lost, said under it. */
  message: string;
}

const pending = signal<UnsavedChanges | null>(null);

export function unsavedChanges(): UnsavedChanges | null {
  return pending.get();
}

export function setUnsavedChanges(changes: UnsavedChanges | null): void {
  pending.set(changes);
}

/**
 * Whether it is fine to throw the pending edits away: true at once when there
 * are none, otherwise the answer to the confirm dialog. A yes clears the
 * record, so the screen's own teardown has nothing left to ask about.
 */
export async function confirmDiscard(): Promise<boolean> {
  const changes = pending.get();
  if (!changes) return true;
  const confirmed = await confirmDialog({
    heading: changes.heading,
    message: changes.message,
    confirmLabel: 'Discard',
    cancelLabel: 'Keep editing',
    variant: 'danger',
  });
  if (confirmed) pending.set(null);
  return confirmed;
}

let leaving = false;

/**
 * The page is about to start over on purpose — a sign-out, or a different
 * user signing in — and what was unsaved is not this person's to keep. A
 * screen's `beforeunload` checks this, so the reload is not met with a
 * "Leave site?" that could leave the page half gone.
 */
export function allowUnload(): void {
  leaving = true;
  pending.set(null);
}

export function unloadAllowed(): boolean {
  return leaving;
}

/** Test seam. */
export function resetUnloadAllowed(): void {
  leaving = false;
}
