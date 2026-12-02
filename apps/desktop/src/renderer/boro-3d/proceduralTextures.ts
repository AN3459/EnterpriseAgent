/**
 * Lightweight procedural CanvasTextures required by Boro's floating-head PBR materials:
 * CNC knurled micrometer ear-dial albedo/normal, soft contact shadow, and warm amber LED bloom halo.
 */
import * as THREE from 'three';

export interface ProceduralTextureSet {
  dialAlbedo: THREE.CanvasTexture;
  dialNormal: THREE.CanvasTexture;
  contactShadowAlpha: THREE.CanvasTexture;
  amberGlowHalo: THREE.CanvasTexture;
  dispose: () => void;
}

function makeCanvas(width: number, height: number): [HTMLCanvasElement, CanvasRenderingContext2D] {
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext('2d')!;
  return [canvas, ctx];
}

function createSeededRandom(seedInit: number): () => number {
  let seed = seedInit >>> 0;
  return () => {
    seed = (seed * 1664525 + 1013904223) >>> 0;
    return seed / 4294967296;
  };
}

function heightfieldToNormalCanvas(
  heights: Float32Array,
  width: number,
  height: number,
  strength: number,
): HTMLCanvasElement {
  const [canvas, ctx] = makeCanvas(width, height);
  const img = ctx.createImageData(width, height);
  const data = img.data;

  const sample = (x: number, y: number): number => {
    const sx = ((x % width) + width) % width;
    const sy = Math.max(0, Math.min(height - 1, y));
    return heights[sy * width + sx];
  };

  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const tl = sample(x - 1, y - 1);
      const t = sample(x, y - 1);
      const tr = sample(x + 1, y - 1);
      const l = sample(x - 1, y);
      const r = sample(x + 1, y);
      const bl = sample(x - 1, y + 1);
      const b = sample(x, y + 1);
      const br = sample(x + 1, y + 1);

      const dx = (tr + 2 * r + br - (tl + 2 * l + bl)) * strength;
      const dy = (bl + 2 * b + br - (tl + 2 * t + tr)) * strength;
      const dz = 1.0;
      const invLen = 1 / Math.sqrt(dx * dx + dy * dy + dz * dz);

      const idx = (y * width + x) * 4;
      data[idx] = Math.round((-dx * invLen * 0.5 + 0.5) * 255);
      data[idx + 1] = Math.round((-dy * invLen * 0.5 + 0.5) * 255);
      data[idx + 2] = Math.round((dz * invLen * 0.5 + 0.5) * 255);
      data[idx + 3] = 255;
    }
  }

  ctx.putImageData(img, 0, 0);
  return canvas;
}

