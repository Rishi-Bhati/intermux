import { ArrowRightLeft, Eraser, Globe, PanelsTopLeft, Radar, ShieldCheck } from "lucide-react";
import type { ReactNode } from "react";
import styles from "./Features.module.css";

const features: Array<{ icon: ReactNode; title: string; desc: string; tag: string }> = [
  {
    icon: <ArrowRightLeft size={20} strokeWidth={1.8} />,
    title: "Move apps that are already open",
    desc: "Move a running app to another network without closing it on Linux (when alone in its route), Windows, and Android, or run intermux adopt on Linux.",
    tag: "Linux · Windows · Android",
  },
  {
    icon: <Radar size={20} strokeWidth={1.8} />,
    title: "Verify your exit IP per link",
    desc: "Check which external IP address each connection uses before sending traffic, right from the Details panel or intermux verify.",
    tag: "intermux verify",
  },
  {
    icon: <Globe size={20} strokeWidth={1.8} />,
    title: "Saved routes and auto-restore",
    desc: "Routes survive restarts and reboots. While a network is away, routed apps pause instead of leaking, and reconnect when the same network returns.",
    tag: "Auto-restore",
  },
  {
    icon: <PanelsTopLeft size={20} strokeWidth={1.8} />,
    title: "GUI, tray, widgets, or CLI",
    desc: "Card dashboard with drag and drop on Linux and Windows, tray menus with Move to, Android widgets and shortcuts, custom DNS and speed limits, and a full Linux CLI.",
    tag: "intermux --help",
  },
  {
    icon: <Eraser size={20} strokeWidth={1.8} />,
    title: "Clean teardown and undo",
    desc: "Remove a route in one click with Undo and Recently removed. Idle namespaces are cleaned up on Linux, and Reset everything clears every rule.",
    tag: "intermux reset",
  },
  {
    icon: <ShieldCheck size={20} strokeWidth={1.8} />,
    title: "Your apps never run as root",
    desc: "Linux uses a minimal polkit-gated helper, Windows uses a SYSTEM engine service, and Android needs no root. Your apps keep running as you.",
    tag: "Unprivileged apps",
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
