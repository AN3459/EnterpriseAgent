/**
 * Live interactive Three.js floating-head component for Brother Boro (`波拉桑`).
 * Supports window-wide eye/head cursor tracking, click-to-pat bounce delight, automatic mood
 * expression transitions, and graceful fallback in headless or WebGL-restricted environments.
 */
import React, { useEffect, useRef, useState } from 'react';
import * as THREE from 'three';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
import { RoomEnvironment } from 'three/addons/environments/RoomEnvironment.js';
import { useI18n } from '../i18n/index.js';
import { BoroFallbackSvg } from './boroAvatarSprites.js';
import { buildBoroModel, type BoroModelController } from './buildBoroModel.js';
import { createProceduralTextures } from './proceduralTextures.js';
import { getCameraPreset, getStagePreset, type MascotMoodId } from './sceneConfig.js';

export interface BoroCompanion3DProps {
  size?: number;
  mood?: MascotMoodId;
  theme?: 'dark' | 'light';
  interactiveOrbit?: boolean;
  livingMotion?: boolean;
  className?: string;
  onPat?: () => void;
}

function detectSoftwareWebGL(): boolean {
  try {
    const probeCanvas = document.createElement('canvas');
    const gl = probeCanvas.getContext('webgl2') || probeCanvas.getContext('webgl');
    if (!gl) return true;
    const ext = gl.getExtension('WEBGL_debug_renderer_info');
    const param = ext ? ext.UNMASKED_RENDERER_WEBGL : gl.RENDERER;
    const gpu = String(gl.getParameter(param) ?? '');
    gl.getExtension('WEBGL_lose_context')?.loseContext();
    return /SwiftShader|llvmpipe|softpipe|Software|Basic Render/i.test(gpu);
  } catch {
    return true;
  }
}

