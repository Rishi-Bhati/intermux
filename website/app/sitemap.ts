import type { MetadataRoute } from "next";
import { SITE_URL } from "@/lib/config";

const LAST_UPDATED = "2026-12-02";

export default function sitemap(): MetadataRoute.Sitemap {
  return [
    {
      url: `${SITE_URL}/`,
      lastModified: LAST_UPDATED,
      changeFrequency: "weekly",
      priority: 1,
      images: [`${SITE_URL}/opengraph-image`],
      videos: [
        {
          title: "InterMux walkthrough: route each Linux app through its own network interface",
          thumbnail_loc: `${SITE_URL}/video/intermux-demo-poster.jpg`,
          description:
            "Pick a network interface, bind desktop applications, start bindings with one password prompt, and monitor live speeds and public IPs per app on Linux.",
          content_loc: `${SITE_URL}/video/intermux-demo.mp4`,
          duration: 38,
          publication_date: "2026-11-08",
          family_friendly: "yes",
        },
      ],
    },
    {
      url: `${SITE_URL}/docs`,
      lastModified: LAST_UPDATED,
      changeFrequency: "weekly",
      priority: 0.9,
      images: [`${SITE_URL}/docs/opengraph-image`],
    },
  ];
}
