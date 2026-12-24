/** What the form shows after a try. */
export type Outcome =
  | { kind: "check_email" | "done" }
  | { kind: "error"; message: string; field?: boolean; link?: string };

const TRY_AGAIN = "Could not sign you up just now. Please try again.";

/** Bydel's answer codes in words; unknown ones never reach the reader. */
export function explain(code: string | undefined): Outcome {
  switch (code) {
    case "check_email":
    case "done":
      return { kind: code };
    case "invalid_email":
      return { kind: "error", message: "Check the email address.", field: true };
    case "disposable_email":
      return { kind: "error", message: "This address can't be used here. Try another one.", field: true };
    case "rate_limited":
    case "too_many_requests":
      return { kind: "error", message: "Too many tries. Please wait a few minutes." };
    case "signup_closed":
    case "project_paused":
    case "unknown_project":
      return { kind: "error", message: "Sign-up isn't open right now. Please try again later." };
    default:
      return { kind: "error", message: TRY_AGAIN };
  }
}

/** A bot check has to happen on the list's own page; any other address is ignored. */
export function challengeLink(raw: unknown, projectUrl: string): string | undefined {
  if (typeof raw !== "string") return undefined;
  try {
    const url = new URL(raw);
    const same = url.origin === new URL(projectUrl).origin;
    return same && !url.username && !url.password ? url.toString() : undefined;
  } catch {
    return undefined;
  }
}

export async function subscribe(projectUrl: string, fields: Record<string, unknown>): Promise<Outcome> {
  try {
    const response = await fetch(`${projectUrl}/v1/subscribe`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Accept: "application/json" },
      credentials: "omit",
      body: JSON.stringify({ ...fields, platform: "website", source: "website" }),
      signal: AbortSignal.timeout(15_000),
    });
    const reply = await response.json();
    if (reply.ok) return explain(reply.next);
    if (reply.error === "challenge_required") {
      const link = challengeLink(reply.challenge_url, projectUrl);
      return link
        ? { kind: "error", message: "One quick check is needed first.", link }
        : explain(undefined);
    }
    return explain(reply.error);
  } catch {
    return { kind: "error", message: TRY_AGAIN };
  }
}
