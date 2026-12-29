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
              InterMux has no accounts, and it does not report which apps, networks or routes you use. Those stay on
              your device. This is the same on Linux, Windows and Android.
            </p>
            <p>
              <strong>Check public IP</strong> asks a public service (api.ipify.org) which address it sees. It runs only
              when you press it.
            </p>
            <p>
              <strong>Update checks</strong> read one public file on GitHub (raw.githubusercontent.com) when InterMux
              opens, at most once a day, or whenever you press <strong>Check now</strong> (or run{" "}
              <code>intermux update --check</code> on Linux). The request sends the same plain header for everyone, with
              no version, system or identifier. As with any website, GitHub sees your IP address. You can turn off the
              automatic check in Settings under <strong>Updates</strong> (
              <strong>Check for updates when InterMux opens</strong>).
            </p>
            <p>
              Before InterMux offers you the newsletter, it asks our mailing-list server whether sign-up is open. That
              request says nothing about you, your apps or your routes. After <strong>Don&apos;t ask again</strong> it
              no longer asks.
            </p>
          </section>
          <section className={styles.section}>
            <h2>Signing up for the newsletter</h2>
            <p>
              <strong>On this website</strong> we get your email address, your name if you give one, and the fact that
              you signed up here.
            </p>
            <p>
              <strong>In the app</strong> we also get which system it runs on (Linux, Windows or Android), the InterMux
              version, and a random number. The number is made only for the newsletter and says nothing about you or your
              device. It lets the app show whether you are signed up.
            </p>
            <p>
              <strong>Without a connection,</strong> the app keeps your address and name on your device until the
              sign-up is sent or you cancel it. Then it deletes them there.
            </p>
            <p>
              <strong>While you are signed up,</strong> the app checks about once a day whether you still are. It sends
              the random number, the system and the InterMux version. Until you have confirmed, it also checks when you
              come back to the app or open its settings. After you unsubscribe, the next check is the last one.
            </p>
            <p>
              <strong>We email you a link first.</strong> Nothing else is sent until you use it. If you don&apos;t, you
              are not signed up, and your address is deleted after 7 days.
            </p>
          </section>
          <section className={styles.section}>
            <h2>What we keep</h2>
            <p>
              With your email address the server keeps your name if you gave one, where and when you signed up, when you
              confirmed, what you chose to receive, and which of our emails were sent to you. If you signed up in the
              app, it also keeps the random number, and the system, the InterMux version and the date of the last check.
            </p>
            <p>
              <strong>What it is for:</strong> sending you InterMux news. It is not sold or shared for advertising. It
              is stored on the InterMux maintainer&apos;s own mailing-list server, which runs on Cloudflare. The email
              service that delivers our emails sees your address too.
            </p>
            <p>
              <strong>Leaving:</strong> every newsletter email has an unsubscribe link. After that you get no more of
              them, but your address stays on the server, marked as unsubscribed. To have it deleted, reply to any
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
