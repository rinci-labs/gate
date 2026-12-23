import type { APIRoute } from "astro"

/**
 * The site is one page, so the sitemap is written by hand rather than pulled in
 * as an integration. Add a URL here when a page is added.
 */
const pages = ["/"]

export const GET: APIRoute = ({ site }) => {
  const origin = site ?? new URL("https://gate.rin.ci")
  const urls = pages
    .map((path) => `  <url><loc>${new URL(path, origin).href}</loc></url>`)
    .join("\n")

  return new Response(
    `<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
${urls}
</urlset>
`,
    { headers: { "Content-Type": "application/xml; charset=utf-8" } },
  )
}
