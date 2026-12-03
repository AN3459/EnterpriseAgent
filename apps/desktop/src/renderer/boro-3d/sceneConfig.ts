/**
 * Stage lighting, camera presets, 8 LED expressions, and live conversation mood mapping
 * for the Boro (波拉桑) 3D mascot inside EnterpriseAgent Desktop.
 */
import type { MessageKey } from '../../shared/i18n/index.js';

export type CameraPresetId = 'hero' | 'front' | 'side' | 'back' | 'closeup';
export type MascotMoodId =
  'smile' | 'happy' | 'love' | 'wink' | 'think' | 'listen' | 'surprised' | 'sleep';
export type StagePresetId = 'grokbot-dark' | 'studio-light' | 'electron-alpha';

export interface Vec3Tuple {
  x: number;
  y: number;
  z: number;
}

export interface CameraPreset {
  id: CameraPresetId;
  labelKey: MessageKey;
  position: Vec3Tuple;
  target: Vec3Tuple;
  fov: number;
}

export interface StageConfig {
  id: StagePresetId;
  labelKey: MessageKey;
  descriptionKey: MessageKey;
  backgroundColor: string | null;
  fogColor: string | null;
  isDark: boolean;
  keyLightColor: number;
  keyLightIntensity: number;
  hemiSkyColor: number;
  hemiGroundColor: number;
  hemiIntensity: number;
  rimLightColor: number;
  rimLightIntensity: number;
  accentRimColor: number;
  accentRimIntensity: number;
  exposure: number;
}

export interface MoodOption {
  id: MascotMoodId;
  labelKey: MessageKey;
  shortLabelKey: MessageKey;
  descriptionKey: MessageKey;
}

export interface ExplodedOffsets {
  capY: number;
  leftEarX: number;
  rightEarX: number;
  visorZ: number;
}

export const CAMERA_PRESETS: ReadonlyArray<CameraPreset> = [
  {
    id: 'hero',
    labelKey: 'boro3d.camera.hero',
    position: { x: 0.72, y: 0.2, z: 3.42 },
    target: { x: 0, y: 0.04, z: 0 },
    fov: 31,
  },
  {
    id: 'front',
    labelKey: 'boro3d.camera.front',
    position: { x: 0, y: 0.12, z: 3.5 },
    target: { x: 0, y: 0.04, z: 0 },
    fov: 31,
  },
  {
    id: 'side',
    labelKey: 'boro3d.camera.side',
    position: { x: 3.6, y: 0.14, z: 0.35 },
    target: { x: 0, y: 0.04, z: 0 },
    fov: 31,
  },
  {
    id: 'back',
    labelKey: 'boro3d.camera.back',
    position: { x: -0.95, y: 0.22, z: -3.65 },
    target: { x: 0, y: 0.04, z: 0 },
    fov: 31,
  },
  {
    id: 'closeup',
    labelKey: 'boro3d.camera.closeup',
    position: { x: 0.25, y: 0.08, z: 2.55 },
    target: { x: 0, y: 0.02, z: 0.1 },
    fov: 30,
  },
];

export const STAGE_PRESETS: ReadonlyArray<StageConfig> = [
  {
    id: 'grokbot-dark',
    labelKey: 'boro3d.stage.dark.label',
    descriptionKey: 'boro3d.stage.dark.description',
    backgroundColor: null,
    fogColor: null,
    isDark: true,
    keyLightColor: 0xfff0dc,
    keyLightIntensity: 1.82,
    hemiSkyColor: 0x7b9be0,
    hemiGroundColor: 0x2a2433,
    hemiIntensity: 0.6,
    rimLightColor: 0x8fb5ff,
    rimLightIntensity: 0.98,
    accentRimColor: 0xffa64d,
    accentRimIntensity: 1.12,
    exposure: 1.02,
  },
  {
    id: 'studio-light',
    labelKey: 'boro3d.stage.light.label',
    descriptionKey: 'boro3d.stage.light.description',
    backgroundColor: null,
    fogColor: null,
    isDark: false,
    keyLightColor: 0xfff6ea,
    keyLightIntensity: 1.85,
    hemiSkyColor: 0xe6eeff,
    hemiGroundColor: 0xc8c0b4,
    hemiIntensity: 0.8,
    rimLightColor: 0xa4c2ff,
    rimLightIntensity: 0.78,
    accentRimColor: 0xffd2a0,
    accentRimIntensity: 0.36,
    exposure: 0.98,
  },
  {
    id: 'electron-alpha',
    labelKey: 'boro3d.stage.alpha.label',
    descriptionKey: 'boro3d.stage.alpha.description',
    backgroundColor: null,
    fogColor: null,
    isDark: false,
    keyLightColor: 0xfff3e2,
    keyLightIntensity: 1.8,
    hemiSkyColor: 0xe4edff,
    hemiGroundColor: 0xbdb3a4,
    hemiIntensity: 0.74,
    rimLightColor: 0x9fc0ff,
    rimLightIntensity: 0.82,
    accentRimColor: 0xffbb74,
    accentRimIntensity: 0.45,
    exposure: 0.99,
  },
];

