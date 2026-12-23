// Builds packaging/gate.ico: the RINCI mark on an ink tile, laid out on whole pixels at every
// size so it stays sharp at 16 px. Run with `node packaging/icon.mjs` (or bun) after changing it.
import { writeFileSync } from 'node:fs';
import { deflateSync } from 'node:zlib';

const INK = [0x0a, 0x0b, 0x0a];
const PAPER = [0xf4, 0xf5, 0xf3];
const SIGNAL = [0x6f, 0xbf, 0x95];
const SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256];

/** RGBA pixels, top row first. */
function draw(size) {
  const px = new Uint8Array(size * size * 4);
  const radius = size * 0.22;
  // The tile, with its corners smoothed by 4 x 4 samples per pixel.
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      let inside = 0;
      for (let sy = 0; sy < 4; sy++) {
        for (let sx = 0; sx < 4; sx++) {
          const px0 = x + (sx + 0.5) / 4;
          const py0 = y + (sy + 0.5) / 4;
          const dx = Math.max(radius - px0, px0 - (size - radius), 0);
          const dy = Math.max(radius - py0, py0 - (size - radius), 0);
          if (dx * dx + dy * dy <= radius * radius) inside++;
        }
      }
      px.set([...INK, Math.round((inside / 16) * 255)], (y * size + x) * 4);
    }
  }
  // The mark (brand/assets/logo-icon.svg): a stem, a bar, and the accent square, on one module.
  const m = Math.max(1, Math.round(size * 0.125));
  const height = Math.round(m * 4.5);
  const bar = Math.round(m * 2.62);
  const gap = Math.max(1, Math.round(m * 0.47));
  const x0 = Math.round((size - (bar + gap + m)) / 2);
  const y0 = Math.round((size - height) / 2);
  const fill = (x, y, w, h, color) => {
    for (let row = y; row < y + h; row++) {
      for (let col = x; col < x + w; col++) px.set([...color, 255], (row * size + col) * 4);
    }
  };
  fill(x0, y0, bar, m, PAPER);
  fill(x0, y0, m, height, PAPER);
  fill(x0 + bar + gap, y0, m, m, SIGNAL);
  return px;
}

const CRC = Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c >>> 0;
});

function chunk(type, data) {
  const body = Buffer.concat([Buffer.from(type, 'ascii'), data]);
  let crc = 0xffffffff;
  for (const byte of body) crc = CRC[(crc ^ byte) & 0xff] ^ (crc >>> 8);
  const out = Buffer.alloc(body.length + 8);
  out.writeUInt32BE(data.length, 0);
  body.copy(out, 4);
  out.writeUInt32BE((crc ^ 0xffffffff) >>> 0, body.length + 4);
  return out;
}

function png(size, px) {
  const header = Buffer.alloc(13);
  header.writeUInt32BE(size, 0);
  header.writeUInt32BE(size, 4);
  header.set([8, 6, 0, 0, 0], 8);
  const rows = Buffer.alloc(size * (size * 4 + 1));
  for (let y = 0; y < size; y++) rows.set(px.subarray(y * size * 4, (y + 1) * size * 4), y * (size * 4 + 1) + 1);
  const signature = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  return Buffer.concat([signature, chunk('IHDR', header), chunk('IDAT', deflateSync(rows, { level: 9 })), chunk('IEND', Buffer.alloc(0))]);
}

/** A 32-bit bitmap entry: older tools only read PNG at 256 px. */
function bitmap(size, px) {
  const maskRow = Math.ceil(size / 32) * 4;
  const out = Buffer.alloc(40 + size * size * 4 + maskRow * size);
  out.writeUInt32LE(40, 0);
  out.writeInt32LE(size, 4);
  out.writeInt32LE(size * 2, 8);
  out.writeUInt16LE(1, 12);
  out.writeUInt16LE(32, 14);
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const from = ((size - 1 - y) * size + x) * 4;
      out.set([px[from + 2], px[from + 1], px[from], px[from + 3]], 40 + (y * size + x) * 4);
    }
  }
  return out;
}

const images = SIZES.map((size) => {
  const px = draw(size);
  return { size, data: size >= 256 ? png(size, px) : bitmap(size, px) };
});
const directory = Buffer.alloc(6 + images.length * 16);
directory.writeUInt16LE(1, 2);
directory.writeUInt16LE(images.length, 4);
let offset = directory.length;
images.forEach(({ size, data }, i) => {
  const at = 6 + i * 16;
  directory.set([size % 256, size % 256, 0, 0], at);
  directory.writeUInt16LE(1, at + 4);
  directory.writeUInt16LE(32, at + 6);
  directory.writeUInt32LE(data.length, at + 8);
  directory.writeUInt32LE(offset, at + 12);
  offset += data.length;
});
const target = new URL('./gate.ico', import.meta.url);
writeFileSync(target, Buffer.concat([directory, ...images.map((image) => image.data)]));
console.log(`gate.ico: ${SIZES.join(', ')} px, ${offset} bytes`);
