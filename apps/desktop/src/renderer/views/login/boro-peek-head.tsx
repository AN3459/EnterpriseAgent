/**
 * Side-peeking interactive Three.js Boro floating-head component migrated from
 * `Brother-拟人吉祥物设计案-·-Boro-波拉桑/src/components/BoroPeekHead.tsx`.
 */
import React, { useEffect, useRef, useState } from 'react';
import * as THREE from 'three';
import { RoomEnvironment } from 'three/addons/environments/RoomEnvironment.js';
import { BoroFallbackSvg } from '../../boro-3d/boroAvatarSprites.js';
import { buildBoroModel, type BoroModelController } from '../../boro-3d/buildBoroModel.js';
import { createProceduralTextures } from '../../boro-3d/proceduralTextures.js';
import type { MascotMoodId } from '../../boro-3d/sceneConfig.js';
import { useI18n } from '../../i18n/index.js';

export interface BoroPeekHeadProps {
  mood: MascotMoodId;
  gazeX: number;
  gazeY: number;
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

export const BoroPeekHead: React.FC<BoroPeekHeadProps> = ({ mood, gazeX, gazeY, onPat }) => {
  const { t } = useI18n();
  const mountRef = useRef<HTMLDivElement | null>(null);
  const [webglUnavailable, setWebglUnavailable] = useState(false);

  const propsRef = useRef({ mood, gazeX, gazeY, onPat });
  propsRef.current = { mood, gazeX, gazeY, onPat };

  const engineRef = useRef<{
    model: BoroModelController;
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

    const size = 220;
    renderer.outputColorSpace = THREE.SRGBColorSpace;
    renderer.toneMapping = THREE.ACESFilmicToneMapping;
    renderer.toneMappingExposure = 1.0;
    renderer.setPixelRatio(isSoftwareGl ? 1 : Math.min(window.devicePixelRatio || 1, 2));
    renderer.setClearColor(0x000000, 0);
    renderer.setSize(size, size);
    renderer.domElement.style.display = 'block';
    renderer.domElement.style.width = '100%';
    renderer.domElement.style.height = '100%';
    renderer.domElement.style.filter = 'drop-shadow(0 14px 22px rgba(17, 24, 39, 0.18))';

    container.innerHTML = '';
    container.appendChild(renderer.domElement);

    const scene = new THREE.Scene();

    const pmremGenerator = new THREE.PMREMGenerator(renderer);
    const roomEnv = new RoomEnvironment();
    const envRT = pmremGenerator.fromScene(roomEnv, 0.04);
    scene.environment = envRT.texture;
    scene.environmentIntensity = 0.52;
    roomEnv.dispose();
    pmremGenerator.dispose();

    const camera = new THREE.PerspectiveCamera(32, 1, 0.1, 20);
    camera.position.set(0.22, 0.06, 2.75);
    camera.lookAt(0, 0.08, 0);

    // Cool-stone daylight studio rig matching the #ECEEF2 architectural dot-grid canvas
    const hemiLight = new THREE.HemisphereLight(0xf0f5ff, 0xc9c4bc, 0.85);
    hemiLight.position.set(0, 6, 0);
    scene.add(hemiLight);

    const keyLight = new THREE.DirectionalLight(0xfff8ee, 1.85);
    keyLight.position.set(-2.2, 3.6, 3.8);
    scene.add(keyLight);

    const fillLight = new THREE.DirectionalLight(0xdce8ff, 0.55);
    fillLight.position.set(3.0, 1.4, 2.4);
    scene.add(fillLight);

    const rimLight = new THREE.DirectionalLight(0xb2ccff, 0.65);
    rimLight.position.set(1.2, 2.6, -3.0);
    scene.add(rimLight);

    const maxAnisotropy = Math.min(renderer.capabilities.getMaxAnisotropy(), 8);
    const textures = createProceduralTextures(maxAnisotropy);
    const model = buildBoroModel(textures);
    model.setExpression(propsRef.current.mood);
    model.setPointerTarget(propsRef.current.gazeX, propsRef.current.gazeY, true);
    scene.add(model.root);

    if (!isSoftwareGl) {
      renderer.compile(scene, camera);
    }

    let frameId = 0;
    let renderBusy = false;
    let renderDirty = false;
    let lastTimestamp = performance.now();
    let elapsedSec = 0.4;

    const afterDraw = (cb: () => void) => {
      const gl = renderer.getContext() as WebGL2RenderingContext;
      if (typeof gl.fenceSync === 'function') {
        const sync = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0);
        gl.flush();
        const poll = () => {
          const state = sync && gl.getSyncParameter(sync, gl.SYNC_STATUS);
          if (state === gl.UNSIGNALED) {
            frameId = window.setTimeout(poll, 5);
          } else {
            if (sync) gl.deleteSync(sync);
            frameId = window.setTimeout(cb, 80);
          }
        };
        frameId = window.setTimeout(poll, 5);
      } else {
        frameId = window.setTimeout(cb, 80);
      }
    };

    const stepAndRender = (now: number) => {
      const dt = Math.min((now - lastTimestamp) / 1000, 0.08);
      lastTimestamp = now;
      elapsedSec += isSoftwareGl ? 0.025 : dt;

      const { mood: curMood, gazeX: curGazeX, gazeY: curGazeY } = propsRef.current;
      model.setPointerTarget(curGazeX, curGazeY, true);
      model.updateAnimation(elapsedSec, isSoftwareGl ? 0.6 : dt, curMood, !isSoftwareGl);
      renderer.render(scene, camera);

      return !isSoftwareGl;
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
        const done = () => {
          renderBusy = false;
          if (renderDirty || keepGoing) {
            requestRender();
          }
        };
        if (isSoftwareGl) {
          afterDraw(done);
        } else {
          done();
        }
      });
    };

    engineRef.current = { model, requestRender };
    requestRender();

    return () => {
      window.cancelAnimationFrame(frameId);
      window.clearTimeout(frameId);
      model.dispose();
      textures.dispose();
      envRT.dispose();
      renderer.dispose();
      engineRef.current = null;
    };
  }, []);

  useEffect(() => {
    const engine = engineRef.current;
    if (!engine) return;
    engine.model.setExpression(mood);
    engine.model.setPointerTarget(gazeX, gazeY, true);
    engine.requestRender();
  }, [mood, gazeX, gazeY]);

  const handleClick = () => {
    engineRef.current?.model.triggerPatReaction();
    engineRef.current?.requestRender();
    propsRef.current.onPat?.();
  };

  if (webglUnavailable) {
    return (
      <button
        type="button"
        onClick={handleClick}
        aria-label={t('login.peekAria')}
        className="boro-peek-fallback-btn"
      >
        <BoroFallbackSvg size={172} mood={mood} />
      </button>
    );
  }

  return (
    <button
      type="button"
      onClick={handleClick}
      aria-label={t('login.peekFallbackAria')}
      data-testid="boro-peek-head"
      data-mood={mood}
      className="boro-peek-btn"
    >
      <div ref={mountRef} className="boro-peek-canvas-host" />
    </button>
  );
};
