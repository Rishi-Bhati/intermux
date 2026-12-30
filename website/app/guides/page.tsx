import type { Metadata } from "next";
import Link from "next/link";
import type { ReactNode } from "react";
import { ArrowRight, BookOpen, Shield, Terminal } from "lucide-react";
import Logo from "@/components/Logo";
import { GITHUB_URL, SH_URL, SITE_URL } from "@/lib/config";
import styles from "../docs/docs.module.css";

const guidesDescription =
  "Practical per-app network routing guides for Linux, Windows, and Android: per-app VPN split tunneling (WireGuard & OpenVPN), using Wi-Fi and Ethernet at the same time, ForceBindIP alternatives, and speed limits.";

export const metadata: Metadata = {
  title: "Per-App Network Routing & Split Tunneling Guides",
  description: guidesDescription,
  keywords: [
    "per-app network routing Linux",
    "split tunneling Linux",
    "route one app through VPN Linux",
    "use Wi-Fi and Ethernet at the same time Linux",
    "ForceBindIP Linux alternative",
    "bind qbittorrent to VPN interface",
    "per-app bandwidth limiter Linux",
  ],
  alternates: {
    canonical: "/guides",
  },
  openGraph: {
    type: "article",
    url: "/guides",
    title: "Per-App Network Routing & Split Tunneling Guides · InterMux",
    description: guidesDescription,
  },
  twitter: {
    card: "summary_large_image",
    title: "Per-App Network Routing & Split Tunneling Guides · InterMux",
    description: guidesDescription,
  },
};

const guidesJsonLd = [
  {
    "@context": "https://schema.org",
    "@type": "BreadcrumbList",
    itemListElement: [
      { "@type": "ListItem", position: 1, name: "Home", item: `${SITE_URL}/` },
      { "@type": "ListItem", position: 2, name: "Use Cases & Guides", item: `${SITE_URL}/guides` },
    ],
  },
  {
    "@context": "https://schema.org",
    "@type": "TechArticle",
    headline: "Per-App Network Routing, Split Tunneling & Dual-WAN Guides",
    description: guidesDescription,
    url: `${SITE_URL}/guides`,
    author: {
      "@type": "Person",
      name: "Rishi Bhati",
      url: "https://github.com/Rishi-Bhati",
    },
    about: {
      "@type": "SoftwareApplication",
      name: "InterMux",
      operatingSystem: "Linux, Windows 10/11, Android 10+",
    },
  },
];

const toc = [
  { id: "per-app-routing", label: "Per-app network routing" },
  { id: "vpn-split-tunnel", label: "Per-app VPN split tunneling" },
  { id: "wifi-and-ethernet", label: "Wi-Fi + Ethernet at once" },
  { id: "forcebindip", label: "ForceBindIP alternative" },
  { id: "dns-bandwidth", label: "DNS & bandwidth limits" },
];

function Code({ children, label = "Terminal" }: { children: ReactNode; label?: string }) {
  return (
    <div className={styles.code}>
      <div className={styles.codeBar}>
        <Terminal size={13} strokeWidth={2} aria-hidden="true" />
        <span>{label}</span>
      </div>
      <pre>
        <code>{children}</code>
      </pre>
    </div>
  );
}

function Section({ id, children }: { id: string; children: ReactNode }) {
  return (
    <section id={id} className={styles.section}>
      {children}
    </section>
  );
}

