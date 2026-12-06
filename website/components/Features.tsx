import { ArrowRightLeft, Eraser, Globe, PanelsTopLeft, Radar, ShieldCheck } from "lucide-react";
import type { ReactNode } from "react";
import styles from "./Features.module.css";

const features: Array<{ icon: ReactNode; title: string; desc: string; tag: string }> = [
  {
    icon: <ArrowRightLeft size={20} strokeWidth={1.8} />,
    title: "Move apps that are already open",
    desc: "Shift a running app onto Wi-Fi, Ethernet, or a VPN interface via cgroup v2 and nftables packet marks without closing it.",
    tag: "intermux adopt",
  },
  {
    icon: <Radar size={20} strokeWidth={1.8} />,
    title: "Verify your exit IP per link",
    desc: "Confirm the external IP address of each bound namespace or WireGuard/OpenVPN split-tunnel link before sending traffic.",
    tag: "intermux verify",
  },
  {
    icon: <Globe size={20} strokeWidth={1.8} />,
    title: "Keeps your browser profile",
    desc: "Run Firefox or Chromium on a separate network connection with your own profile, or launch a second isolated browser window.",
    tag: "--separate-profile",
  },
  {
    icon: <PanelsTopLeft size={20} strokeWidth={1.8} />,
    title: "GUI window or scriptable CLI",
    desc: "Configure per-app routing, simultaneous Wi-Fi and Ethernet lanes, custom DNS presets, and tc bandwidth limits from GUI or CLI.",
    tag: "intermux --help",
  },
  {
    icon: <Eraser size={20} strokeWidth={1.8} />,
    title: "Cleans up when the app closes",
    desc: "A systemd watcher tears down idle network namespaces, policy routing tables, and NAT rules automatically once an app exits.",
    tag: "intermux reset",
  },
  {
    icon: <ShieldCheck size={20} strokeWidth={1.8} />,
    title: "Your apps never run as root",
    desc: "Only network plumbing runs through a minimal polkit-gated helper; apps always run as your user — a safer ForceBindIP alternative for Linux.",
    tag: "polkit",
  },
];

export default function Features() {
  return (
    <section id="features" className={styles.section} aria-labelledby="features-title">
      <span className="eyebrow">Features</span>
      <h2 id="features-title" className="section-title">
        Small tool. Careful details.
      </h2>

      <ul className={styles.grid}>
        {features.map((f) => (
          <li key={f.title} className={styles.item}>
            <span className={styles.icon} aria-hidden="true">
              {f.icon}
            </span>
            <h3>{f.title}</h3>
            <p>{f.desc}</p>
            <code className={styles.tag}>{f.tag}</code>
          </li>
        ))}
      </ul>
    </section>
  );
}
