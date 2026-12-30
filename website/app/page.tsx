import type { Metadata } from "next";
import Closing from "@/components/Closing";
import Faq, { faqs } from "@/components/Faq";
import Features from "@/components/Features";
import Footer from "@/components/Footer";
import Hero from "@/components/Hero";
import Install from "@/components/Install";
import Story from "@/components/Story";
import Switchboard from "@/components/Switchboard";
import { GITHUB_URL, RELEASES_URL, SITE_URL, VERSION } from "@/lib/config";

export const metadata: Metadata = {
  alternates: {
    canonical: "/",
  },
  openGraph: {
    url: "/",
  },
};

// Structured data for search engines: InterMux as a free app for Linux, Windows, and Android, with site info and FAQ.
const jsonLd = [
  {
    "@context": "https://schema.org",
    "@type": "WebSite",
    name: "InterMux",
    url: SITE_URL,
    description:
      "Free, open-source per-app network routing and split tunneling for Linux, Windows, and Android. Bind or move any app to Ethernet, Wi-Fi, mobile data, a tethered phone, or a VPN interface.",
  },
  {
    "@context": "https://schema.org",
    "@type": "SoftwareApplication",
    name: "InterMux",
    url: SITE_URL,
    sameAs: [GITHUB_URL],
    description:
      "Per-app network routing and split tunneling manager for Linux, Windows, and Android. Bind each application to Ethernet, Wi-Fi, mobile data, USB tethering, or a VPN tunnel without running apps as root.",
    applicationCategory: "UtilitiesApplication",
    applicationSubCategory: "NetworkManager",
    operatingSystem: "Linux, Windows 10/11, Android 10+",
    softwareVersion: VERSION,
    license: "https://opensource.org/licenses/MIT",
    isAccessibleForFree: true,
    downloadUrl: RELEASES_URL,
    installUrl: `${SITE_URL}/#install`,
    codeRepository: GITHUB_URL,
    image: `${SITE_URL}/opengraph-image`,
    screenshot: [
      `${SITE_URL}/app-preview/dashboard.webp`,
      `${SITE_URL}/app-preview/composer.webp`,
      `${SITE_URL}/app-preview/vpn.webp`,
    ],
    keywords:
      "per-app network routing, split tunneling, bind application to network interface, ForceBindIP alternative, dual WAN, network namespace, Windows, Android",
    author: {
      "@type": "Person",
      name: "Rishi Bhati",
      url: "https://github.com/Rishi-Bhati",
    },
    featureList: [
      "Per-app routing on Linux, Windows 10/11, and Android 10+",
      "Saved routes with automatic restore when a network returns",
      "Move running apps without closing them (Linux alone-in-route, Windows, Android)",
      "Simultaneous Wi-Fi, Ethernet, USB tethering, and mobile data (including dual-SIM selection on Android)",
      "Per-app VPN split tunneling for WireGuard, OpenVPN, and PPP on desktop",
      "Per-network DNS presets and custom IPv4 resolvers",
      "Per-network download and upload speed limits",
      "Drag and drop apps between networks and drop app icons to route them",
      "Tray icon on Linux and Windows with Move to and speed limits",
      "Home-screen widgets, shortcuts, and Quick Settings tile on Android",
      "Unprivileged apps with polkit helper on Linux, SYSTEM service on Windows, and no root on Android",
    ],
    offers: { "@type": "Offer", price: "0", priceCurrency: "USD" },
  },
  {
    "@context": "https://schema.org",
    "@type": "FAQPage",
    mainEntity: faqs.map((f) => ({
      "@type": "Question",
      name: f.q,
      acceptedAnswer: { "@type": "Answer", text: f.a },
    })),
  },
];

export default function Home() {
  return (
    <main>
      <script
        type="application/ld+json"
        dangerouslySetInnerHTML={{ __html: JSON.stringify(jsonLd).replace(/</g, "\\u003c") }}
      />
      <Hero />
      <div className="grid-texture">
        <Story />
        <Switchboard />
        <Features />
        <Install />
        <Faq />
        <Closing />
        <Footer />
      </div>
    </main>
  );
}
