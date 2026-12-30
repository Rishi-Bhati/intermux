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
  "Free, open-source per-app network routing and split tunneling for Linux, Windows, and Android. Bind or move apps to Wi-Fi, Ethernet, mobile data, USB tethering, or a VPN.";

export const metadata: Metadata = {
  metadataBase: new URL(SITE_URL),
  title: {
    default: "InterMux: per-app network routing for Linux, Windows & Android",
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
    "per-app routing Windows",
    "per-app routing Android",
    "application specific routing",
    "split tunneling Linux",
    "split tunneling Windows",
    "split tunneling Android",
    "per-app VPN Linux",
    "route one app through VPN",
    "WireGuard split tunneling per app",
    "bind application to network interface",
    "force app to use Wi-Fi or Ethernet",
    "use Wi-Fi and Ethernet at the same time",
    "dual WAN per app",
    "ForceBindIP alternative",
    "Linux network namespace manager",
    "policy routing Linux",
    "cgroup v2 nftables routing",
    "per-app bandwidth limiter",
    "traffic splitter",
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
    title: "InterMux: per-app network routing for Linux, Windows & Android",
    description,
  },
  twitter: {
    card: "summary_large_image",
    title: "InterMux: per-app network routing for Linux, Windows & Android",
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
