"use client";

import Link from "next/link";
import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import { flushSync } from "react-dom";
import { PRIVACY_URL } from "@/lib/config";
import { subscribe, type Outcome } from "@/lib/newsletter";
import styles from "./NewsletterForm.module.css";

export default function NewsletterForm({ projectUrl, compact = false }: { projectUrl: string; compact?: boolean }) {
  const id = useId();
  const [outcome, setOutcome] = useState<Outcome>();
  const [busy, setBusy] = useState(false);
  const [email, setEmail] = useState("");
  const doneRef = useRef<HTMLDivElement>(null);
  const emailRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!outcome) return;
    // The form is gone: keep keyboard and screen reader users where they were.
    if (outcome.kind !== "error") doneRef.current?.focus();
    // The address is what needs a change.
    else if (outcome.field) emailRef.current?.focus();
  }, [outcome]);

  const onSubmit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (busy) return;
    const data = new FormData(event.currentTarget);
    setBusy(true);
    setOutcome(
      await subscribe(projectUrl, {
        email: data.get("email"),
        ...(data.get("name") ? { name: data.get("name") } : {}),
        hp: data.get("hp"),
      }),
    );
    setBusy(false);
  };

  if (outcome && outcome.kind !== "error") {
    return (
      <div ref={doneRef} className={styles.done} role="status" tabIndex={-1}>
        <strong>{outcome.kind === "done" ? "You're subscribed" : "Check your inbox"}</strong>
        <p>
          {outcome.kind === "done" ? (
            "Thanks. You can unsubscribe with the link in any email."
          ) : (
            <>
              Confirm with the link we sent{email ? <> to {email}</> : null}. Nothing else arrives until you do.
            </>
          )}
        </p>
        <button
          type="button"
          className={styles.again}
          onClick={() => {
            // The form has to be back before its field can take the focus.
            flushSync(() => {
              setOutcome(undefined);
              setEmail("");
            });
            emailRef.current?.focus();
          }}
        >
          Use another address
        </button>
      </div>
    );
  }

  const badAddress = outcome?.kind === "error" && outcome.field;

  return (
    // Without this script the browser sends the form itself, and the list answers on its own page.
    <form
      className={styles.form}
      data-compact={compact || undefined}
      action={`${projectUrl}/v1/subscribe`}
      method="post"
      onSubmit={onSubmit}
    >
      <div className={styles.fields}>
        <label className="sr-only" htmlFor={`${id}-email`}>
          Email
        </label>
        <input
          ref={emailRef}
          id={`${id}-email`}
          className={styles.input}
          type="email"
          name="email"
          autoComplete="email"
          placeholder="you@example.com"
          maxLength={254}
          required
          value={email}
          onChange={(event) => setEmail(event.target.value)}
          aria-invalid={badAddress || undefined}
          aria-describedby={badAddress ? `${id}-error ${id}-note` : `${id}-note`}
        />
        {!compact && (
          <>
            <label className="sr-only" htmlFor={`${id}-name`}>
              Name (optional)
            </label>
            <input
              id={`${id}-name`}
              className={styles.input}
              type="text"
              name="name"
              autoComplete="name"
              placeholder="Name (optional)"
              maxLength={100}
            />
          </>
        )}
        <input className={styles.trap} type="text" name="hp" tabIndex={-1} autoComplete="off" aria-hidden="true" />
        <input type="hidden" name="platform" value="website" />
        <input type="hidden" name="source" value="website" />
        <input type="hidden" name="redirect_to" value={`${projectUrl}/subscribe`} />
        {/* Not `disabled`: that would drop the keyboard focus. onSubmit ignores a second press. */}
        <button type="submit" className="btn btn-primary" aria-disabled={busy || undefined}>
          {busy ? "Subscribing…" : "Subscribe"}
        </button>
      </div>
      <p id={`${id}-error`} className={styles.error} role="alert">
        {outcome?.message}
        {outcome?.link && (
          <>
            {" "}
            <a href={outcome.link} target="_blank" rel="noopener noreferrer">
              Finish signing up
            </a>
          </>
        )}
      </p>
      <p id={`${id}-note`} className={styles.note}>
        A few emails a year. Unsubscribe any time. <Link href={PRIVACY_URL}>Privacy</Link>
      </p>
    </form>
  );
}