export const MOOD_OPTIONS: ReadonlyArray<MoodOption> = [
  {
    id: 'smile',
    labelKey: 'boro3d.mood.smile.label',
    shortLabelKey: 'boro3d.mood.smile.short',
    descriptionKey: 'boro3d.mood.smile.description',
  },
  {
    id: 'happy',
    labelKey: 'boro3d.mood.happy.label',
    shortLabelKey: 'boro3d.mood.happy.short',
    descriptionKey: 'boro3d.mood.happy.description',
  },
  {
    id: 'love',
    labelKey: 'boro3d.mood.love.label',
    shortLabelKey: 'boro3d.mood.love.short',
    descriptionKey: 'boro3d.mood.love.description',
  },
  {
    id: 'wink',
    labelKey: 'boro3d.mood.wink.label',
    shortLabelKey: 'boro3d.mood.wink.short',
    descriptionKey: 'boro3d.mood.wink.description',
  },
  {
    id: 'think',
    labelKey: 'boro3d.mood.think.label',
    shortLabelKey: 'boro3d.mood.think.short',
    descriptionKey: 'boro3d.mood.think.description',
  },
  {
    id: 'listen',
    labelKey: 'boro3d.mood.listen.label',
    shortLabelKey: 'boro3d.mood.listen.short',
    descriptionKey: 'boro3d.mood.listen.description',
  },
  {
    id: 'surprised',
    labelKey: 'boro3d.mood.surprised.label',
    shortLabelKey: 'boro3d.mood.surprised.short',
    descriptionKey: 'boro3d.mood.surprised.description',
  },
  {
    id: 'sleep',
    labelKey: 'boro3d.mood.sleep.label',
    shortLabelKey: 'boro3d.mood.sleep.short',
    descriptionKey: 'boro3d.mood.sleep.description',
  },
];

export function clampUnit(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.min(1, Math.max(0, value));
}

export function getCameraPreset(id: CameraPresetId): CameraPreset {
  return CAMERA_PRESETS.find((preset) => preset.id === id) ?? CAMERA_PRESETS[0];
}

export function getStagePreset(id: StagePresetId): StageConfig {
  return STAGE_PRESETS.find((stage) => stage.id === id) ?? STAGE_PRESETS[0];
}

export function computeExplodedOffsets(rawFactor: number): ExplodedOffsets {
  const t = clampUnit(rawFactor);
  return {
    capY: Number((t * 0.44).toFixed(4)),
    leftEarX: Number((-t * 0.36).toFixed(4)),
    rightEarX: Number((t * 0.36).toFixed(4)),
    visorZ: Number((t * 0.32).toFixed(4)),
  };
}

/**
 * Derives Boro's live 3D facial expression automatically from conversation state.
 */
export function resolveBoroMoodFromActivity(input: {
  turnActive: boolean;
  hasStreamingText: boolean;
  justCompleted?: boolean;
  overrideMood?: MascotMoodId | null;
}): MascotMoodId {
  if (input.turnActive) {
    return input.hasStreamingText ? 'listen' : 'think';
  }
  if (input.justCompleted) {
    return 'happy';
  }
  if (input.overrideMood) {
    return input.overrideMood;
  }
  return 'smile';
}
