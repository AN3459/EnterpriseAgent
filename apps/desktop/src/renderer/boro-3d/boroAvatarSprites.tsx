/**
 * Offscreen 3D sprite baker + lightweight vector fallback for compact Boro avatars (`22px–56px`).
 * Renders transparent 2x Retina PNG sprites from the real procedural Three.js Boro model for key
 * conversation moods (`smile`, `think`, `listen`, `happy`) and immediately releases its temporary
 * WebGL context so the renderer stays within Chromium's active WebGL context limits.
 */
import React from 'react';
import * as THREE from 'three';
import { RoomEnvironment } from 'three/addons/environments/RoomEnvironment.js';
import { buildBoroModel } from './buildBoroModel.js';
import { createProceduralTextures } from './proceduralTextures.js';
import { getCameraPreset, getStagePreset, type MascotMoodId } from './sceneConfig.js';

const SPRITE_MOODS: readonly MascotMoodId[] = ['smile', 'think', 'listen', 'happy'];
const spriteCache = new Map<string, string>();
const listeners = new Set<() => void>();
let bakePromise: Promise<void> | null = null;
let bakeAttempted = false;

function spriteKey(mood: MascotMoodId, theme: 'dark' | 'light'): string {
  return `${theme}:${mood}`;
}

export function subscribeBoroSprites(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function notifyListeners(): void {
  for (const cb of listeners) {
    cb();
  }
}

function ensureBakeStarted(): void {
  if (bakeAttempted || typeof document === 'undefined') return;
  bakeAttempted = true;

  bakePromise = new Promise<void>((resolve) => {
    window.setTimeout(() => {
      let renderer: THREE.WebGLRenderer | null = null;
      try {
        const size = 128;
        const canvas = document.createElement('canvas');
        canvas.width = size;
        canvas.height = size;
        renderer = new THREE.WebGLRenderer({
          canvas,
          antialias: true,
          alpha: true,
          preserveDrawingBuffer: true,
          powerPreference: 'default',
        });
        renderer.outputColorSpace = THREE.SRGBColorSpace;
        renderer.toneMapping = THREE.ACESFilmicToneMapping;
        renderer.setClearColor(0x000000, 0);
        renderer.setSize(size, size, false);

        const scene = new THREE.Scene();
        const pmrem = new THREE.PMREMGenerator(renderer);
        const roomEnv = new RoomEnvironment();
        const envRT = pmrem.fromScene(roomEnv, 0.04);
        scene.environment = envRT.texture;
        scene.environmentIntensity = 0.5;
        roomEnv.dispose();
        pmrem.dispose();

        const preset = getCameraPreset('hero');
        const camera = new THREE.PerspectiveCamera(preset.fov, 1, 0.1, 20);
        camera.position.set(preset.position.x * 0.85, preset.position.y, preset.position.z * 0.84);
        camera.lookAt(preset.target.x, preset.target.y + 0.04, preset.target.z);

        const hemiLight = new THREE.HemisphereLight(0x7b9be0, 0x2a2433, 0.72);
        const keyLight = new THREE.DirectionalLight(0xfff0dc, 1.95);
        keyLight.position.set(-2.5, 3.8, 3.6);
        const fillLight = new THREE.DirectionalLight(0xcddfff, 0.65);
        fillLight.position.set(-3.2, 1.2, 2.2);
        const rimLight = new THREE.DirectionalLight(0x8fb5ff, 1.0);
        rimLight.position.set(-1.5, 3.2, -3.2);
        const accentRimLight = new THREE.DirectionalLight(0xffa64d, 1.15);
        accentRimLight.position.set(3.0, 0.85, -1.35);
        scene.add(hemiLight, keyLight, fillLight, rimLight, accentRimLight);

        const textures = createProceduralTextures(1);
        const model = buildBoroModel(textures);
        scene.add(model.root);

        const themes: readonly ('dark' | 'light')[] = ['dark', 'light'];
        for (const theme of themes) {
          const cfg = getStagePreset(theme === 'dark' ? 'grokbot-dark' : 'studio-light');
          keyLight.color.setHex(cfg.keyLightColor);
          keyLight.intensity = cfg.keyLightIntensity;
          hemiLight.color.setHex(cfg.hemiSkyColor);
          hemiLight.groundColor.setHex(cfg.hemiGroundColor);
          hemiLight.intensity = cfg.hemiIntensity;
          rimLight.color.setHex(cfg.rimLightColor);
          rimLight.intensity = cfg.rimLightIntensity;
          accentRimLight.color.setHex(cfg.accentRimColor);
          accentRimLight.intensity = cfg.accentRimIntensity;
          renderer.toneMappingExposure = cfg.exposure;

          for (const mood of SPRITE_MOODS) {
            model.updateAnimation(0.65, 0.016, mood, false);
            renderer.render(scene, camera);
            const url = canvas.toDataURL('image/png');
            if (url.startsWith('data:image/png')) {
              spriteCache.set(spriteKey(mood, theme), url);
            }
          }
        }

        model.dispose();
        textures.dispose();
        envRT.dispose();
        renderer.dispose();
        renderer = null;
        notifyListeners();
      } catch {
        try {
          renderer?.dispose();
        } catch {
          // Ignore cleanup failure in headless/no-WebGL environments
        }
      }
      resolve();
    }, 80);
  });
  void bakePromise;
}

export function getBoroAvatarSprite(mood: MascotMoodId, theme: 'dark' | 'light'): string | null {
  ensureBakeStarted();
  const normalizedMood: MascotMoodId = SPRITE_MOODS.includes(mood) ? mood : 'smile';
  return spriteCache.get(spriteKey(normalizedMood, theme)) ?? null;
}

/**
 * Crisp SVG vector portrait of Brother Boro used as immediate placeholder before the offscreen
 * 3D sprite finishes baking or when hardware WebGL is unavailable.
 */
export const BoroFallbackSvg: React.FC<{
  size: number;
  mood: MascotMoodId;
}> = ({ size, mood }) => {
  const isHappy = mood === 'happy';
  const isThink = mood === 'think';
  const isListen = mood === 'listen';
  const isSleep = mood === 'sleep';

  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 96 96"
      aria-hidden="true"
      style={{ display: 'block', flexShrink: 0 }}
    >
      {/* Left silver micrometer ear-dial */}
      <rect
        x="8"
        y="42"
        width="11"
        height="22"
        rx="4.5"
        fill="#d4cfc6"
        stroke="#8f8a82"
        strokeWidth="1.2"
      />
      {/* Right silver micrometer ear-dial */}
      <rect
        x="77"
        y="42"
        width="11"
        height="22"
        rx="4.5"
        fill="#d4cfc6"
        stroke="#8f8a82"
        strokeWidth="1.2"
      />
      {/* Porcelain rounded head shell */}
      <ellipse cx="48" cy="54" rx="34" ry="27" fill="#f4efe7" />
      {/* Brother lowercase 'b' royal cobalt helmet cap + stem */}
      <rect x="20" y="9" width="12" height="32" rx="6" fill="#163ba0" />
      <path
        d="M16 44C16 25 29 19 48 19C67 19 80 25 80 44C69 40.5 58 39.5 48 39.5C38 39.5 27 40.5 16 44Z"
        fill="#163ba0"
      />
      {/* Deep cobalt curved superellipse optical visor */}
      <rect x="22" y="40" width="52" height="32" rx="14.5" fill="#0c1b4d" />
      {/* Warm 2800K honey-amber LED facial expression */}
      {isListen ? (
        <g fill="#ffb257">
          <rect x="30" y="53" width="3.6" height="6" rx="1.8" />
          <rect x="36" y="49" width="3.6" height="14" rx="1.8" />
          <rect x="42" y="45" width="3.6" height="22" rx="1.8" />
          <rect x="48" y="47" width="3.6" height="18" rx="1.8" />
          <rect x="54" y="50" width="3.6" height="12" rx="1.8" />
          <rect x="60" y="53" width="3.6" height="6" rx="1.8" />
        </g>
      ) : isThink ? (
        <g>
          <rect x="32.5" y="46.5" width="6.5" height="9.5" rx="3.25" fill="#ffb257" />
          <rect x="57" y="46.5" width="6.5" height="9.5" rx="3.25" fill="#ffb257" />
          <circle cx="40" cy="63" r="2.2" fill="#ffb257" />
          <circle cx="48" cy="61.8" r="2.4" fill="#ffb257" />
          <circle cx="56" cy="63" r="2.2" fill="#ffb257" />
        </g>
      ) : isHappy ? (
        <g>
          <path
            d="M31.5 53.5Q36 47.5 40.5 53.5"
            fill="none"
            stroke="#ffb257"
            strokeWidth="3.2"
            strokeLinecap="round"
          />
          <path
            d="M55.5 53.5Q60 47.5 64.5 53.5"
            fill="none"
            stroke="#ffb257"
            strokeWidth="3.2"
            strokeLinecap="round"
          />
          <path d="M40 59H56C55 65 41 65 40 59Z" fill="#ffb257" />
        </g>
      ) : isSleep ? (
        <g>
          <path
            d="M31.5 52.5Q36 56.5 40.5 52.5"
            fill="none"
            stroke="#ffb257"
            strokeWidth="2.8"
            strokeLinecap="round"
          />
          <path
            d="M55.5 52.5Q60 56.5 64.5 52.5"
            fill="none"
            stroke="#ffb257"
            strokeWidth="2.8"
            strokeLinecap="round"
          />
          <circle cx="48" cy="62" r="2" fill="#ffb257" />
        </g>
      ) : (
        <g>
          <rect x="32.5" y="47.5" width="6.8" height="10.5" rx="3.4" fill="#ffb257" />
          <rect x="56.7" y="47.5" width="6.8" height="10.5" rx="3.4" fill="#ffb257" />
          <path
            d="M42.2 61.2Q48 65.8 53.8 61.2"
            fill="none"
            stroke="#ffb257"
            strokeWidth="2.7"
            strokeLinecap="round"
          />
        </g>
      )}
    </svg>
  );
};
