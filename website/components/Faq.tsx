import { Plus } from "lucide-react";
import { GITHUB_URL } from "@/lib/config";
import styles from "./Faq.module.css";

export const faqs: Array<{ q: string; a: string }> = [
  {
    q: "Is it a VPN?",
    a: "No. Nothing is encrypted or tunnelled. It only picks which of your own connections each app uses.",
  },
  {
    q: "Can I use Wi-Fi and Ethernet at the same time?",
    a: "Yes. On Linux, Windows, and Android you can use multiple connections at once—for example, keeping downloads on Ethernet while your browser uses Wi-Fi and calls use a tethered phone. On Linux, two Wi-Fi cards on the same router also work: each carries its own downloads.",
  },
  {
    q: "Can I route only one app through a VPN?",
    a: "Yes, on Linux and Windows. InterMux supports tun, tap, WireGuard (wg), and PPP interfaces, so one app can use a VPN tunnel while the rest of your system stays on its normal connection. Android allows only one VPN app at a time, so InterMux cannot run alongside another VPN there.",
  },
  {
    q: "What do I need?",
    a: "Linux (x86-64 with glibc 2.35+ for the pre-built bundle, or build from source on ARM/musl; systemd runs the watcher), 64-bit Windows 10 or 11, or 64-bit ARM Android 10 or newer — plus two or more network connections.",
  },
  {
    q: "Do my apps run as root?",
    a: "Never. On Linux, a polkit-gated helper sets up the network and your apps run as you. On Windows, the InterMux Engine service runs as SYSTEM while the window and your apps run as you. On Android, no root is needed.",
  },
  {
    q: "Can I move an app that is already open?",
    a: "Yes. Move it in the window on Linux (when it is alone in its route), Windows, or Android, or use intermux adopt on the Linux command line. With \"Reconnect open connections when moving an app\" on (the default), open connections switch to the new route.",
  },
  {
    q: "Is InterMux a ForceBindIP alternative?",
    a: "Yes. Instead of DLL or LD_PRELOAD socket hooks that break on modern multi-process apps or leak DNS, InterMux uses network namespaces and cgroup v2 packet marks on Linux, a Wintun-based engine on Windows, and an on-device VPN service on Android.",
  },
  {
    q: "Can I throttle or limit bandwidth per network?",
    a: "Yes. Set download and upload limits in Mbit/s per network on Linux (via tc or intermux limit), Windows, and Android.",
  },
  {
    q: "How do I undo it?",
    a: "Use Settings → Recovery → Reset everything in the desktop window (or intermux reset on Linux). On Linux, run the installer with --uninstall. On Windows, uninstall InterMux from Settings → Apps. On Android, remove your routes or uninstall the app.",
  },
];

export default function Faq() {
  return (
    <section id="faq" className={styles.section} aria-labelledby="faq-title">
      <div className={styles.inner}>
        <div className={styles.head}>
          <span className="eyebrow">FAQ</span>
          <h2 id="faq-title" className="section-title">
            Questions, answered.
          </h2>
          <p className="section-lede">
            More? <a href={`${GITHUB_URL}/issues`}>Ask on GitHub</a>.
          </p>
        </div>

        <div className={styles.list}>
          {faqs.map((f, i) => (
            <details key={f.q} className={styles.item} open={i === 0}>
              <summary>
                <span>{f.q}</span>
                <Plus size={18} strokeWidth={2} aria-hidden="true" className={styles.plus} />
              </summary>
              <p>{f.a}</p>
            </details>
          ))}
        </div>
      </div>
    </section>
  );
}
