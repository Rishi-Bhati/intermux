import type { Metadata } from "next";
import Closing from "@/components/Closing";
import Faq, { faqs } from "@/components/Faq";
import Features from "@/components/Features";
import Footer from "@/components/Footer";
import Hero from "@/components/Hero";
import Install from "@/components/Install";
import Story from "@/components/Story";
import Switchboard from "@/components/Switchboard";
import { GITHUB_URL, SITE_URL, TARBALL_URL, VERSION } from "@/lib/config";

export const metadata: Metadata = {
  alternates: {
    canonical: "/",
  },
  openGraph: {
    url: "/",
  },
};

// Structured data, so search engines can show InterMux as a free Linux app with its video, site info, and FAQ.
const jsonLd = [
  {
    "@context": "https://schema.org",
    "@type": "WebSite",
    name: "InterMux",
    url: SITE_URL,
    description:
      "Free, open-source per-app network routing and split tunneling for Linux. Bind or move any app to Ethernet, Wi-Fi, a tethered phone, or a VPN interface.",
  },
  {
    "@context": "https://schema.org",
    "@type": "SoftwareApplication",
    name: "InterMux",
    url: SITE_URL,
    sameAs: [GITHUB_URL],
    description:
      "Per-app network routing and split tunneling manager for Linux. Bind each application to Ethernet, Wi-Fi, USB tethering, or a WireGuard/OpenVPN tunnel without running apps as root.",
    applicationCategory: "UtilitiesApplication",
    applicationSubCategory: "NetworkManager",
    operatingSystem: "Linux",
    softwareVersion: VERSION,
    license: "https://opensource.org/licenses/MIT",
    isAccessibleForFree: true,
    downloadUrl: TARBALL_URL,
    installUrl: `${SITE_URL}/#install`,
    codeRepository: GITHUB_URL,
    image: `${SITE_URL}/opengraph-image`,
    screenshot: [
      `${SITE_URL}/app-preview/dashboard.webp`,
      `${SITE_URL}/app-preview/composer.webp`,
      `${SITE_URL}/app-preview/vpn.webp`,
    ],
    keywords:
      "per-app network routing, split tunneling Linux, bind application to network interface, ForceBindIP Linux alternative, dual WAN Linux, network namespace",
    author: {
      "@type": "Person",
      name: "Rishi Bhati",
      url: "https://github.com/Rishi-Bhati",
    },
    featureList: [
      "Per-application Linux network namespace binding",
      "Route already-running apps with cgroup v2 and nftables",
      "Per-app VPN split tunneling for WireGuard, OpenVPN, and PPP",
      "Simultaneous Wi-Fi, Ethernet, and USB tethering (dual-WAN)",
      "Per-namespace DNS presets and custom IPv4 resolvers",
      "Per-interface download and upload bandwidth limits via tc",
      "Live traffic monitoring and public IP verification",
      "Desktop GUI and scriptable CLI with polkit privilege separation",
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
