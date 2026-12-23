// @ts-check
import tailwindcss from "@tailwindcss/vite"
import { defineConfig } from "astro/config"

// Static output: the page has no server-rendered state. Whether there is a
// release to download is looked up once, while building (src/lib/release.ts).
export default defineConfig({
  site: "https://gate.rin.ci",
  vite: { plugins: [tailwindcss()] },
})
