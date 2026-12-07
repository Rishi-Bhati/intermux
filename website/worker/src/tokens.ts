import type { Env } from "./env";

export type Purpose = "unsubscribe" | "manage";

const enc = new TextEncoder();

function b64url(bytes: Uint8Array): string {
  let s = "";
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function fromB64url(value: string): Uint8Array {
  const s = value.replace(/-/g, "+").replace(/_/g, "/");
  const pad = s.length % 4 ? "=".repeat(4 - (s.length % 4)) : "";
  const raw = atob(s + pad);
  const out = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i++) out[i] = raw.charCodeAt(i);
  return out;
}

async function hmac(secret: string, message: string): Promise<string> {
  const key = await crypto.subtle.importKey("raw", enc.encode(secret), { name: "HMAC", hash: "SHA-256" }, false, [
    "sign",
  ]);
  return b64url(new Uint8Array(await crypto.subtle.sign("HMAC", key, enc.encode(message))));
}

/**
 * Stateless, unguessable link token: `<id>.<purpose>.<hmac>`.
 * No expiry: these links live in old newsletters and must keep working for years.
 */
export async function linkToken(env: Env, subscriberId: string, purpose: Purpose): Promise<string> {
  const sig = await hmac(env.MANAGE_SECRET, `${subscriberId}.${purpose}`);
  return `${subscriberId}.${purpose}.${sig}`;
}

export async function parseLinkToken(
  env: Env,
  token: string,
  purpose: Purpose,
): Promise<string | null> {
  const parts = token.split(".");
  if (parts.length !== 3) return null;
  const [id, gotPurpose, sig] = parts as [string, string, string];
  if (gotPurpose !== purpose) return null;
  if (!/^[a-f0-9-]{36}$/i.test(id)) return null;
  const expected = await hmac(env.MANAGE_SECRET, `${id}.${purpose}`);
  if (expected.length !== sig.length) return null;
  let diff = 0;
  for (let i = 0; i < sig.length; i++) diff |= sig.charCodeAt(i) ^ expected.charCodeAt(i);
  return diff === 0 ? id : null;
}

export function randomNonce(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(32));
  return b64url(bytes);
}

export async function nonceHash(nonce: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", enc.encode(nonce));
  return b64url(new Uint8Array(digest));
}

export function newConfirmToken(subscriberId: string, nonce: string): string {
  return `${subscriberId}.${nonce}`;
}

export function splitConfirmToken(token: string): { id: string; nonce: string } | null {
  const idx = token.indexOf(".");
  if (idx <= 0) return null;
  const id = token.slice(0, idx);
  const nonce = token.slice(idx + 1);
  if (!/^[a-f0-9-]{36}$/i.test(id) || nonce.length < 20) return null;
  return { id, nonce };
}

export const fromB64 = fromB64url;