export default function GuidesPage() {
  return (
    <main className={styles.page}>
      <script
        type="application/ld+json"
        dangerouslySetInnerHTML={{ __html: JSON.stringify(guidesJsonLd).replace(/</g, "\\u003c") }}
      />
      <header className={styles.header}>
        <Link href="/" className={styles.brand} aria-label="InterMux home">
          <Logo size={26} />
          <span>InterMux</span>
        </Link>
        <nav className={styles.nav} aria-label="Primary">
          <Link href="/" className={styles.navLink}>
            Home
          </Link>
          <Link href="/#install" className={styles.navLink}>
            Install
          </Link>
          <Link href="/guides" className={styles.navLink} aria-current="page">
            Guides
          </Link>
          <Link href="/docs" className={styles.navLink}>
            Docs
          </Link>
          <a href={GITHUB_URL} className={styles.github}>
            <svg width="16" height="16" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
              <path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.01 8.01 0 0016 8c0-4.42-3.58-8-8-8z" />
            </svg>
            GitHub
          </a>
        </nav>
      </header>

      <div className={styles.hero}>
        <span className="eyebrow">Use Cases &amp; Guides</span>
        <h1 className={styles.title}>Per-app network routing guides</h1>
        <p className={styles.lede}>
          How to bind applications to Wi-Fi, Ethernet, USB tethering, or a VPN tunnel, split traffic
          across multiple connections at once, and replace brittle socket hooks.
        </p>
        <div className={styles.meta}>
          <span>Split tunneling</span>
          <span>Dual-WAN</span>
          <span>Network namespaces &amp; cgroup v2</span>
        </div>
      </div>

      <div className={styles.layout}>
        <aside className={styles.sidebar} aria-label="On this page">
          <p className={styles.sidebarTitle}>On this page</p>
          <nav className={styles.toc}>
            {toc.map((item, i) => (
              <a key={item.id} href={`#${item.id}`}>
                <span>{String(i + 1).padStart(2, "0")}</span>
                {item.label}
              </a>
            ))}
          </nav>
          <div className={styles.sidebarFoot}>
            <Link href="/docs">
              <BookOpen size={14} strokeWidth={2} aria-hidden="true" />
              Command reference
            </Link>
          </div>
        </aside>

        <div className={styles.content}>
          <Section id="per-app-routing">
            <h2>
              <span>01</span> Per-app network routing on Linux
            </h2>
            <p>
              By default, Linux routes outbound traffic by destination IP address using one default
              gateway — not by which application opened the socket. If Ethernet, Wi-Fi, and a phone
              hotspot are all connected, every app crowds onto whichever interface has the lowest
              route metric.
            </p>
            <p>
              InterMux gives you two kernel-level ways to route traffic per application:
            </p>
            <p>
              <strong>Isolated namespaces (<code>bind</code>):</strong> InterMux creates a dedicated
              Linux network namespace per interface, pairs it with a <code>veth</code> link and
              policy routing table, and launches the app inside it as your normal user.
            </p>
            <p>
              <strong>Live session adoption (<code>adopt</code>):</strong> For apps that are already
              open, InterMux places their processes into a cgroup v2 group and marks packets with{" "}
              <code>nftables</code> so new connections take the chosen interface without restarting.
            </p>
            <Code>{`curl -fsSL ${SH_URL} | sh\nintermux bind --app qbittorrent --iface eth0\nintermux adopt --app firefox --iface wlan0`}</Code>
          </Section>

          <Section id="vpn-split-tunnel">
            <h2>
              <span>02</span> Per-app VPN split tunneling (WireGuard &amp; OpenVPN)
            </h2>
            <p>
              Instead of pushing your whole machine through a VPN — slowing down gaming, video calls,
              or local LAN access — you can route only specific apps through a <code>wg</code>,{" "}
              <code>tun</code>, <code>tap</code>, or <code>ppp</code> interface.
            </p>
            <p>
              Import a WireGuard (<code>.conf</code>) or OpenVPN (<code>.ovpn</code>) profile right in
              the InterMux GUI on the <strong>VPN</strong> page (Linux, with NetworkManager) with{" "}
              <strong>Use VPN only for apps I route through it</strong> enabled, or bind an active tunnel from
              the terminal:
            </p>
            <Code>{`intermux bind --app qbittorrent --iface wg0 --dns cloudflare\nintermux verify --iface wg0`}</Code>
            <p>
              Run <code>intermux verify</code> to confirm the exit IP seen from inside the VPN
              namespace before starting transfers.
            </p>
          </Section>

          <Section id="wifi-and-ethernet">
            <h2>
              <span>03</span> Use Wi-Fi and Ethernet at the same time (Dual-WAN)
            </h2>
            <p>
              Having two connections — such as wired Ethernet plus Wi-Fi or a USB-tethered 5G phone —
              usually wastes the second link unless you configure policy routing by hand. With
              InterMux you can split workloads simultaneously across every link:
            </p>
            <Code>{`# Heavy downloads stay on Ethernet\nintermux bind --app steam --iface eth0\n\n# Everyday browsing goes over Wi-Fi\nintermux bind --app firefox --iface wlan0 --separate-profile\n\n# Video call moves onto USB tethering without closing\nintermux adopt --app zoom --iface usb0`}</Code>
            <p>
              Two Wi-Fi cards on the same router also work in 3.0.0: each card carries its own downloads.
              Live speeds and traffic counters for each interface appear in the GUI dashboard and in{" "}
              <code>intermux status</code>.
            </p>
          </Section>

          <Section id="forcebindip">
            <h2>
              <span>04</span> A ForceBindIP alternative for Linux (and Windows)
            </h2>
            <p>
              Users switching from Windows often look for a <strong>ForceBindIP alternative on
              Linux</strong>. Approaches like <code>LD_PRELOAD</code> shims or <code>bind()</code>{" "}
              wrappers break on statically linked binaries, spawn child processes (like Chromium or
              Electron tabs) outside the hook, or still leak DNS over the host&apos;s default route.
            </p>
            <p>
              InterMux works below the application layer using Linux network namespaces and cgroup v2
              packet marks, so child processes inherit the binding automatically and DNS stays pinned
              to the namespace&apos;s own resolvers.
            </p>
            <p>
              Need this on Windows or Android too? Download InterMux from the{" "}
              <Link href="/#install">install section</Link>.
            </p>
          </Section>

          <Section id="dns-bandwidth">
            <h2>
              <span>05</span> Per-interface DNS &amp; bandwidth limiting
            </h2>
            <p>
              Prevent DNS leaks or stop background downloads from saturating a shared link by tuning
              DNS servers and speed caps per interface:
            </p>
            <Code>{`# Pin a namespace to Quad9 or custom DNS resolvers\nintermux dns --iface wg0 quad9\nintermux dns --iface wlan0 1.1.1.1,9.9.9.9\n\n# Cap download at 25 Mbit/s and upload at 5 Mbit/s\nintermux limit --iface eth0 --down 25 --up 5`}</Code>
            <p>
              Bandwidth limits use Linux <code>tc</code> token-bucket shaping on the interface
              namespace, and DNS updates apply to running apps without a restart.
            </p>
          </Section>

          <div className={styles.end}>
            <p>Ready to set up your first route? Read the full CLI &amp; GUI reference or install now.</p>
            <div className={styles.endLinks}>
              <Link href="/docs" className="btn">
                <Shield size={16} strokeWidth={2} aria-hidden="true" />
                Full documentation
              </Link>
              <Link href="/#install" className="btn btn-primary">
                Install InterMux
                <ArrowRight size={16} strokeWidth={2} aria-hidden="true" />
              </Link>
            </div>
          </div>
        </div>
      </div>

      <footer className={styles.footer}>
        <span>© 2026 InterMux contributors</span>
        <span>Open source under the MIT license</span>
      </footer>
    </main>
  );
}
