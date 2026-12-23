// Makes the picture of the window that the page shows.
//
// `cargo test` draws every state of the window with the app's own renderer and
// sample profiles, and writes them uncompressed to target/preview. This takes
// the 200% render of the main window and stores it compressed. Run it after
// the window's look changes:
//
//   cargo test && cd site && bun run shot
import { fileURLToPath } from "node:url"
import sharp from "sharp"

const from = fileURLToPath(new URL("../../target/preview/main-200.png", import.meta.url))
const to = fileURLToPath(new URL("../src/assets/window.png", import.meta.url))

const { width, height, size } = await sharp(from).png({ compressionLevel: 9 }).toFile(to)
console.log(`${to}: ${width} x ${height}, ${Math.round(size / 1024)} KiB`)
