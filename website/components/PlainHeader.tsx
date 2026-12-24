import Link from "next/link";
import styles from "@/app/docs/docs.module.css";
import Logo from "./Logo";

/** The top bar of the small text pages, drawn like the one on the docs and guides. */
export default function PlainHeader() {
  return (
    <header className={styles.header}>
      <Link href="/" className={styles.brand} aria-label="InterMux home">
        <Logo size={26} />
        <span>InterMux</span>
      </Link>
      <nav className={styles.nav} aria-label="Primary">
        <Link href="/" className={styles.navLink}>
          Home
        </Link>
        <Link href="/guides" className={styles.navLink}>
          Guides
        </Link>
        <Link href="/docs" className={styles.navLink}>
          Docs
        </Link>
      </nav>
    </header>
  );
}