function createMicrometerDialTextures(maxAnisotropy: number): {
  albedo: THREE.CanvasTexture;
  normal: THREE.CanvasTexture;
} {
  const width = 512;
  const height = 128;
  const [albedoCanvas, ctx] = makeCanvas(width, height);
  const heights = new Float32Array(width * height);
  heights.fill(0.5);

  const grad = ctx.createLinearGradient(0, 0, 0, height);
  grad.addColorStop(0, '#CBC5BC');
  grad.addColorStop(0.26, '#E4DFD7');
  grad.addColorStop(0.5, '#D4CFC6');
  grad.addColorStop(0.74, '#E2DDD5');
  grad.addColorStop(1, '#BAB4AA');
  ctx.fillStyle = grad;
  ctx.fillRect(0, 0, width, height);

  const rand = createSeededRandom(314);
  for (let y = 0; y < height; y++) {
    const alpha = 0.03 + rand() * 0.05;
    ctx.fillStyle = rand() > 0.5 ? `rgba(255,255,255,${alpha})` : `rgba(80,74,66,${alpha})`;
    ctx.fillRect(0, y, width, 1);
  }

  const knurlH = 29;
  for (let x = 0; x < width; x++) {
    const ridge = 0.5 + 0.5 * Math.sin((x / width) * Math.PI * 2 * 96);
    const shade = Math.round((ridge - 0.5) * 95);
    ctx.fillStyle =
      shade > 0
        ? `rgba(255, 252, 245, ${Math.min(0.45, shade / 120)})`
        : `rgba(54, 50, 44, ${Math.min(0.52, -shade / 100)})`;
    ctx.fillRect(x, 0, 1, knurlH);
    ctx.fillRect(x, height - knurlH, 1, knurlH);

    for (let y = 0; y < knurlH; y++) {
      heights[y * width + x] = 0.2 + ridge * 0.8;
      heights[(height - 1 - y) * width + x] = 0.2 + ridge * 0.8;
    }
  }

  ctx.fillStyle = '#6D6860';
  ctx.fillRect(0, knurlH, width, 2);
  ctx.fillRect(0, height - knurlH - 2, width, 2);

  const centerY = height / 2;
  ctx.strokeStyle = '#2A2D33';
  const tickCount = 48;
  for (let i = 0; i < tickCount; i++) {
    const x = Math.round((i / tickCount) * width);
    const isMajor = i % 4 === 0;
    const tickH = isMajor ? 16 : 8;
    ctx.lineWidth = isMajor ? 2 : 1;
    ctx.beginPath();
    ctx.moveTo(x, centerY - tickH / 2);
    ctx.lineTo(x, centerY + tickH / 2);
    ctx.stroke();

    const y0 = Math.max(0, Math.round(centerY - tickH / 2));
    const y1 = Math.min(height - 1, Math.round(centerY + tickH / 2));
    for (let y = y0; y <= y1; y++) {
      heights[y * width + x] = 0.2;
    }
  }

  const normalCanvas = heightfieldToNormalCanvas(heights, width, height, 1.35);

  const albedo = new THREE.CanvasTexture(albedoCanvas);
  albedo.colorSpace = THREE.SRGBColorSpace;
  albedo.wrapS = THREE.RepeatWrapping;
  albedo.wrapT = THREE.ClampToEdgeWrapping;
  albedo.anisotropy = maxAnisotropy;

  const normal = new THREE.CanvasTexture(normalCanvas);
  normal.wrapS = THREE.RepeatWrapping;
  normal.wrapT = THREE.ClampToEdgeWrapping;
  normal.anisotropy = maxAnisotropy;

  return { albedo, normal };
}

function createContactShadowTexture(): THREE.CanvasTexture {
  const size = 128;
  const [canvas, ctx] = makeCanvas(size, size);
  const grad = ctx.createRadialGradient(
    size / 2,
    size / 2,
    size * 0.06,
    size / 2,
    size / 2,
    size * 0.48,
  );
  grad.addColorStop(0, 'rgba(34, 24, 14, 0.46)');
  grad.addColorStop(0.5, 'rgba(34, 24, 14, 0.18)');
  grad.addColorStop(1, 'rgba(34, 24, 14, 0.0)');
  ctx.fillStyle = grad;
  ctx.fillRect(0, 0, size, size);

  return new THREE.CanvasTexture(canvas);
}

function createAmberGlowHaloTexture(): THREE.CanvasTexture {
  const size = 128;
  const [canvas, ctx] = makeCanvas(size, size);
  const grad = ctx.createRadialGradient(
    size / 2,
    size / 2,
    size * 0.04,
    size / 2,
    size / 2,
    size * 0.48,
  );
  grad.addColorStop(0, 'rgba(255, 198, 92, 0.65)');
  grad.addColorStop(0.32, 'rgba(255, 152, 42, 0.34)');
  grad.addColorStop(0.68, 'rgba(255, 124, 24, 0.1)');
  grad.addColorStop(1, 'rgba(255, 110, 16, 0.0)');
  ctx.fillStyle = grad;
  ctx.fillRect(0, 0, size, size);

  const tex = new THREE.CanvasTexture(canvas);
  tex.colorSpace = THREE.SRGBColorSpace;
  return tex;
}

export function createProceduralTextures(maxAnisotropy: number): ProceduralTextureSet {
  const dial = createMicrometerDialTextures(maxAnisotropy);
  const contactShadowAlpha = createContactShadowTexture();
  const amberGlowHalo = createAmberGlowHaloTexture();

  return {
    dialAlbedo: dial.albedo,
    dialNormal: dial.normal,
    contactShadowAlpha,
    amberGlowHalo,
    dispose: () => {
      dial.albedo.dispose();
      dial.normal.dispose();
      contactShadowAlpha.dispose();
      amberGlowHalo.dispose();
    },
  };
}
