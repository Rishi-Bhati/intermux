import { ImageResponse } from "next/og";

export const alt = "InterMux Per-App Network Routing & Split Tunneling Guides for Linux";
export const size = { width: 1200, height: 630 };
export const contentType = "image/png";

const topics = [
  { label: "Per-app VPN split tunneling", iface: "wg0 / tun0", color: "#a78bfa" },
  { label: "Wi-Fi + Ethernet at the same time", iface: "wlan0 + eth0", color: "#38c8f0" },
  { label: "ForceBindIP alternative for Linux", iface: "netns + cgroup", color: "#3fd69a" },
];

/** Share card for the /guides route. */
export default function Image() {
  return new ImageResponse(
    (
      <div
        style={{
          width: "100%",
          height: "100%",
          display: "flex",
          background: "#0c0d0e",
          color: "#e9eaeb",
          padding: 72,
          fontFamily: "sans-serif",
          backgroundImage:
            "linear-gradient(to right, rgba(255,255,255,0.04) 1px, transparent 1px), linear-gradient(to bottom, rgba(255,255,255,0.04) 1px, transparent 1px)",
          backgroundSize: "56px 56px",
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", justifyContent: "space-between", flex: 1, paddingRight: 40 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 16, fontSize: 32, fontWeight: 600 }}>
            <svg width="44" height="44" viewBox="0 0 64 64" fill="none">
              <path d="M12 52V12M52 52V12" stroke="#868b91" strokeWidth="8" strokeLinecap="round" />
              <path d="M12 12L32 36L52 12" stroke="#3a5aff" strokeWidth="8" strokeLinecap="round" strokeLinejoin="round" />
              <circle cx="12" cy="12" r="8" fill="#3a5aff" />
              <circle cx="52" cy="12" r="8" fill="#3a5aff" />
              <circle cx="32" cy="36" r="9.5" fill="#3a5aff" />
              <rect x="4" y="44" width="16" height="16" rx="3.5" fill="#e9eaeb" />
              <rect x="44" y="44" width="16" height="16" rx="3.5" fill="#e9eaeb" />
            </svg>
            InterMux · Guides
          </div>
          <div style={{ display: "flex", flexDirection: "column", fontSize: 64, fontWeight: 700, lineHeight: 1.05, letterSpacing: -2 }}>
            <span>Per-app routing</span>
            <span style={{ color: "#868b91" }}>for every setup.</span>
          </div>
          <div style={{ display: "flex", fontSize: 24, color: "#868b91" }}>
            Split tunneling · Dual-WAN · Bandwidth limits on Linux
          </div>
        </div>

        <div style={{ display: "flex", flexDirection: "column", justifyContent: "center", gap: 20, width: 470 }}>
          {topics.map((t) => (
            <div
              key={t.label}
              style={{
                display: "flex",
                flexDirection: "column",
                gap: 6,
                padding: "20px 24px",
                background: "#121315",
                border: "1px solid #33363a",
                borderLeft: `4px solid ${t.color}`,
                borderRadius: 6,
              }}
            >
              <span style={{ fontSize: 22, fontWeight: 600, color: "#e9eaeb" }}>{t.label}</span>
              <span style={{ fontSize: 18, fontFamily: "monospace", color: t.color }}>{t.iface}</span>
            </div>
          ))}
        </div>
      </div>
    ),
    size,
  );
}
