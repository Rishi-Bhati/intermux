import type { Metadata } from "next";
import { notFound } from "next/navigation";
import NewsletterForm from "@/components/NewsletterForm";
import PlainHeader from "@/components/PlainHeader";
import { NEWSLETTER_PROJECT_URL, NEWSLETTER_URL } from "@/lib/config";
import styles from "../docs/docs.module.css";

const description = "Get an email when InterMux has something new. A few a year, and you can unsubscribe any time.";

export const metadata: Metadata = {
  title: "Newsletter",
  description,
  alternates: { canonical: NEWSLETTER_URL },
  openGraph: { url: NEWSLETTER_URL, title: "Newsletter · InterMux", description },
};

export default function NewsletterPage() {
  if (!NEWSLETTER_PROJECT_URL) notFound();
  return (
    <main className={styles.page}>
      <PlainHeader />
      <div className={styles.hero}>
        <h1 className={styles.title}>Hear about new versions</h1>
        <p className={styles.lede}>
          An email when InterMux has something new on Linux, Windows or Android. That is a few a year, and every one has
          an unsubscribe link.
        </p>
        <div style={{ marginTop: 32 }}>
          <NewsletterForm projectUrl={NEWSLETTER_PROJECT_URL} />
          <noscript>
            <p className={styles.lede}>
              Without JavaScript, <a href={`${NEWSLETTER_PROJECT_URL}/subscribe`}>sign up on this page</a>.
            </p>
          </noscript>
        </div>
      </div>
    </main>
  );
}
