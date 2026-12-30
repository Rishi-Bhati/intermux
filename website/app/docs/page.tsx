import type { Metadata } from "next";
import Link from "next/link";
import type { ReactNode } from "react";
import { ArrowRight, BookOpen, Monitor, Terminal } from "lucide-react";
import Logo from "@/components/Logo";
import { GITHUB_URL, SH_URL, SITE_URL, VERSION } from "@/lib/config";
import styles from "./docs.module.css";

const docsDescription =
  "Guide to InterMux 3.0 on Linux, Windows, and Android: bind apps to Wi-Fi, Ethernet, mobile data, or VPNs, set DNS and speed limits, and move running apps.";

export const metadata: Metadata = {
  title: "Documentation & CLI Guide",
  description: docsDescription,
  alternates: {
    canonical: "/docs",
  },
  openGraph: {
    type: "article",
    url: "/docs",
    title: "Documentation & CLI Guide · InterMux",
    description: docsDescription,
  },
  twitter: {
    card: "summary_large_image",
    title: "Documentation & CLI Guide · InterMux",
    description: docsDescription,
  },
};

const docsJsonLd = [
  {
    "@context": "https://schema.org",
    "@type": "BreadcrumbList",
    itemListElement: [
      {
        "@type": "ListItem",
        position: 1,
        name: "Home",
        item: `${SITE_URL}/`,
      },
      {
        "@type": "ListItem",
        position: 2,
        name: "Documentation",
        item: `${SITE_URL}/docs`,
      },
    ],
  },
  {
    "@context": "https://schema.org",
    "@type": "TechArticle",
    headline: "Using InterMux: Linux, Windows, and Android Per-App Network Routing Guide",
    description: docsDescription,
    url: `${SITE_URL}/docs`,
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
  { id: "start", label: "Before you start" },
  { id: "first-binding", label: "Your first binding" },
  { id: "status", label: "Check what is running" },
  { id: "everyday", label: "Everyday commands" },
  { id: "adopt", label: "Apps already open" },
  { id: "reference", label: "Command reference" },
  { id: "gui", label: "The window" },
  { id: "cleanup", label: "Clean up and undo" },
  { id: "troubleshooting", label: "Troubleshooting" },
  { id: "windows", label: "Windows" },
  { id: "android", label: "Android" },
];

const commands: Array<{ cmd: string; desc: string }> = [
  { cmd: "intermux --help", desc: "List every command, or get help for one command." },
  { cmd: "intermux check", desc: "Report missing system tools and how to install them." },
  { cmd: "intermux interfaces [--all]", desc: "List bindable interfaces. --all includes the others." },
  { cmd: "intermux apps [--search TEXT]", desc: "List desktop applications, optionally filtered." },
  { cmd: "intermux bind --app APP --iface IF", desc: "Start an app inside a namespace bound to an interface." },
  { cmd: "intermux status", desc: "Show bindings, DNS, limits and traffic per namespace." },
  { cmd: "intermux verify --iface IF", desc: "Print the public IP seen from that interface." },
  { cmd: "intermux restart --app APP --iface IF", desc: "Restart a bound app in the same namespace." },
  { cmd: "intermux move --app APP --iface IF --to IF", desc: "Move a bound app to another interface (it restarts)." },
  { cmd: "intermux stop --app APP --iface IF", desc: "Stop the app bound to an interface." },
  { cmd: "intermux kill --app APP [--force]", desc: "Stop every host instance of an app." },
  { cmd: "intermux dns --iface IF SERVERS", desc: "Change the DNS servers of an interface namespace." },
  { cmd: "intermux limit --iface IF [--down M] [--up M]", desc: "Set or remove a bandwidth limit in Mbit/s." },
  { cmd: "intermux adopt --app APP --iface IF", desc: "Route an app that is already running." },
  { cmd: "intermux release ID", desc: "Stop routing an adopted app. The ID comes from adopt or status." },
  { cmd: "intermux reconnect", desc: "Re-add routes for interfaces that are back." },
  { cmd: "intermux teardown-idle", desc: "Remove plumbing for bindings with no running apps." },
  { cmd: "intermux remove --iface IF [--yes]", desc: "Stop everything on an interface and remove its namespace." },
  { cmd: "intermux reset [--kill-apps] [--yes]", desc: "Remove everything InterMux created." },
  { cmd: "intermux update [--check]", desc: "Check whether a newer InterMux is published. Installs nothing." },
  { cmd: "intermux report [--web] [--out DIR]", desc: "Save a bug report zip, or open the reporting portal." },
  { cmd: "intermux newsletter", desc: "Print the page where you can get an email about new versions." },
  { cmd: "intermux passwordless status|on|off", desc: "Check or change passwordless mode (on/off need sudo)." },
  { cmd: "intermux events [--topics LIST] [--json]", desc: "Print live events from the InterMux daemon." },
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

export default function DocsPage() {
  return (
    <main className={styles.page}>
      <script
        type="application/ld+json"
        dangerouslySetInnerHTML={{ __html: JSON.stringify(docsJsonLd).replace(/</g, "\\u003c") }}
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
          <Link href="/guides" className={styles.navLink}>
            Guides
          </Link>
          <Link href="/docs" className={styles.navLink} aria-current="page">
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
        <span className="eyebrow">Documentation</span>
        <h1 className={styles.title}>Using InterMux</h1>
        <p className={styles.lede}>
          Pick a network for each app. This guide covers the Linux command line and the desktop
          window first, then short guides for Windows and Android.
        </p>
        <div className={styles.meta}>
          <span>Linux · Windows · Android</span>
          <span>Version {VERSION}</span>
          <span>GUI and Linux CLI</span>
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
            <a href={`${GITHUB_URL}#readme`}>
              <BookOpen size={14} strokeWidth={2} aria-hidden="true" />
              Full README
            </a>
          </div>
        </aside>

        <div className={styles.content}>
          <Section id="start">
            <h2>
              <span>01</span> Before you start
            </h2>
            <p>
              Sections 01 to 09 are for Linux (section 07, the window, is the same on Windows); see{" "}
              <a href="#windows">Windows</a> and <a href="#android">Android</a> below.
            </p>
            <p>
              On Linux, InterMux uses systemd and network namespaces. Run it as your normal user,
              never with <code>sudo</code>. Network changes go through a small polkit-gated helper, so a
              password prompt appears when root work is needed.
            </p>
            <p>If it is not installed yet, the one-line installer sets it up and checks the dependencies:</p>
            <Code>{`curl -fsSL ${SH_URL} | sh`}</Code>
            <p>Then see what is available on the machine:</p>
            <Code>{`intermux check\nintermux interfaces\nintermux apps --search firefox`}</Code>
            <p>
              <code>check</code> reports missing tools. <code>interfaces</code> lists the connections you
              can bind, and <code>apps</code> searches the installed desktop applications. Flatpak apps
              cannot be bound because they run in their own sandbox.
            </p>
          </Section>

          <Section id="first-binding">
            <h2>
              <span>02</span> Your first binding
            </h2>
            <p>
              A binding is one interface plus one application. Use <code>bind</code> to start the app
              inside a namespace routed through that interface:
            </p>
            <Code>{`intermux bind --app firefox --iface wlan0`}</Code>
            <p>
              The app starts as you, with your profile and settings. Everything it sends leaves through{" "}
              <code>wlan0</code>. When the last process of the app exits, a background watcher removes the
              binding.
            </p>
            <p>DNS can be a preset or a comma-separated list of addresses:</p>
            <Code>{`intermux bind --app firefox --iface wlan0 --dns quad9\nintermux bind --app qbittorrent --iface eth0 --dns 1.1.1.1,9.9.9.9`}</Code>
            <p>
              Presets are <code>auto</code>, <code>cloudflare</code>, <code>google</code> and{" "}
              <code>quad9</code>. If the app is already running, add <code>--separate-profile</code> to
              open a second copy, or <code>--close-existing</code> to close and reopen it.
            </p>
          </Section>

          <Section id="status">
            <h2>
              <span>03</span> Check what is running
            </h2>
            <Code>{`intermux status`}</Code>
            <p>
              <code>status</code> shows every binding and every routed running app. For each namespace it
              also reports the DNS servers, the bandwidth limit and the traffic counters. To confirm which
              address the outside world sees:
            </p>
            <Code>{`intermux verify --iface wlan0`}</Code>
          </Section>

          <Section id="everyday">
            <h2>
              <span>04</span> Everyday commands
            </h2>
            <div className={styles.cards}>
              <div className={styles.card}>
                <h3>Move and restart</h3>
                <Code label="Shell">{`intermux move --app firefox \\\n  --iface wlan0 --to wg0\n\nintermux restart --app firefox --iface wlan0`}</Code>
              </div>
              <div className={styles.card}>
                <h3>DNS and limits</h3>
                <Code label="Shell">{`intermux dns --iface wlan0 1.1.1.1,9.9.9.9\n\nintermux limit --iface wlan0 \\\n  --down 20 --up 5`}</Code>
              </div>
            </div>
            <p>
              Running apps pick up DNS changes without a restart. A bandwidth limit covers every app on
              that interface together; run <code>limit</code> without values to remove it. On the command
              line, <code>move</code> restarts a bound app on the new interface. In the 3.0 window, you can
              move a running app without restarting it (on Linux, when it is alone in its route).
            </p>
            <p>
              Use <code>stop</code> for one binding and <code>kill</code> for every host instance of an
              app. <code>reconnect</code> re-adds routes after a link comes back.
            </p>
            <Code>{`intermux stop --app firefox --iface wlan0\nintermux kill --app firefox\nintermux reconnect`}</Code>
          </Section>

          <Section id="adopt">
            <h2>
              <span>05</span> Apps that are already open
            </h2>
            <p>
              <code>adopt</code> routes a running app through an interface without closing it. InterMux
              moves its processes into a cgroup and marks its packets, so new connections use the chosen
              link:
            </p>
            <Code>{`intermux adopt --app firefox --iface eth0`}</Code>
            <p>
              The command prints an ID. Give that ID to <code>release</code> to stop routing the app:
            </p>
            <Code>{`intermux release <ID>`}</Code>
            <p>
              Connections the app already had open are closed so it reconnects through the new interface (turn off
              &quot;Reconnect open connections when moving an app&quot; in Settings to keep them until they close). Name lookups
              (port 53) for an adopted app are left unmarked so they use the normal system route, and other IPv6
              (except loopback <code>::1</code>) is rejected so traffic cannot leak around the interface and apps fall back
              to IPv4. This needs cgroup v2 and <code>nft</code>.
            </p>
          </Section>

          <Section id="reference">
            <h2>
              <span>06</span> Command reference
            </h2>
            <p>
              Run <code>intermux &lt;command&gt; --help</code> for flags and details. <code>helper</code>{" "}
              and <code>watch</code> are internal and are not meant to be run directly.
            </p>
            <div className={styles.tableWrap}>
              <table className={styles.table}>
                <thead>
                  <tr>
                    <th scope="col">Command</th>
                    <th scope="col">What it does</th>
                  </tr>
                </thead>
                <tbody>
                  {commands.map((row) => (
                    <tr key={row.cmd}>
                      <td>
                        <code>{row.cmd}</code>
                      </td>
                      <td>{row.desc}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </Section>

          <Section id="gui">
            <h2>
              <span>07</span> The window
            </h2>
            <p>
              Run <code>intermux</code> with no command to open the desktop window, or start it from your
              application menu. Do not run it as root. The 3.0 Rune window uses the same card layout on
              Linux and Windows.
            </p>
            <div className={styles.guiGrid}>
              <div className={styles.guiItem}>
                <Monitor size={18} strokeWidth={1.8} aria-hidden="true" />
                <h3>Network cards and Details</h3>
                <p>
                  Each network is a card with its routed apps and their status (Routed, Not running,
                  Waiting for network, or Failed). Select an app or network to see live traffic and actions
                  in the <strong>Details</strong> panel.
                </p>
              </div>
              <div className={styles.guiItem}>
                <Terminal size={18} strokeWidth={1.8} aria-hidden="true" />
                <h3>+ Route an app &amp; drag and drop</h3>
                <p>
                  Click <strong>+ Route an app</strong> to pick an app, network, DNS, and speed limit.
                  Drag an app between cards to move it, or onto <strong>Default network</strong> to remove
                  its route. Drag an app icon onto the window to route it (Wayland, X11, and Windows).
                </p>
              </div>
              <div className={styles.guiItem}>
                <ArrowRight size={18} strokeWidth={1.8} aria-hidden="true" />
                <h3>Launch queue &amp; VPN</h3>
                <p>
                  Use <strong>Add to queue</strong> to batch apps; on the <strong>Launch queue</strong>{" "}
                  page, <strong>Start all</strong> asks for your password once on Linux. The{" "}
                  <strong>VPN</strong> page (Linux, NetworkManager) connects, disconnects, and imports
                  WireGuard and OpenVPN profiles.
                </p>
              </div>
            </div>
            <p>
              <strong>Settings</strong> holds <strong>Saved routes</strong> (auto-restore and routing saved
              apps started outside InterMux), <strong>Recently removed</strong> (Restore or Forget),{" "}
              <strong>Newsletter</strong>, <strong>Authorization</strong> (Passwordless routing on Linux),{" "}
              <strong>Recovery</strong> (Re-apply saved routes and Reset everything),{" "}
              <strong>Diagnostics</strong> (Save report and Open reporting portal),{" "}
              <strong>Updates</strong>, and <strong>About</strong> (version, platform, and open-source
              licences).
            </p>
            <p>
              Open <strong>InterMux tray</strong> from the application menu (Linux) or Start menu
              (Windows) to check speeds, move apps with <strong>Move to</strong>, set speed limits, or
              stop and restart apps. On Linux, if Rune cannot start (or the build has no Rune UI), InterMux
              opens the Tk fallback window, which has the core New binding, Queue, and Bindings workflow.
            </p>
          </Section>

          <Section id="cleanup">
            <h2>
              <span>08</span> Clean up and undo
            </h2>
            <p>
              Bindings normally disappear when their apps exit. To tidy up the rest, or to start over:
            </p>
            <Code>{`intermux teardown-idle\nintermux reset --kill-apps --yes`}</Code>
            <p>
              <code>reset</code> removes everything InterMux created. Add <code>--kill-apps</code> to also
              stop the applications it started, and <code>--yes</code> to skip the confirmation. To remove
              the program itself:
            </p>
            <Code>{`curl -fsSL ${SH_URL} | sh -s -- --uninstall`}</Code>
          </Section>

          <Section id="troubleshooting">
            <h2>
              <span>09</span> Troubleshooting
            </h2>
            <p>
              Each binding writes a log under <code>~/.local/state/intermux/logs</code>. In the GUI,{" "}
              <strong>Open log</strong> opens the selected app&apos;s log. For verbose output on stderr:
            </p>
            <Code>{`INTERMUX_DEBUG=1 intermux status`}</Code>
            <p>
              <code>intermux report</code> writes a zip of diagnostics to <code>~/intermux-reports</code>{" "}
              (change the folder with <code>--out DIR</code>). Nothing is uploaded automatically. If idle
              bindings are not cleaned up, check the watcher:
            </p>
            <Code>{`sudo systemctl status intermux-watch.service\nsudo systemctl enable --now intermux-watch.service`}</Code>
            <p>
              InterMux changes system networking. Try it first on a machine you can
              recover from a mistake.
            </p>
          </Section>

          <Section id="windows">
            <h2>
              <span>10</span> Windows
            </h2>
            <p>
              Requires 64-bit Windows 10 or 11. Install from the <Link href="/#install">Install section</Link>{" "}
              or download <code>InterMux.exe</code> directly. It is not code-signed yet, so SmartScreen
              warns: choose <strong>More info</strong>, then <strong>Run anyway</strong>.
            </p>
            <p>
              On first launch, click <strong>Set up InterMux</strong> and accept the administrator prompt
              once. This installs the InterMux Engine service and its Wintun adapter. Click{" "}
              <strong>+ Route an app</strong> to create your first route, or drag an app icon or shortcut
              onto a network card. Connect VPNs with their own app; their adapter appears as a network.
            </p>
            <p>
              <strong>Settings</strong> is in the sidebar (Saved routes, Recently removed, Newsletter,
              Recovery, Diagnostics, Updates, and About). Logs live at{" "}
              <code>%LOCALAPPDATA%\InterMux\logs\bridge.log</code> (window) and{" "}
              <code>C:\ProgramData\InterMux\logs\engine.log</code> (engine, administrators only). Use{" "}
              <strong>Settings → Diagnostics → Save report</strong> to save a cleaned zip under{" "}
              <code>%LOCALAPPDATA%\InterMux\reports</code>.
            </p>
            <p>
              Limits: apps that resolve names through the Windows DNS Client service use the default
              network&apos;s DNS even when routed. Uninstall from <strong>Settings → Apps → InterMux</strong>.
            </p>
          </Section>

          <Section id="android">
            <h2>
              <span>11</span> Android
            </h2>
            <p>
              Requires Android 10 or newer on 64-bit ARM (<code>arm64-v8a</code>). No root is needed.
              Download the signed APK and its <code>.sha256</code> file from the{" "}
              <Link href="/#install">Install section</Link>, verify the checksum, and open the APK to
              install it. Android will ask you to allow installing from that source.
            </p>
            <p>
              Tap to add your first route and allow InterMux&apos;s local VPN prompt once. Only routed apps
              enter the VPN; there is no remote VPN server. On dual-SIM phones, tap{" "}
              <strong>Show SIM names</strong> to pick SIMs individually (Android carries mobile data on
              whichever SIM is set for mobile data). Home-screen widgets, app shortcuts, and a Quick
              Settings tile are included.
            </p>
            <p>
              <strong>Settings</strong> holds Saved routes, Recently removed, Networks (DNS and speed
              limits), Always-on VPN, Appearance (InterMux or Material You on Android 12+), Newsletter,
              Recovery, Widgets, Diagnostics (<strong>Share report</strong> and <strong>Share log</strong>),
              Updates, and About. Data stays in private app storage until you share a report or log.
            </p>
            <p>
              Limits: Android allows only one VPN app at a time, InterMux cannot stop or restart other
              apps, DNS lookups without an owning app use the default network when routed apps span
              multiple networks, and pings get replies only while all routed apps share one network and
              none is waiting.
            </p>
          </Section>

          <div className={styles.end}>
            <p>That covers the common path. The README has the full details.</p>
            <div className={styles.endLinks}>
              <a href={`${GITHUB_URL}#readme`} className="btn">
                <BookOpen size={16} strokeWidth={2} aria-hidden="true" />
                Read the README
              </a>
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
