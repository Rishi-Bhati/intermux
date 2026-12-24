import type { Metadata } from "next";
import PlainHeader from "@/components/PlainHeader";
import { PRIVACY_URL } from "@/lib/config";
import styles from "../docs/docs.module.css";

const description = "What InterMux, its newsletter and this website know about you, and how to have it deleted.";

export const metadata: Metadata = {
  title: "Privacy",
  description,
  alternates: { canonical: PRIVACY_URL },
  openGraph: { url: PRIVACY_URL, title: "Privacy · InterMux", description },
};

export default function PrivacyPage() {
  return (
    <main className={styles.page}>
      <PlainHeader />
      <div className={styles.hero}>
        <h1 className={styles.title}>Privacy</h1>
        <p className={styles.lede}>{description}</p>
        <div className={styles.content}>
          <section className={styles.section}>
            <h2>The app</h2>
            <p>
              InterMux has no accounts and doesn&apos;t report how you use it. Your routes, apps and networks stay on
              your device.
            </p>
            <p>
              <strong>Check public IP</strong> asks a public service (api.ipify.org) which address it sees. It runs only
              when you press it.
            </p>
            <p>
              Before InterMux offers you the newsletter for the first time, it asks the mailing-list server whether
              sign-up is open. That request says nothing about you or your routes.
            </p>
          </section>
          <section className={styles.section}>
            <h2>The newsletter</h2>
            <p>
              <strong>What is kept:</strong> your email address, your name if you give one, where you signed up (the
              website, Linux, Windows or Android), and when you confirmed. A sign-up in the app also sends the InterMux
              version and a random number, so the app can show that you are subscribed. The number is made for this
              alone and says nothing about your device.
            </p>
            <p>
              <strong>What it is for:</strong> sending you InterMux news. It is not sold or shared for advertising. It
              is stored on the InterMux maintainer&apos;s own mailing-list server, which runs on Cloudflare.
            </p>
            <p>
              <strong>Nothing is sent until you confirm.</strong> We email you a link first. If you don&apos;t use it,
              you are not signed up.
            </p>
            <p>
              <strong>Leaving:</strong> every email has an unsubscribe link. To have your address deleted, reply to any
              InterMux email and ask.
            </p>
          </section>
          <section className={styles.section}>
            <h2>This website</h2>
            <p>
              Page visits are counted with Vercel Web Analytics, which sets no cookies. The site has no logins and no
              advertising.
            </p>
          </section>
        </div>
      </div>
    </main>
  );
}
