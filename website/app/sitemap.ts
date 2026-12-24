import type { MetadataRoute } from "next";
import { NEWSLETTER_PROJECT_URL, SITE_URL } from "@/lib/config";

const LAST_UPDATED = "2026-12-05";

export default function sitemap(): MetadataRoute.Sitemap {
  return [
    {
      url: `${SITE_URL}/`,
      lastModified: LAST_UPDATED,
      changeFrequency: "weekly",
      priority: 1,
      images: [
        `${SITE_URL}/opengraph-image`,
        `${SITE_URL}/app-preview/dashboard.webp`,
        `${SITE_URL}/app-preview/composer.webp`,
        `${SITE_URL}/app-preview/vpn.webp`,
      ],
    },
    {
      url: `${SITE_URL}/guides`,
      lastModified: LAST_UPDATED,
      changeFrequency: "weekly",
      priority: 0.9,
      images: [`${SITE_URL}/guides/opengraph-image`],
    },
    {
      url: `${SITE_URL}/docs`,
      lastModified: LAST_UPDATED,
      changeFrequency: "weekly",
      priority: 0.9,
      images: [`${SITE_URL}/docs/opengraph-image`],
    },
    ...(NEWSLETTER_PROJECT_URL
      ? [{ url: `${SITE_URL}/newsletter`, changeFrequency: "yearly" as const, priority: 0.4 }]
      : []),
    { url: `${SITE_URL}/privacy`, changeFrequency: "yearly", priority: 0.2 },
  ];
}
