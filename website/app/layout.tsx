import type { Metadata, Viewport } from "next";
import { JetBrains_Mono, Schibsted_Grotesk } from "next/font/google";
import { Analytics } from "@vercel/analytics/next";
import { SITE_URL } from "@/lib/config";
import "./globals.css";

const sans = Schibsted_Grotesk({
  variable: "--font-sans",
  subsets: ["latin"],
  display: "swap",
});

const mono = JetBrains_Mono({
  variable: "--font-mono",
  subsets: ["latin"],
  display: "swap",
});

const description =
  "Free, open-source per-app network routing and split tunneling for Linux. Bind or move any app to Wi-Fi, Ethernet, USB tethering, or a VPN — GUI & CLI, no root apps.";

export const metadata: Metadata = {
  metadataBase: new URL(SITE_URL),
  title: {
    default: "InterMux: per-app network routing & split tunneling for Linux",
    template: "%s · InterMux",
  },
  description,
  applicationName: "InterMux",
  authors: [{ name: "Rishi Bhati", url: "https://github.com/Rishi-Bhati" }],
  creator: "Rishi Bhati",
  publisher: "InterMux",
  category: "technology",
  keywords: [
    "InterMux",
    "per-app network routing",
    "per app network routing",
    "per-app routing Linux",
    "application specific routing Linux",
    "Linux network manager",
    "split tunneling Linux",
    "per-app VPN Linux",
    "route one app through VPN Linux",
    "WireGuard split tunneling per app",
    "bind application to network interface",
    "force app to use Wi-Fi or Ethernet",
    "use Wi-Fi and Ethernet at the same time",
    "dual WAN Linux per app",
    "ForceBindIP Linux alternative",
    "ForceBindIP alternative",
    "Linux network namespace manager",
    "policy routing Linux",
    "cgroup v2 nftables routing",
    "per-app bandwidth limiter Linux",
    "traffic splitter Linux",
  ],
  robots: {
    index: true,
    follow: true,
    googleBot: {
      index: true,
      follow: true,
      "max-image-preview": "large",
      "max-snippet": -1,
      "max-video-preview": -1,
    },
  },
  openGraph: {
    type: "website",
    locale: "en_US",
    siteName: "InterMux",
    title: "InterMux: per-app network routing & split tunneling for Linux",
    description,
  },
  twitter: {
    card: "summary_large_image",
    title: "InterMux: per-app network routing & split tunneling for Linux",
    description,
  },
};

export const viewport: Viewport = {
  themeColor: "#0c0d0e",
};

export default function RootLayout({ children }: LayoutProps<"/">) {
  return (
    <html lang="en" className={`${sans.variable} ${mono.variable}`}>
      {/* Browser extensions (dark-mode and transition tweakers) add inline styles to <body> before React
          hydrates. suppressHydrationWarning ignores attribute differences on this element only. */}
      <body suppressHydrationWarning>
        {children}
        <Analytics />
      </body>
    </html>
  );
}