export const BoroCompanion3D: React.FC<BoroCompanion3DProps> = ({
  size = 180,
  mood = 'smile',
  theme = 'dark',
  interactiveOrbit = false,
  livingMotion = true,
  className,
  onPat,
}) => {
  const { t } = useI18n();
  const mountRef = useRef<HTMLDivElement | null>(null);
  const [webglUnavailable, setWebglUnavailable] = useState(false);

  const stateRef = useRef({
    mood,
    theme,
    livingMotion,
    onPat,
  });
  stateRef.current = { mood, theme, livingMotion, onPat };

  const engineRef = useRef<{
    renderer: THREE.WebGLRenderer;
    scene: THREE.Scene;
    camera: THREE.PerspectiveCamera;
    model: BoroModelController;
    applyTheme: (nextTheme: 'dark' | 'light') => void;
    requestRender: () => void;
  } | null>(null);

  useEffect(() => {
    const container = mountRef.current;
    if (!container) return;

    const isSoftwareGl = detectSoftwareWebGL();
    let renderer: THREE.WebGLRenderer;
    try {
      renderer = new THREE.WebGLRenderer({
        antialias: !isSoftwareGl,
        alpha: true,
        powerPreference: 'high-performance',
      });
    } catch {
      setWebglUnavailable(true);
      return;
    }

    renderer.outputColorSpace = THREE.SRGBColorSpace;
    renderer.toneMapping = THREE.ACESFilmicToneMapping;
    renderer.setPixelRatio(isSoftwareGl ? 1 : Math.min(window.devicePixelRatio || 1, 2));
    renderer.setSize(size, size);
    renderer.setClearColor(0x000000, 0);
    renderer.domElement.style.display = 'block';
    renderer.domElement.style.width = '100%';
    renderer.domElement.style.height = '100%';
    container.innerHTML = '';
    container.appendChild(renderer.domElement);

    const scene = new THREE.Scene();
    const pmremGenerator = new THREE.PMREMGenerator(renderer);
    const roomEnv = new RoomEnvironment();
    const envRT = pmremGenerator.fromScene(roomEnv, 0.04);
    scene.environment = envRT.texture;
    roomEnv.dispose();
    pmremGenerator.dispose();

    const preset = getCameraPreset('hero');
    const camera = new THREE.PerspectiveCamera(preset.fov, 1, 0.1, 30);
    camera.position.set(preset.position.x, preset.position.y, preset.position.z);

    let controls: OrbitControls | null = null;
    if (interactiveOrbit) {
      controls = new OrbitControls(camera, renderer.domElement);
      controls.target.set(preset.target.x, preset.target.y, preset.target.z);
      controls.enableDamping = !isSoftwareGl;
      controls.dampingFactor = 0.08;
      controls.enablePan = false;
      controls.enableZoom = false;
      controls.minPolarAngle = 0.45;
      controls.maxPolarAngle = Math.PI * 0.68;
      controls.update();
    } else {
      camera.lookAt(preset.target.x, preset.target.y, preset.target.z);
    }

    const hemiLight = new THREE.HemisphereLight(0x7b9be0, 0x2a2433, 0.58);
    hemiLight.position.set(0, 6, 0);
    const keyLight = new THREE.DirectionalLight(0xfff0dc, 1.82);
    keyLight.position.set(-2.6, 3.8, 3.6);
    const fillLight = new THREE.DirectionalLight(0xcddfff, 0.48);
    fillLight.position.set(-3.2, 1.2, 2.2);
    const rimLight = new THREE.DirectionalLight(0x8fb5ff, 0.96);
    rimLight.position.set(-1.5, 3.2, -3.2);
    const accentRimLight = new THREE.DirectionalLight(0xffa64d, 1.12);
    accentRimLight.position.set(3.0, 0.85, -1.35);
    scene.add(hemiLight, keyLight, fillLight, rimLight, accentRimLight);

    const maxAnisotropy = Math.min(renderer.capabilities.getMaxAnisotropy(), 4);
    const textures = createProceduralTextures(maxAnisotropy);
    const model = buildBoroModel(textures);
    scene.add(model.root);

    const shadowDiscGeo = new THREE.CircleGeometry(0.64, 36);
    shadowDiscGeo.rotateX(-Math.PI * 0.5);
    const shadowDiscMat = new THREE.MeshBasicMaterial({
      map: textures.contactShadowAlpha,
      transparent: true,
      depthWrite: false,
      opacity: 0.48,
    });
    const shadowDisc = new THREE.Mesh(shadowDiscGeo, shadowDiscMat);
    shadowDisc.position.y = -0.68;
    scene.add(shadowDisc);

    const applyTheme = (nextTheme: 'dark' | 'light') => {
      const cfg = getStagePreset(nextTheme === 'dark' ? 'grokbot-dark' : 'studio-light');
      shadowDiscMat.opacity = cfg.isDark ? 0.58 : 0.36;
      scene.environmentIntensity = cfg.isDark ? 0.46 : 0.54;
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
    };

    applyTheme(stateRef.current.theme);
    model.setExpression(stateRef.current.mood);

    let frameId = 0;
    let renderBusy = false;
    let renderDirty = false;
    let animElapsed = 0.65;
    let lastTimestamp = performance.now();
    let downX = 0;
    let downY = 0;

    const stepAndRender = (now: number) => {
      const dt = Math.min((now - lastTimestamp) / 1000, 0.08);
      lastTimestamp = now;
      const { mood: curMood, livingMotion: curLiving } = stateRef.current;

      if (curLiving) {
        animElapsed += isSoftwareGl ? 0.032 : dt;
      }
      const animRes = model.updateAnimation(animElapsed, dt, curMood, curLiving);
      const shadowScale = 1 - animRes.floatHeight * 1.65;
      shadowDisc.scale.setScalar(THREE.MathUtils.clamp(shadowScale, 0.85, 1.15));

      controls?.update();
      renderer.render(scene, camera);
      return !isSoftwareGl && (curLiving || animRes.isPatting);
    };

    const requestRender = () => {
      if (renderBusy) {
        renderDirty = true;
        return;
      }
      renderBusy = true;
      frameId = window.requestAnimationFrame((now) => {
        renderDirty = false;
        const keepGoing = stepAndRender(now);
        renderBusy = false;
        if (renderDirty || keepGoing) {
          requestRender();
        }
      });
    };

    const onWindowPointerMove = (e: PointerEvent) => {
      const rect = container.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) return;
      const cx = rect.left + rect.width * 0.5;
      const cy = rect.top + rect.height * 0.5;
      const normX = THREE.MathUtils.clamp((e.clientX - cx) / 280, -1, 1);
      const normY = THREE.MathUtils.clamp(-(e.clientY - cy) / 240, -1, 1);
      model.setPointerTarget(normX, normY, true);
      if (isSoftwareGl) {
        requestRender();
      }
    };

    const onPointerDown = (e: PointerEvent) => {
      downX = e.clientX;
      downY = e.clientY;
    };

    const onPointerUp = (e: PointerEvent) => {
      if (Math.hypot(e.clientX - downX, e.clientY - downY) < 6) {
        model.triggerPatReaction();
        stateRef.current.onPat?.();
        requestRender();
      }
    };

    const onContextLost = (e: Event) => {
      e.preventDefault();
      setWebglUnavailable(true);
    };

    window.addEventListener('pointermove', onWindowPointerMove, { passive: true });
    renderer.domElement.addEventListener('pointerdown', onPointerDown);
    renderer.domElement.addEventListener('pointerup', onPointerUp);
    renderer.domElement.addEventListener('webglcontextlost', onContextLost);

    engineRef.current = {
      renderer,
      scene,
      camera,
      model,
      applyTheme,
      requestRender,
    };

    requestRender();

    return () => {
      window.cancelAnimationFrame(frameId);
      window.removeEventListener('pointermove', onWindowPointerMove);
      renderer.domElement.removeEventListener('pointerdown', onPointerDown);
      renderer.domElement.removeEventListener('pointerup', onPointerUp);
      renderer.domElement.removeEventListener('webglcontextlost', onContextLost);
      controls?.dispose();
      model.dispose();
      textures.dispose();
      shadowDiscGeo.dispose();
      shadowDiscMat.dispose();
      envRT.dispose();
      renderer.dispose();
      engineRef.current = null;
    };
  }, [size, interactiveOrbit]);

  useEffect(() => {
    const engine = engineRef.current;
    if (!engine) return;
    engine.model.setExpression(mood);
    engine.requestRender();
  }, [mood]);

  useEffect(() => {
    const engine = engineRef.current;
    if (!engine) return;
    engine.applyTheme(theme);
    engine.requestRender();
  }, [theme]);

  if (webglUnavailable) {
    return (
      <div
        className={className}
        style={{
          width: size,
          height: size,
          display: 'grid',
          placeItems: 'center',
        }}
      >
        <BoroFallbackSvg size={Math.round(size * 0.86)} mood={mood} />
      </div>
    );
  }

  return (
    <div
      ref={mountRef}
      className={className}
      role="img"
      aria-label={t('chat.boroCompanionAria')}
      data-boro-mood={mood}
      title={t('chat.patTitle')}
      style={{
        width: size,
        height: size,
        position: 'relative',
        cursor: interactiveOrbit ? 'grab' : 'pointer',
        flexShrink: 0,
      }}
    />
  );
};
