"use client";

import Link from "next/link";
import { useEffect, useId, useRef, useState, useSyncExternalStore, type FormEvent } from "react";
import { PRIVACY_URL } from "@/lib/config";
import { explain, subscribe, type Outcome } from "@/lib/newsletter";
import styles from "./NewsletterForm.module.css";

/** `?bydel=` is how the list answers a form sent before this script was ready. */
const readAnswer = () => new URLSearchParams(window.location.search).get("bydel") ?? "";
const noAnswer = () => "";
const never = () => () => {};

export default function NewsletterForm({ projectUrl, compact = false }: { projectUrl: string; compact?: boolean }) {
  const id = useId();
  const answer = useSyncExternalStore(never, readAnswer, noAnswer);
  const [result, setResult] = useState<Outcome>();
  const [busy, setBusy] = useState(false);
  const [email, setEmail] = useState("");
  const shownAt = useRef(0);
  const doneRef = useRef<HTMLDivElement>(null);
  const outcome = result ?? (answer ? explain(answer) : undefined);

  useEffect(() => {
    shownAt.current = Date.now();
  }, []);

  useEffect(() => {
    // The form is gone: keep keyboard and screen reader users where they were.
    if (result && result.kind !== "error") doneRef.current?.focus();
  }, [result]);

  const onSubmit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (busy) return;
    const data = new FormData(event.currentTarget);
    setBusy(true);
    setResult(
      await subscribe(projectUrl, {
        email: data.get("email"),
        ...(data.get("name") ? { name: data.get("name") } : {}),
        hp: data.get("hp"),
        started_at: shownAt.current,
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
        {result && (
          <button
            type="button"
            className={styles.again}
            onClick={() => {
              setResult(undefined);
              setEmail("");
            }}
          >
            Use another address
          </button>
        )}
      </div>
    );
  }

  return (
    // The action answers a submit that happens before this script runs.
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
          aria-invalid={outcome?.field || undefined}
          aria-describedby={`${id}-note`}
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
        <button type="submit" className="btn btn-primary" disabled={busy}>
          {busy ? "Subscribing…" : "Subscribe"}
        </button>
      </div>
      <p className={styles.error} role="alert">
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
