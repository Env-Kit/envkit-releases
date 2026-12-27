/**
 * Thin client for Mailpit's REST API (v1), called from main so the renderer
 * (file:// origin) isn't blocked by CORS. Everything is localhost-only and
 * short-timeout; a stopped Mailpit surfaces as a rejected promise the page
 * already handles with its "not running" state.
 */

export interface MailpitAddress {
  Name: string;
  Address: string;
}

export interface MailpitSummary {
  ID: string;
  Read: boolean;
  From: MailpitAddress | null;
  To: MailpitAddress[] | null;
  Subject: string;
  Created: string;
  Size: number;
  Attachments: number;
  Snippet: string;
}

export interface MailpitList {
  total: number;
  unread: number;
  messages: MailpitSummary[];
}

export interface MailpitPart {
  PartID: string;
  FileName: string;
  ContentType: string;
  ContentID?: string;
  Size: number;
}

export interface MailpitMessage {
  ID: string;
  From: MailpitAddress | null;
  To: MailpitAddress[] | null;
  Cc: MailpitAddress[] | null;
  Bcc: MailpitAddress[] | null;
  ReplyTo: MailpitAddress[] | null;
  Subject: string;
  Date: string;
  Text: string;
  HTML: string;
  Size: number;
  Attachments: MailpitPart[] | null;
  /** Images shown inside the HTML, as `cid:<ContentID>`. */
  Inline?: MailpitPart[] | null;
}
