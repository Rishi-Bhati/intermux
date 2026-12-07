import { renderMarkdown, renderText, oneLine } from "./markdown";

export interface EmailInput {
  subject: string;
  preview?: string;
  markdown: string;
  /** Name for the greeting, or null. */
  name?: string | null;
  manageUrl?: string;
  unsubscribeUrl?: string;
  footerAddress: string;
  /** Test sends get a visible banner so they are never mistaken for the real thing. */
  test?: boolean;
}

function esc(value: string): string {
  return value.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}

function shell(opts: {
  preview: string;
  body: string;
  banner?: string;
  footerAddress: string;
  reason?: string;
  links?: { manageUrl: string; unsubscribeUrl: string } | null;
}): string {
  const reason = esc(
    opts.reason ?? "You are getting this because you subscribed at intermux.me.",
  );
  const links = opts.links
    ? `
<a href="${esc(opts.links.manageUrl)}" style="color:#3a5aff;text-decoration:none">Change what you get</a> &nbsp;·&nbsp;
<a href="${esc(opts.links.unsubscribeUrl)}" style="color:#3a5aff;text-decoration:none">Unsubscribe</a>`
    : "";

  return `<!doctype html>
<html lang="en"><head><meta charset="utf-8" /><meta name="viewport" content="width=device-width,initial-scale=1" />
<meta name="color-scheme" content="light" /><title></title></head>
<body style="margin:0;padding:0;background:#eef0f3;">
<div style="display:none;max-height:0;overflow:hidden;opacity:0;">${esc(opts.preview)}</div>
<table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="background:#eef0f3;padding:28px 12px;">
<tr><td align="center">
<table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="max-width:600px;background:#ffffff;border:1px solid #e0e2e6;border-radius:6px;">
<tr><td style="padding:26px 30px 8px;">
<table role="presentation" width="100%"><tr>
<td style="font-family:'Helvetica Neue',Arial,sans-serif;font-size:15px;font-weight:700;letter-spacing:-0.01em;color:#0c0d0e;">InterMux</td>
<td align="right" style="font-family:ui-monospace,Menlo,monospace;font-size:11px;color:#8a8f96;">network routing</td>
</tr></table>
</td></tr>
${opts.banner ? `<tr><td style="padding:6px 30px 0;">${opts.banner}</td></tr>` : ""}
<tr><td style="padding:8px 30px 4px;font-family:'Helvetica Neue',Arial,sans-serif;">${opts.body}</td></tr>
<tr><td style="padding:22px 30px 26px;">
<hr style="border:0;border-top:1px solid #e7e8eb;margin:0 0 16px" />
<p style="margin:0 0 8px;font-family:'Helvetica Neue',Arial,sans-serif;font-size:12px;line-height:1.6;color:#8a8f96;">
${reason}${links}
</p>
<p style="margin:0;font-family:'Helvetica Neue',Arial,sans-serif;font-size:12px;line-height:1.6;color:#8a8f96;">${esc(
    opts.footerAddress,
  )}</p>
</td></tr>
</table>
</td></tr></table></body></html>`;
}

export function renderEmail(input: EmailInput): { subject: string; html: string; text: string } {
  const subject = oneLine(input.subject, 200);
  const preview = oneLine(input.preview ?? "", 250);
  const greeting =
    input.name && input.name.trim()
      ? `<p style="margin:0 0 16px;font-size:16px;line-height:1.6;color:#24262b">Hi ${esc(input.name)},</p>`
      : "";

  const banner = input.test
    ? `<p style="margin:0 0 8px;font-family:ui-monospace,Menlo,monospace;font-size:11px;letter-spacing:0.06em;color:#a35a00;background:#fff5e6;border:1px solid #ffd9a3;padding:8px 10px;border-radius:4px;">TEST SEND</p>`
    : "";

  const manage = input.manageUrl ?? "https://intermux.me/subscribe/manage";
  const unsub = input.unsubscribeUrl ?? "https://intermux.me/subscribe/unsubscribe";

  const html = shell({
    preview,
    banner,
    body: `${greeting}${renderMarkdown(input.markdown)}`,
    footerAddress: input.footerAddress,
    links: { manageUrl: manage, unsubscribeUrl: unsub },
  });

  const text = [
    input.name ? `Hi ${input.name},` : "",
    renderText(input.markdown),
    "",
    "—",
    "You are getting this because you subscribed at intermux.me.",
    `Change what you get: ${manage}`,
    `Unsubscribe: ${unsub}`,
    input.footerAddress,
  ]
    .filter(Boolean)
    .join("\n");

  return { subject, html, text };
}

/** Confirmation, welcome, and "already subscribed" messages are built here too. */
export function renderSystemEmail(opts: {
  heading: string;
  body: string;
  actionLabel?: string;
  actionUrl?: string;
  footnote?: string;
  footerAddress: string;
  /** Why this message was sent; system mail has no preference links. */
  reason?: string;
}): { html: string; text: string } {
  const action =
    opts.actionLabel && opts.actionUrl
      ? `<p style="margin:24px 0"><a href="${esc(
          opts.actionUrl,
        )}" style="display:inline-block;background:#3a5aff;color:#ffffff;text-decoration:none;font-family:'Helvetica Neue',Arial,sans-serif;font-size:15px;font-weight:600;padding:12px 20px;border-radius:4px">${esc(
          opts.actionLabel,
        )}</a></p>`
      : "";

  const body =
    `<h2 style="margin:4px 0 14px;font-size:22px;line-height:1.3;color:#0c0d0e;">${esc(opts.heading)}</h2>` +
    `<p style="margin:0 0 12px;font-size:16px;line-height:1.62;color:#24262b">${esc(opts.body)}</p>` +
    action +
    (opts.footnote
      ? `<p style="margin:0;font-size:13px;line-height:1.6;color:#8a8f96">${esc(opts.footnote)}</p>`
      : "");

  const html = shell({
    preview: "",
    body,
    footerAddress: opts.footerAddress,
    reason: opts.reason ?? "You asked InterMux to send this email.",
    links: null,
  });

  const text = [
    opts.heading,
    "",
    opts.body,
    opts.actionUrl ?? "",
    opts.footnote ?? "",
    "",
    opts.reason ?? "You asked InterMux to send this email.",
    opts.footerAddress,
  ]
    .filter(Boolean)
    .join("\n");
  return { html, text };
}
