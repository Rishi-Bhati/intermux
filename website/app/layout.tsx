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
  "InterMux is a free, open-source per-app network manager for Linux. Bind each app to Ethernet, Wi-Fi, a tethered phone, or a VPN interface without running apps as root.";

export const metadata: Metadata = {
  metadataBase: new URL(SITE_URL),
  title: {
    default: "InterMux: pick a network for every app on Linux",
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
    "Linux network manager",
    "per-app routing Linux",
    "bind application to network interface",
    "bind app to Wi-Fi or Ethernet",
    "split tunneling Linux",
    "route one app through VPN Linux",
    "Linux network namespace",
    "policy routing Linux",
    "use Wi-Fi and Ethernet at the same time",
    "cgroup v2 nftables routing",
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
    title: "InterMux: pick a network for every app on Linux",
    description,
  },
  twitter: {
    card: "summary_large_image",
    title: "InterMux: pick a network for every app on Linux",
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
