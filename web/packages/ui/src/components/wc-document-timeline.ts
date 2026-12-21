import { LitElement, html, css, nothing } from "lit";
import { customElement, property } from "lit/decorators.js";

export interface TimelineRecipient {
  role: "signer" | "collaborator" | "cc";
  name: string;
  email: string;
}

export interface TimelineEvent {
  kind: "signature" | "change_request" | "reminder";
  role: "client" | "countersign" | null;
  name: string;
  email: string | null;
  method: "online" | "manual";
  at: string;
  typedName: string | null;
  /** The role the signer signed in, when they gave one. */
  title: string | null;
  ip: string | null;
  userAgent: string | null;
  note: string | null;
  /** Who a reminder was emailed to, for a `reminder` event. */
  recipientRole?: "signer" | "collaborator" | "cc";
}

export interface TimelineVersion {
  number: number;
  checksum: string;
  sentAt: string | null;
  createdAt: string;
  recipients: TimelineRecipient[];
  events: TimelineEvent[];
  /** The greeting the version's emails opened with, when they had one. */
  message?: string | null;
}

function eventVerb(event: TimelineEvent): string {
  if (event.kind === "change_request") return "Changes requested";
  return event.role === "countersign" ? "Countersigned" : "Accepted";
}

@customElement("wc-document-timeline")
export class WcDocumentTimeline extends LitElement {
  static styles = css`
    :host {
      display: block;
      font-family: var(--wa-font-family-sans);
      color: var(--wa-color-text);
    }

    section {
      padding: var(--wa-space-m) 0;
      border-top: 1px solid var(--wa-color-border);
    }

    section:first-child {
      border-top: 0;
    }

    h3 {
      margin: 0 0 var(--wa-space-2xs);
      font-size: var(--wa-font-size-m);
    }

    code {
      font-family: var(--wa-font-family-mono);
      font-size: var(--wa-font-size-s);
      overflow-wrap: anywhere;
    }

    .meta,
    .evidence {
      margin: 0;
      color: var(--wa-color-muted);
      font-size: var(--wa-font-size-s);
      overflow-wrap: anywhere;
    }

    ul {
      margin: var(--wa-space-xs) 0;
      padding: 0;
      list-style: none;
      font-size: var(--wa-font-size-s);
    }

    ul.events {
      font-size: var(--wa-font-size-m);
    }

    li.event {
      margin: var(--wa-space-xs) 0;
    }

    .role {
      color: var(--wa-color-muted);
      text-transform: capitalize;
    }

    .message {
      margin: var(--wa-space-xs) 0;
      font-size: var(--wa-font-size-s);
    }

    .message .label {
      color: var(--wa-color-muted);
    }

    .message .note {
      user-select: text;
      -webkit-user-select: text;
    }

    .note {
      margin: var(--wa-space-2xs) 0 0;
      padding-left: var(--wa-space-s);
      border-left: 2px solid var(--wa-color-border);
      white-space: pre-wrap;
      overflow-wrap: anywhere;
    }
  `;

  /** Newest first. */
  @property({ attribute: false })
  versions: TimelineVersion[] = [];

  private renderReminder(event: TimelineEvent) {
    const who = event.recipientRole ? ` (${event.recipientRole})` : "";
    return html`
      <li class="event" data-event data-reminder>
        <div>Reminder emailed to ${event.name}${who} — ${event.at}</div>
      </li>
    `;
  }

  private renderEvent(event: TimelineEvent) {
    if (event.kind === "reminder") return this.renderReminder(event);
    const evidence =
      event.method === "online"
        ? [
            event.typedName ? `Typed name ${event.typedName}` : null,
            event.ip ? `IP ${event.ip}` : null,
            event.userAgent ? `Agent ${event.userAgent}` : null,
          ].filter((part) => part !== null)
        : [];
    return html`
      <li class="event" data-event>
        <div>
          ${eventVerb(event)} by
          ${event.name}${event.title ? `, ${event.title}` : ""} —
          ${event.method}, ${event.at}
        </div>
        ${
          evidence.length > 0
            ? html`<p class="evidence" data-evidence>
                ${evidence.join(" · ")}
              </p>`
            : nothing
        }
        ${event.note ? html`<p class="note">${event.note}</p>` : nothing}
      </li>
    `;
  }

  private renderVersion(version: TimelineVersion) {
    const id = `version-${version.number}`;
    return html`
      <section aria-labelledby=${id}>
        <h3 id=${id}>Version ${version.number}</h3>
        <p class="meta">
          <code>${version.checksum}</code>
          · ${version.sentAt ? `Sent ${version.sentAt}` : "Draft — not sent"}
        </p>
        ${
          version.recipients.length > 0
            ? html`<ul class="recipients">
                ${version.recipients.map(
                  (r) =>
                    html`<li>
                      <span class="role">${r.role}</span> ${r.name} ${r.email}
                    </li>`,
                )}
              </ul>`
            : nothing
        }
        ${
          version.message
            ? html`<div class="message" data-message>
                <span class="label">Message sent</span>
                <p class="note">${version.message}</p>
              </div>`
            : nothing
        }
        ${
          version.events.length > 0
            ? html`<ul class="events">
                ${version.events.map((event) => this.renderEvent(event))}
              </ul>`
            : nothing
        }
      </section>
    `;
  }

  render() {
    return html`${this.versions.map((version) => this.renderVersion(version))}`;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    "wc-document-timeline": WcDocumentTimeline;
  }
}
