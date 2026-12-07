import type { Channel } from "./db";
import { esc } from "./http";

export interface LayoutOptions {
  title: string;
  description: string;
  body: string;
  origin: string;
}

const CSS = `
:root {
  color-scheme: dark;
  --bg: #0c0d0e;
  --panel: #121315;
  --line: #1f2123;
  --text: #e9eaeb;
  --muted: #868b91;
  --accent: #3a5aff;
  --accent-hover: #2f4de0;
}
* { box-sizing: border-box; }
html, body { margin: 0; padding: 0; background: var(--bg); color: var(--text); }
body {
  min-height: 100vh;
  font-family: system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
  font-size: 16px;
  line-height: 1.6;
  -webkit-font-smoothing: antialiased;
}
a { color: var(--accent); text-decoration: none; }
a:hover { text-decoration: underline; }
.page { width: 100%; max-width: 560px; margin: 0 auto; padding: 56px 20px 72px; }
.brand {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 16px;
  margin: 0 2px 18px;
  font-size: 15px;
  font-weight: 700;
  letter-spacing: -0.01em;
}
.brand span { color: var(--muted); font-size: 11px; font-weight: 500; letter-spacing: 0.08em; text-transform: uppercase; }
.panel {
  background: var(--panel);
  border: 1px solid var(--line);
  border-radius: 4px;
  padding: 30px;
}
h1 { margin: 0 0 14px; font-size: 25px; line-height: 1.25; letter-spacing: -0.02em; }
p { margin: 0 0 14px; color: var(--text); }
p:last-child { margin-bottom: 0; }
.muted { color: var(--muted); font-size: 14px; }
.field { margin: 22px 0 0; }
.label { display: block; margin-bottom: 8px; font-size: 14px; font-weight: 600; }
.input {
  width: 100%;
  padding: 11px 12px;
  border: 1px solid #2a2d30;
  border-radius: 4px;
  background: #0c0d0e;
  color: var(--text);
  font: inherit;
}
.input:focus { border-color: var(--accent); outline: 2px solid rgba(58, 90, 255, 0.35); outline-offset: 1px; }
fieldset { margin: 22px 0 0; padding: 0; border: 0; }
legend { margin-bottom: 8px; padding: 0; font-size: 14px; font-weight: 600; }
.choice { display: flex; gap: 10px; align-items: flex-start; padding: 8px 0; cursor: pointer; }
.choice input { margin: 4px 0 0; accent-color: var(--accent); }
.choice span { display: block; }
.choice small { display: block; color: var(--muted); font-size: 13px; line-height: 1.5; }
.actions { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; margin-top: 24px; }
.button {
  display: inline-block;
  appearance: none;
  border: 0;
  border-radius: 4px;
  background: var(--accent);
  color: #ffffff;
  padding: 11px 18px;
  font: inherit;
  font-size: 15px;
  font-weight: 600;
  line-height: 1.2;
  text-decoration: none;
  cursor: pointer;
}
.button:hover { background: var(--accent-hover); text-decoration: none; }
.button.quiet {
  border: 1px solid var(--line);
  background: transparent;
  color: var(--muted);
  font-weight: 500;
}
.button.quiet:hover { border-color: #3a4044; color: var(--text); background: transparent; }
.text-action { display: inline-block; margin-top: 22px; font-size: 14px; }
.foot { margin-top: 22px; color: var(--muted); font-size: 12px; text-align: center; }
.foot a { color: var(--muted); }
code, kbd { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; }
@media (max-width: 420px) {
  .page { padding: 32px 16px 48px; }
  .panel { padding: 22px 18px; }
  h1 { font-size: 23px; }
  .button { width: 100%; text-align: center; }
  .button.quiet { width: auto; }
}
`;

