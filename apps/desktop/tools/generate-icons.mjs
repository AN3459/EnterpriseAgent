import fs from 'node:fs/promises';
import { deflateSync } from 'node:zlib';

const target = new URL('../build-resources/icon.png', import.meta.url);
try {
  await fs.access(target);
  console.log('Using existing build-resources/icon.png');
  process.exit(0);
} catch (error) {
  if (error.code !== 'ENOENT') throw error;
}

const size = 512;
const blue = [13, 46, 160, 255];
const white = [255, 255, 255, 255];
const clear = [0, 0, 0, 0];

function roundedRect(x, y, left, top, width, height, radius) {
  const dx = x - Math.max(left + radius, Math.min(x, left + width - radius));
  const dy = y - Math.max(top + radius, Math.min(y, top + height - radius));
  return dx * dx + dy * dy <= radius * radius;
}

function sample(x, y) {
  if (!roundedRect(x, y, 12, 12, 488, 488, 112)) return clear;
  const hat = roundedRect(x, y, 159, 101, 194, 100, 34) || roundedRect(x, y, 124, 175, 264, 36, 18);
  const head =
    roundedRect(x, y, 125, 229, 262, 140, 62) ||
    roundedRect(x, y, 107, 264, 30, 69, 14) ||
    roundedRect(x, y, 375, 264, 30, 69, 14);
  if (!hat && !head) return blue;
  const eye = roundedRect(x, y, 190, 273, 29, 54, 14) || roundedRect(x, y, 293, 273, 29, 54, 14);
  return eye ? blue : white;
}

const stride = size * 4 + 1;
const raster = Buffer.alloc(stride * size);
for (let y = 0; y < size; y++) {
  for (let x = 0; x < size; x++) {
    const pixels = [
      sample(x + 0.25, y + 0.25),
      sample(x + 0.75, y + 0.25),
      sample(x + 0.25, y + 0.75),
      sample(x + 0.75, y + 0.75),
    ].filter((color) => color[3]);
    if (pixels.length === 0) continue;
    const offset = y * stride + 1 + x * 4;
    for (let channel = 0; channel < 3; channel++) {
      raster[offset + channel] = Math.round(
        pixels.reduce((total, color) => total + color[channel], 0) / pixels.length,
      );
    }
    raster[offset + 3] = Math.round((pixels.length * 255) / 4);
  }
}

function chunk(name, data) {
  const contents = Buffer.concat([Buffer.from(name, 'ascii'), data]);
  let crc = 0xffffffff;
  for (const byte of contents) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit++) crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
  }
  const result = Buffer.alloc(contents.length + 8);
  result.writeUInt32BE(data.length);
  contents.copy(result, 4);
  result.writeUInt32BE((crc ^ 0xffffffff) >>> 0, result.length - 4);
  return result;
}

const header = Buffer.alloc(13);
header.writeUInt32BE(size, 0);
header.writeUInt32BE(size, 4);
header[8] = 8;
header[9] = 6;
const png = Buffer.concat([
  Buffer.from('89504e470d0a1a0a', 'hex'),
  chunk('IHDR', header),
  chunk('IDAT', deflateSync(raster, { level: 9 })),
  chunk('IEND', Buffer.alloc(0)),
]);

await fs.mkdir(new URL('.', target), { recursive: true });
try {
  await fs.writeFile(target, png, { flag: 'wx' });
  console.log('Generated 512 × 512 build-resources/icon.png');
} catch (error) {
  if (error.code !== 'EEXIST') throw error;
}
