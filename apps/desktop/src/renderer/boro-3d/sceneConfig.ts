/**
 * Stage lighting, camera presets, 8 LED expressions, and live conversation mood mapping
 * for the Boro (波拉桑) 3D mascot inside EnterpriseAgent Desktop.
 */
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
  label: string;
  position: Vec3Tuple;
  target: Vec3Tuple;
  fov: number;
}

export interface StageConfig {
  id: StagePresetId;
  label: string;
  description: string;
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
  label: string;
  shortLabel: string;
  description: string;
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
    label: '3/4 悬浮',
    position: { x: 0.72, y: 0.2, z: 3.42 },
    target: { x: 0, y: 0.04, z: 0 },
    fov: 31,
  },
  {
    id: 'front',
    label: '正面凝视',
    position: { x: 0, y: 0.12, z: 3.5 },
    target: { x: 0, y: 0.04, z: 0 },
    fov: 31,
  },
  {
    id: 'side',
    label: '侧面耳轮',
    position: { x: 3.6, y: 0.14, z: 0.35 },
    target: { x: 0, y: 0.04, z: 0 },
    fov: 31,
  },
  {
    id: 'back',
    label: '背面轮廓',
    position: { x: -0.95, y: 0.22, z: -3.65 },
    target: { x: 0, y: 0.04, z: 0 },
    fov: 31,
  },
  {
    id: 'closeup',
    label: '面罩特写',
    position: { x: 0.25, y: 0.08, z: 2.55 },
    target: { x: 0, y: 0.02, z: 0.1 },
    fov: 30,
  },
];

export const STAGE_PRESETS: ReadonlyArray<StageConfig> = [
  {
    id: 'grokbot-dark',
    label: '暗夜桌面',
    description: 'Sand Dark 曜石舞台，搭配暖琥珀轮廓光与 2800K 面罩辉光',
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
    label: '极简棚拍',
    description: 'Sand Light 柔光摄影棚，突出瓷白微哑与皇家钴蓝帽冠曲线',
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
    label: 'Electron 透明悬浮',
    description: '透明背景融合桌面聊天框，鼠标移动可触发视线追踪',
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
    label: '微笑待机',
    shortLabel: '微笑',
    description: '2800K 暖琥珀椭圆眼与柔和微笑，自然眨眼与视线跟随',
  },
  {
    id: 'happy',
    label: '开心大笑',
    shortLabel: '开心',
    description: '弯月笑眼 ^ ^ 搭配发光笑颜与轻盈悬浮弹跳',
  },
  {
    id: 'love',
    label: '爱心喜欢',
    shortLabel: '喜欢',
    description: '双眸化作律动跳动的暖金爱心',
  },
  {
    id: 'wink',
    label: '俏皮眨眼',
    shortLabel: '眨眼',
    description: '单眼轻眨并微偏头致意',
  },
  {
    id: 'think',
    label: '思考加载',
    shortLabel: '思考',
    description: '目光微抬并呈现三点波浪光效，双侧精密耳轮缓缓转动',
  },
  {
    id: 'listen',
    label: '声波回复',
    shortLabel: '声波',
    description: '面罩切换为 7 段对称暖琥珀声波均衡器',
  },
  {
    id: 'surprised',
    label: '惊喜惊叹',
    shortLabel: '惊喜',
    description: '环形发亮惊叹圆眼与 O 型小嘴',
  },
  {
    id: 'sleep',
    label: '晚安休眠',
    shortLabel: '休眠',
    description: '双眸轻阖进入低功耗深呼吸漂浮模式',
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
