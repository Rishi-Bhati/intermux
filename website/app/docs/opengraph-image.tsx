import { ImageResponse } from "next/og";

export const alt = "InterMux Documentation & CLI Guide for Linux, Windows, and Android";
export const size = { width: 1200, height: 630 };
export const contentType = "image/png";

const commands = [
  { cmd: "intermux bind --app firefox --iface wlan0", color: "#38c8f0" },
  { cmd: "intermux adopt --app zoom --iface usb0", color: "#a78bfa" },
  { cmd: "intermux status", color: "#3fd69a" },
];

/** Share card for the /docs route. */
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
        <div style={{ display: "flex", flexDirection: "column", justifyContent: "space-between", flex: 1, paddingRight: 48 }}>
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
            InterMux · Docs
          </div>
          <div style={{ display: "flex", flexDirection: "column", fontSize: 70, fontWeight: 700, lineHeight: 1.04, letterSpacing: -2.5 }}>
            <span>CLI &amp; GUI</span>
            <span style={{ color: "#868b91" }}>reference guide.</span>
          </div>
          <div style={{ display: "flex", fontSize: 25, color: "#868b91" }}>
            Bind apps, set per-interface DNS &amp; limits, adopt running sessions
          </div>
        </div>

        <div style={{ display: "flex", flexDirection: "column", justifyContent: "center", gap: 20, width: 470 }}>
          {commands.map((c) => (
            <div
              key={c.cmd}
              style={{
                display: "flex",
                alignItems: "center",
                padding: "20px 22px",
                background: "#121315",
                border: "1px solid #33363a",
                borderLeft: `4px solid ${c.color}`,
                borderRadius: 6,
                fontSize: 19,
                fontFamily: "monospace",
                color: "#e9eaeb",
              }}
            >
              <span style={{ color: "#868b91", marginRight: 10 }}>$</span>
              <span>{c.cmd}</span>
            </div>
          ))}
        </div>
      </div>
    ),
    size,
  );
}