export function layout(opts: LayoutOptions): string {
  return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <meta name="robots" content="noindex" />
  <meta name="color-scheme" content="dark" />
  <title>${esc(opts.title)}</title>
  <meta name="description" content="${esc(opts.description)}" />
  <style>${CSS}</style>
</head>
<body>
  <main class="page">
    <header class="brand"><a href="${esc(opts.origin)}">InterMux</a><span>newsletter</span></header>
    <section class="panel">${opts.body}</section>
    <footer class="foot"><a href="${esc(opts.origin)}">intermux.me</a> · email preferences</footer>
  </main>
</body>
</html>`;
}

export interface SimplePageOptions {
  origin: string;
  title: string;
  heading: string;
  body: string;
  actionLabel?: string;
  actionHref?: string;
}

export function simplePage(opts: SimplePageOptions): string {
  const action =
    opts.actionLabel && opts.actionHref
      ? `<a class="text-action" href="${esc(opts.actionHref)}">${esc(opts.actionLabel)}</a>`
      : "";
  return layout({
    title: opts.title,
    description: opts.heading,
    origin: opts.origin,
    body: `<h1>${esc(opts.heading)}</h1><p>${esc(opts.body)}</p>${action}`,
  });
}

export function confirmPage(opts: { origin: string; token: string }): string {
  return layout({
    title: "Confirm your subscription",
    description: "Confirm your InterMux newsletter subscription.",
    origin: opts.origin,
    body: `<h1>Confirm your InterMux subscription</h1>
<p>One click and you are on the list. If you did not ask for this, ignore the email and nothing happens.</p>
<p class="muted">This link works for 7 days.</p>
<form method="post" action="/subscribe/confirm">
  <input type="hidden" name="t" value="${esc(opts.token)}" />
  <div class="actions"><button class="button" type="submit">Confirm subscription</button></div>
</form>`,
  });
}

export function confirmResultPage(opts: {
  origin: string;
  kind: "success" | "already";
  manageHref?: string;
}): string {
  const success = opts.kind === "success";
  const action = opts.manageHref
    ? `<a class="text-action" href="${esc(opts.manageHref)}">Manage preferences</a>`
    : "";
  return layout({
    title: success ? "You are subscribed" : "Already subscribed",
    description: success
      ? "Your InterMux newsletter subscription is confirmed."
      : "This InterMux subscription is already active.",
    origin: opts.origin,
    body: `<h1>${success ? "You are subscribed" : "Already confirmed"}</h1>
<p>${
      success
        ? "Your email is confirmed. InterMux release notes will land here when there is something worth sending."
        : "This subscription is already active. Nothing else is needed."
    }</p>${action}`,
  });
}

export function resendPage(opts: {
  origin: string;
  token: string;
  state: "expired" | "invalid" | "sent";
}): string {
  if (opts.state === "sent") {
    return simplePage({
      origin: opts.origin,
      title: "Confirmation sent",
      heading: "Sent. Check your inbox.",
      body: "A fresh confirmation link is on its way to the address this email was sent to.",
    });
  }

  const expired = opts.state === "expired";
  const form = `<form method="post" action="/subscribe/confirm">
  <input type="hidden" name="t" value="${esc(opts.token)}" />
  <input type="hidden" name="resend" value="1" />
  <div class="actions"><button class="button" type="submit">Send a new link</button></div>
</form>`;

  return layout({
    title: expired ? "Confirmation link expired" : "Confirmation link not valid",
    description: expired
      ? "This confirmation link has expired. Request a new one."
      : "This confirmation link is not valid. Request a new one.",
    origin: opts.origin,
    body: `<h1>${expired ? "This link has expired" : "That link is not valid"}</h1>
<p>${
      expired
        ? "Confirmation links work for 7 days. You can send yourself a fresh one."
        : "The link may be incomplete or has already been used. You can request a fresh confirmation link."
    }</p>
<p class="muted">The new link goes to the address this message was sent to.</p>${form}`,
  });
}

export function unsubscribePage(opts: { origin: string; token: string }): string {
  return layout({
    title: "Unsubscribe",
    description: "Unsubscribe from InterMux newsletter email.",
    origin: opts.origin,
    body: `<h1>Unsubscribe from InterMux email?</h1>
<p>This stops release notes and newsletter email for this address. You can subscribe again later.</p>
<form method="post" action="/subscribe/unsubscribe">
  <input type="hidden" name="t" value="${esc(opts.token)}" />
  <div class="actions"><button class="button" type="submit">Unsubscribe</button></div>
</form>`,
  });
}

export function unsubscribedPage(opts: { origin: string }): string {
  return simplePage({
    origin: opts.origin,
    title: "Unsubscribed",
    heading: "You are unsubscribed",
    body: "InterMux newsletter email for this address has stopped. You can subscribe again at any time.",
  });
}

export function managePage(opts: {
  origin: string;
  token: string;
  name: string;
  channel: Channel;
}): string {
  const stableChecked = opts.channel === "stable" ? " checked" : "";
  const betaChecked = opts.channel === "beta" ? " checked" : "";
  return layout({
    title: "Email preferences",
    description: "Change your InterMux newsletter name or channel.",
    origin: opts.origin,
    body: `<h1>Email preferences</h1>
<p>Choose what InterMux sends you. Your signup build and version are kept for records and are not changed here.</p>
<form method="post" action="/subscribe/manage">
  <input type="hidden" name="t" value="${esc(opts.token)}" />
  <div class="field">
    <label class="label" for="name">Name <span class="muted">(optional)</span></label>
    <input class="input" id="name" name="name" type="text" maxlength="100" autocomplete="name" value="${esc(opts.name)}" />
  </div>
  <fieldset>
    <legend>What would you like to receive?</legend>
    <label class="choice">
      <input type="radio" name="channel" value="stable"${stableChecked} />
      <span>Stable releases and general news<small>Stable-only release notes and occasional product news.</small></span>
    </label>
    <label class="choice">
      <input type="radio" name="channel" value="beta"${betaChecked} />
      <span>Beta and stable release notes<small>Everything in stable, plus notes when a beta reaches a meaningful milestone.</small></span>
    </label>
  </fieldset>
  <div class="actions">
    <button class="button" type="submit">Save preferences</button>
    <button class="button quiet" type="submit" name="action" value="unsubscribe">Unsubscribe</button>
  </div>
</form>`,
  });
}

export function manageSavedPage(opts: { origin: string; token: string; name: string; channel: Channel }): string {
  const wants = opts.channel === "beta" ? "beta and stable release notes" : "stable releases and general news";
  const again = `/subscribe/manage?t=${encodeURIComponent(opts.token)}`;
  return layout({
    title: "Preferences saved",
    description: "Your InterMux newsletter preferences are saved.",
    origin: opts.origin,
    body: `<h1>Preferences saved</h1>
<p>You will receive <strong>${wants}</strong>.</p>
${opts.name ? `<p class="muted">Saved for ${esc(opts.name)}.</p>` : ""}
<a class="text-action" href="${esc(again)}">Change preferences again</a>`,
  });
}
