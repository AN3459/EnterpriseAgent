/**
 * Procedural Three.js model builder for Brother Boro (`波拉桑`) floating-head companion.
 * Combines sculpted lowercase 'b' cobalt helmet cap, curved optical visor, 8 warm-amber LED
 * expressions, knurled micrometer ear-dials, pointer gaze tracking, and pat-head reaction.
 */
import * as THREE from 'three';
import {
  evalVisorSurfacePoint,
  findBCapBrowPhi,
  traceBCapSurfacePoint,
} from './boroGeometryMath.js';
import type { ProceduralTextureSet } from './proceduralTextures.js';
import { computeExplodedOffsets, type MascotMoodId } from './sceneConfig.js';

export interface BoroGeometryStats {
  meshCount: number;
  triangleCount: number;
  materialCount: number;
  dimensionsMm: { width: number; height: number; depth: number };
}

export interface BoroModelController {
  root: THREE.Group;
  setExpression: (mood: MascotMoodId) => void;
  setPointerTarget: (nx: number, ny: number, enabled: boolean) => void;
  triggerPatReaction: () => void;
  applyExplodedFactor: (factor: number) => void;
  updateAnimation: (
    elapsedSec: number,
    dt: number,
    mood: MascotMoodId,
    isMoving: boolean,
  ) => { floatHeight: number; isPatting: boolean };
  setWireframe: (enabled: boolean) => void;
  getGeometryStats: () => BoroGeometryStats;
  dispose: () => void;
}

function visorSurfaceZ(x: number, y: number, lift = 0.011): number {
  return 0.044 - (x * x * 0.285 + y * y * 0.22) + lift;
}

function buildSculptedBCapGeometry(): THREE.BufferGeometry {
  const lonSegs = 96;
  const upperLatSegs = 44;
  const lowerLatSegs = 12;
  const totalLatSegs = upperLatSegs + lowerLatSegs;
  const stride = lonSegs + 1;

  const browPhis = new Float32Array(stride);
  for (let ix = 0; ix <= lonSegs; ix++) {
    const theta = (ix / lonSegs) * Math.PI * 2;
    browPhis[ix] = findBCapBrowPhi(theta, 0.022);
  }

  const positions: number[] = [];
  const normals: number[] = [];
  const indices: number[] = [];

  for (let iy = 0; iy <= totalLatSegs; iy++) {
    for (let ix = 0; ix <= lonSegs; ix++) {
      const theta = (ix / lonSegs) * Math.PI * 2;
      const phiBrow = browPhis[ix];
      let phi: number;

      if (iy <= upperLatSegs) {
        const t = iy / upperLatSegs;
        const easedT = Math.pow(t, 0.92);
        phi = 0.001 + easedT * (phiBrow - 0.001);
      } else {
        const t = (iy - upperLatSegs) / lowerLatSegs;
        const easedT = Math.pow(t, 1.35);
        phi = phiBrow + easedT * (Math.PI - 0.001 - phiBrow);
      }

      const sinP = Math.sin(phi);
      const dx = sinP * Math.cos(theta);
      const dy = Math.cos(phi);
      const dz = sinP * Math.sin(theta);

      const hit = traceBCapSurfacePoint(dx, dy, dz);
      positions.push(hit.position.x, hit.position.y, hit.position.z);
      normals.push(hit.normal.x, hit.normal.y, hit.normal.z);
    }
  }

  for (let iy = 0; iy < totalLatSegs; iy++) {
    for (let ix = 0; ix < lonSegs; ix++) {
      const a = iy * stride + ix;
      const b = a + 1;
      const c = a + stride;
      const d = c + 1;
      indices.push(a, b, d, a, d, c);
    }
  }

  const geo = new THREE.BufferGeometry();
  geo.setAttribute('position', new THREE.Float32BufferAttribute(positions, 3));
  geo.setAttribute('normal', new THREE.Float32BufferAttribute(normals, 3));
  geo.setIndex(indices);
  return geo;
}

function buildSuperellipseVisorGeometry(): THREE.BufferGeometry {
  const radialRings = 18;
  const angularSegs = 60;
  const skirtRings = 4;
  const totalRings = radialRings + skirtRings;

  const positions: number[] = [];
  const uvs: number[] = [];
  const indices: number[] = [];

  const center = evalVisorSurfacePoint(0, 0);
  positions.push(center.x, center.y, center.z);
  uvs.push(0.5, 0.5);

  for (let ir = 1; ir <= totalRings; ir++) {
    const isSkirt = ir > radialRings;
    const r = isSkirt ? 1.0 : ir / radialRings;
    const skirtT = isSkirt ? (ir - radialRings) / skirtRings : 0;

    for (let ia = 0; ia <= angularSegs; ia++) {
      const theta = (ia / angularSegs) * Math.PI * 2;
      const p = evalVisorSurfacePoint(r, theta);

      const shrink = 1 - skirtT * 0.025;
      const zBack = skirtT * 0.085;
      positions.push(p.x * shrink, p.y * shrink, p.z - zBack);
      uvs.push(0.5 + p.x, 0.5 + p.y);
    }
  }

  const stride = angularSegs + 1;

  for (let ia = 0; ia < angularSegs; ia++) {
    indices.push(0, 1 + ia, 1 + ia + 1);
  }

  for (let ir = 1; ir < totalRings; ir++) {
    const rowA = 1 + (ir - 1) * stride;
    const rowB = 1 + ir * stride;
    for (let ia = 0; ia < angularSegs; ia++) {
      const a = rowA + ia;
      const b = a + 1;
      const c = rowB + ia;
      const d = c + 1;
      indices.push(a, c, d);
      indices.push(a, d, b);
    }
  }

  const geo = new THREE.BufferGeometry();
  geo.setAttribute('position', new THREE.Float32BufferAttribute(positions, 3));
  geo.setAttribute('uv', new THREE.Float32BufferAttribute(uvs, 2));
  geo.setIndex(indices);
  geo.computeVertexNormals();
  return geo;
}

function buildHeartEyeGeometry(scale = 0.068): THREE.ExtrudeGeometry {
  const s = new THREE.Shape();
  s.moveTo(0, -0.82 * scale);
  s.bezierCurveTo(
    -0.12 * scale,
    -0.66 * scale,
    -1.08 * scale,
    -0.14 * scale,
    -1.08 * scale,
    0.42 * scale,
  );
  s.bezierCurveTo(
    -1.08 * scale,
    0.94 * scale,
    -0.58 * scale,
    1.12 * scale,
    -0.22 * scale,
    0.84 * scale,
  );
  s.bezierCurveTo(-0.08 * scale, 0.72 * scale, 0, 0.58 * scale, 0, 0.54 * scale);
  s.bezierCurveTo(0, 0.58 * scale, 0.08 * scale, 0.72 * scale, 0.22 * scale, 0.84 * scale);
  s.bezierCurveTo(
    0.58 * scale,
    1.12 * scale,
    1.08 * scale,
    0.94 * scale,
    1.08 * scale,
    0.42 * scale,
  );
  s.bezierCurveTo(1.08 * scale, -0.14 * scale, 0.12 * scale, -0.66 * scale, 0, -0.82 * scale);

  const geo = new THREE.ExtrudeGeometry(s, {
    depth: 0.008,
    bevelEnabled: true,
    bevelThickness: 0.007,
    bevelSize: 0.006,
    bevelSegments: 4,
    curveSegments: 16,
  });
  geo.center();
  return geo;
}

function buildLaughMouthGeometry(): THREE.ExtrudeGeometry {
  const s = new THREE.Shape();
  const hw = 0.118;
  const topY = 0.024;
  const botY = -0.072;
  s.moveTo(-hw, topY);
  s.quadraticCurveTo(0, topY + 0.014, hw, topY);
  s.quadraticCurveTo(hw + 0.008, topY - 0.008, hw * 0.96, topY - 0.02);
  s.bezierCurveTo(hw * 0.72, botY - 0.025, -hw * 0.72, botY - 0.025, -hw * 0.96, topY - 0.02);
  s.quadraticCurveTo(-hw - 0.008, topY - 0.008, -hw, topY);

  const geo = new THREE.ExtrudeGeometry(s, {
    depth: 0.007,
    bevelEnabled: true,
    bevelThickness: 0.006,
    bevelSize: 0.005,
    bevelSegments: 4,
    curveSegments: 20,
  });
  geo.center();
  return geo;
}

export function buildBoroModel(textures: ProceduralTextureSet): BoroModelController {
  const root = new THREE.Group();
  root.name = 'BrotherBoroFloatingHead';

  const porcelainMat = new THREE.MeshPhysicalMaterial({
    name: 'PorcelainWhiteShell',
    color: 0xf4efe7,
    roughness: 0.46,
    metalness: 0.01,
    clearcoat: 0.12,
    clearcoatRoughness: 0.42,
  });

  const cobaltCapMat = new THREE.MeshPhysicalMaterial({
    name: 'BrotherCobaltCap',
    color: 0x163ba0,
    roughness: 0.44,
    metalness: 0.02,
    clearcoat: 0.08,
    clearcoatRoughness: 0.52,
  });

  const visorMat = new THREE.MeshPhysicalMaterial({
    name: 'OpticalCobaltVisor',
    color: 0x0c1b4d,
    roughness: 0.2,
    metalness: 0.08,
    clearcoat: 0.48,
    clearcoatRoughness: 0.22,
  });

  const amberGlowMat = new THREE.MeshStandardMaterial({
    name: 'WarmAmberLED',
    color: 0xffd785,
    emissive: new THREE.Color(0xff941f),
    emissiveIntensity: 1.72,
    roughness: 0.22,
    metalness: 0.0,
  });

  const amberHaloMat = new THREE.MeshBasicMaterial({
    name: 'AmberGlowHalo',
    map: textures.amberGlowHalo,
    transparent: true,
    opacity: 0.84,
    blending: THREE.AdditiveBlending,
    depthWrite: false,
  });

  const dialBarrelMat = new THREE.MeshPhysicalMaterial({
    name: 'MicrometerKnurledAluminum',
    color: 0xd4cfc6,
    map: textures.dialAlbedo,
    normalMap: textures.dialNormal,
    normalScale: new THREE.Vector2(1.35, 1.35),
    metalness: 0.72,
    roughness: 0.34,
    anisotropy: 0.65,
  });

  const brushedMetalMat = new THREE.MeshPhysicalMaterial({
    name: 'BrushedAnodizedSilver',
    color: 0xdcd6cd,
    metalness: 0.84,
    roughness: 0.25,
    anisotropy: 0.72,
  });

  const darkMetalMat = new THREE.MeshStandardMaterial({
    name: 'GraphiteMachinedTrim',
    color: 0x2a303e,
    metalness: 0.58,
    roughness: 0.36,
  });

  const allMaterials: THREE.Material[] = [
    porcelainMat,
    cobaltCapMat,
    visorMat,
    amberGlowMat,
    amberHaloMat,
    dialBarrelMat,
    brushedMetalMat,
    darkMetalMat,
  ];

  const floatRig = new THREE.Group();
  floatRig.name = 'FloatLevitationRig';
  floatRig.position.set(0, 0.05, 0);
  root.add(floatRig);

  const headRig = new THREE.Group();
  headRig.name = 'HeadRig';
  floatRig.add(headRig);

  const headGeo = new THREE.SphereGeometry(0.6, 48, 36);
  const hPos = headGeo.attributes.position;
  for (let i = 0; i < hPos.count; i++) {
    const x = hPos.getX(i);
    const y = hPos.getY(i);
    const z = hPos.getZ(i);

    const chinScale = y < 0 ? 1 - Math.abs(y / 0.6) * 0.052 : 1.0;
    const nx = x * 1.035 * chinScale;
    const ny = y * 0.825;
    let nz = z * 0.905 * chinScale;

    if (nz > 0.39) {
      nz = 0.39 + (nz - 0.39) * 0.45;
    }
    hPos.setXYZ(i, nx, ny, nz);
  }
  headGeo.computeVertexNormals();
  const headMesh = new THREE.Mesh(headGeo, porcelainMat);
  headMesh.name = 'HeadShell';
  headMesh.castShadow = true;
  headMesh.receiveShadow = true;
  headRig.add(headMesh);

  const visorGroup = new THREE.Group();
  visorGroup.name = 'OpticalVisorGroup';
  visorGroup.position.set(0, -0.072, 0.464);

  const visorGeo = buildSuperellipseVisorGeometry();
  const visorMesh = new THREE.Mesh(visorGeo, visorMat);
  visorMesh.name = 'VisorShield';
  visorMesh.scale.set(0.95, 0.88, 0.94);
  visorGroup.add(visorMesh);

  const expressionGazeGroup = new THREE.Group();
  expressionGazeGroup.name = 'ExpressionGazeLayer';
  visorGroup.add(expressionGazeGroup);

  const makeGlowHalo = (x: number, y: number, sx: number, sy: number, lift = 0.008) => {
    const halo = new THREE.Mesh(new THREE.PlaneGeometry(sx, sy), amberHaloMat);
    halo.position.set(x, y, visorSurfaceZ(x, y, lift));
    halo.rotation.y = x * 0.52;
    halo.rotation.x = -y * 0.38;
    return halo;
  };

  const makeCurvedArc = (
    cx: number,
    y0: number,
    yMid: number,
    halfSpan: number,
    radius: number,
  ) => {
    const xL = cx - halfSpan;
    const xR = cx + halfSpan;
    const curve = new THREE.QuadraticBezierCurve3(
      new THREE.Vector3(xL, y0, visorSurfaceZ(xL, y0, 0.011)),
      new THREE.Vector3(cx, yMid, visorSurfaceZ(cx, yMid, 0.013)),
      new THREE.Vector3(xR, y0, visorSurfaceZ(xR, y0, 0.011)),
    );
    return new THREE.Mesh(new THREE.TubeGeometry(curve, 20, radius, 10, false), amberGlowMat);
  };

  const eyeCapsuleGeo = new THREE.CapsuleGeometry(0.053, 0.088, 10, 20);
  const makeOvalEye = (cx: number, cy = 0.036, scaleY = 1) => {
    const eye = new THREE.Mesh(eyeCapsuleGeo, amberGlowMat);
    eye.position.set(cx, cy, visorSurfaceZ(cx, cy, 0.007));
    eye.rotation.y = cx * 0.55;
    eye.scale.set(1, scaleY, 0.28);
    return eye;
  };

  const moodSmile = new THREE.Group();
  moodSmile.name = 'ExpressionSmile';
  const smileLeftEye = makeOvalEye(-0.192, 0.036);
  const smileRightEye = makeOvalEye(0.192, 0.036);
  const smileMouth = makeCurvedArc(0, -0.082, -0.136, 0.088, 0.017);
  moodSmile.add(
    smileLeftEye,
    smileRightEye,
    smileMouth,
    makeGlowHalo(-0.192, 0.036, 0.28, 0.35),
    makeGlowHalo(0.192, 0.036, 0.28, 0.35),
    makeGlowHalo(0, -0.105, 0.31, 0.2),
  );

  const moodHappy = new THREE.Group();
  moodHappy.name = 'ExpressionHappy';
  const happyLeftEye = makeCurvedArc(-0.192, 0.025, 0.118, 0.075, 0.021);
  const happyRightEye = makeCurvedArc(0.192, 0.025, 0.118, 0.075, 0.021);
  const laughMouthGeo = buildLaughMouthGeometry();
  const happyMouth = new THREE.Mesh(laughMouthGeo, amberGlowMat);
  happyMouth.position.set(0, -0.095, visorSurfaceZ(0, -0.095, 0.01));
  happyMouth.rotation.x = 0.08;
  moodHappy.add(
    happyLeftEye,
    happyRightEye,
    happyMouth,
    makeGlowHalo(-0.192, 0.06, 0.3, 0.28),
    makeGlowHalo(0.192, 0.06, 0.3, 0.28),
    makeGlowHalo(0, -0.098, 0.38, 0.28),
  );
  moodHappy.visible = false;

  const moodLove = new THREE.Group();
  moodLove.name = 'ExpressionLove';
  const heartGeo = buildHeartEyeGeometry(0.076);
  const leftHeart = new THREE.Mesh(heartGeo, amberGlowMat);
  leftHeart.position.set(-0.192, 0.038, visorSurfaceZ(-0.192, 0.038, 0.012));
  leftHeart.rotation.y = -0.12;
  const rightHeart = new THREE.Mesh(heartGeo, amberGlowMat);
  rightHeart.position.set(0.192, 0.038, visorSurfaceZ(0.192, 0.038, 0.012));
  rightHeart.rotation.y = 0.12;
  const loveMouth = makeCurvedArc(0, -0.088, -0.142, 0.082, 0.017);
  moodLove.add(
    leftHeart,
    rightHeart,
    loveMouth,
    makeGlowHalo(-0.192, 0.038, 0.34, 0.34),
    makeGlowHalo(0.192, 0.038, 0.34, 0.34),
    makeGlowHalo(0, -0.112, 0.3, 0.2),
  );
  moodLove.visible = false;

  const moodWink = new THREE.Group();
  moodWink.name = 'ExpressionWink';
  const winkLeftEye = makeOvalEye(-0.192, 0.036);
  const winkRightEye = makeCurvedArc(0.192, 0.026, 0.106, 0.076, 0.02);
  const winkMouth = makeCurvedArc(0.01, -0.084, -0.136, 0.086, 0.017);
  moodWink.add(
    winkLeftEye,
    winkRightEye,
    winkMouth,
    makeGlowHalo(-0.192, 0.036, 0.28, 0.35),
    makeGlowHalo(0.192, 0.056, 0.28, 0.26),
    makeGlowHalo(0.01, -0.106, 0.3, 0.19),
  );
  moodWink.visible = false;

  const moodThink = new THREE.Group();
  moodThink.name = 'ExpressionThink';
  const thinkLeftEye = makeOvalEye(-0.17, 0.078, 0.84);
  const thinkRightEye = makeOvalEye(0.205, 0.084, 0.9);
  const dotGeo = new THREE.SphereGeometry(0.026, 14, 12);
  const thinkDots: THREE.Mesh[] = [];
  [-0.095, 0, 0.095].forEach((dx) => {
    const dot = new THREE.Mesh(dotGeo, amberGlowMat);
    dot.position.set(dx, -0.102, visorSurfaceZ(dx, -0.102, 0.009));
    dot.scale.set(1, 1, 0.42);
    thinkDots.push(dot);
    moodThink.add(dot);
  });
  moodThink.add(
    thinkLeftEye,
    thinkRightEye,
    makeGlowHalo(-0.17, 0.078, 0.26, 0.28),
    makeGlowHalo(0.205, 0.084, 0.26, 0.28),
    makeGlowHalo(0, -0.102, 0.38, 0.18),
  );
  moodThink.visible = false;

  const moodListen = new THREE.Group();
  moodListen.name = 'ExpressionListen';
  const eqBaseHeights = [0.068, 0.132, 0.198, 0.265, 0.198, 0.132, 0.068];
  const eqBars: THREE.Mesh[] = [];
  const eqBarGeo = new THREE.CapsuleGeometry(0.021, 0.145, 8, 16);
  const eqCount = eqBaseHeights.length;
  for (let i = 0; i < eqCount; i++) {
    const x = (i - (eqCount - 1) / 2) * 0.088;
    const bar = new THREE.Mesh(eqBarGeo, amberGlowMat);
    bar.position.set(x, 0.0, visorSurfaceZ(x, 0, 0.01));
    bar.rotation.y = x * 0.55;
    bar.scale.set(1, eqBaseHeights[i] / 0.187, 0.34);
    eqBars.push(bar);
    moodListen.add(bar);
  }
  moodListen.add(
    makeGlowHalo(0, 0, 0.68, 0.42, 0.006),
    makeGlowHalo(-0.18, 0, 0.34, 0.32, 0.006),
    makeGlowHalo(0.18, 0, 0.34, 0.32, 0.006),
  );
  moodListen.visible = false;

  const moodSurprised = new THREE.Group();
  moodSurprised.name = 'ExpressionSurprised';
  const ringEyeGeo = new THREE.TorusGeometry(0.068, 0.019, 12, 28);
  const surpLeftEye = new THREE.Mesh(ringEyeGeo, amberGlowMat);
  surpLeftEye.position.set(-0.192, 0.044, visorSurfaceZ(-0.192, 0.044, 0.01));
  surpLeftEye.rotation.y = -0.11;
  surpLeftEye.scale.set(0.95, 1.08, 0.42);

  const surpRightEye = new THREE.Mesh(ringEyeGeo, amberGlowMat);
  surpRightEye.position.set(0.192, 0.044, visorSurfaceZ(0.192, 0.044, 0.01));
  surpRightEye.rotation.y = 0.11;
  surpRightEye.scale.set(0.95, 1.08, 0.42);

  const surpMouth = new THREE.Mesh(new THREE.TorusGeometry(0.036, 0.014, 12, 24), amberGlowMat);
  surpMouth.position.set(0, -0.1, visorSurfaceZ(0, -0.1, 0.012));
  surpMouth.scale.set(1, 1.05, 0.45);

  moodSurprised.add(
    surpLeftEye,
    surpRightEye,
    surpMouth,
    makeGlowHalo(-0.192, 0.044, 0.32, 0.34),
    makeGlowHalo(0.192, 0.044, 0.32, 0.34),
    makeGlowHalo(0, -0.1, 0.22, 0.22),
  );
  moodSurprised.visible = false;

  const moodSleep = new THREE.Group();
  moodSleep.name = 'ExpressionSleep';
  const sleepLeftEye = makeCurvedArc(-0.192, 0.046, -0.008, 0.078, 0.018);
  const sleepRightEye = makeCurvedArc(0.192, 0.046, -0.008, 0.078, 0.018);
  const sleepMouth = new THREE.Mesh(new THREE.SphereGeometry(0.022, 14, 10), amberGlowMat);
  sleepMouth.position.set(0, -0.095, visorSurfaceZ(0, -0.095, 0.01));
  sleepMouth.scale.set(1.15, 0.72, 0.35);

  const sleepSparks: THREE.Mesh[] = [];
  const sparkCoords: Array<[number, number, number]> = [
    [0.24, 0.13, 0.012],
    [0.295, 0.175, 0.016],
    [0.34, 0.215, 0.02],
  ];
  for (const [sx, sy, sr] of sparkCoords) {
    const spark = new THREE.Mesh(new THREE.SphereGeometry(sr, 10, 8), amberGlowMat);
    spark.position.set(sx, sy, visorSurfaceZ(sx, sy, 0.01));
    spark.scale.set(1, 1, 0.35);
    sleepSparks.push(spark);
    moodSleep.add(spark);
  }
  moodSleep.add(
    sleepLeftEye,
    sleepRightEye,
    sleepMouth,
    makeGlowHalo(-0.192, 0.024, 0.26, 0.2),
    makeGlowHalo(0.192, 0.024, 0.26, 0.2),
    makeGlowHalo(0, -0.095, 0.18, 0.15),
  );
  moodSleep.visible = false;

  const moodGroups: Record<MascotMoodId, THREE.Group> = {
    smile: moodSmile,
    happy: moodHappy,
    love: moodLove,
    wink: moodWink,
    think: moodThink,
    listen: moodListen,
    surprised: moodSurprised,
    sleep: moodSleep,
  };

  expressionGazeGroup.add(
    moodSmile,
    moodHappy,
    moodLove,
    moodWink,
    moodThink,
    moodListen,
    moodSurprised,
    moodSleep,
  );
  headRig.add(visorGroup);

  const capGroup = new THREE.Group();
  capGroup.name = 'BrotherBCapGroup';
  capGroup.position.set(0, 0.132, 0.008);

  const bCapMesh = new THREE.Mesh(buildSculptedBCapGeometry(), cobaltCapMat);
  bCapMesh.name = 'SculptedBrotherBCap';
  bCapMesh.castShadow = true;
  bCapMesh.receiveShadow = true;
  capGroup.add(bCapMesh);
  headRig.add(capGroup);

  const buildMicrometerEar = (side: -1 | 1): { group: THREE.Group; wheel: THREE.Group } => {
    const earGroup = new THREE.Group();
    earGroup.name = side < 0 ? 'LeftMicrometerEar' : 'RightMicrometerEar';
    earGroup.position.set(side * 0.622, -0.02, 0.0);

    const axle = new THREE.Mesh(new THREE.CylinderGeometry(0.105, 0.115, 0.1, 20), darkMetalMat);
    axle.rotation.z = Math.PI * 0.5;
    axle.position.x = -side * 0.045;
    earGroup.add(axle);

    const wheel = new THREE.Group();
    wheel.name = side < 0 ? 'LeftDialWheel' : 'RightDialWheel';

    const barrelGeo = new THREE.CylinderGeometry(0.195, 0.195, 0.145, 44, 1, true);
    const barrelMesh = new THREE.Mesh(barrelGeo, dialBarrelMat);
    barrelMesh.rotation.z = Math.PI * 0.5;
    barrelMesh.castShadow = true;
    barrelMesh.receiveShadow = true;

    const endCapGeo = new THREE.CylinderGeometry(0.184, 0.194, 0.018, 40);
    const outerCap = new THREE.Mesh(endCapGeo, brushedMetalMat);
    outerCap.rotation.z = Math.PI * 0.5;
    outerCap.position.x = side * 0.074;

    const innerCap = new THREE.Mesh(endCapGeo, brushedMetalMat);
    innerCap.rotation.z = Math.PI * 0.5;
    innerCap.position.x = -side * 0.074;

    const outerChamfer = new THREE.Mesh(
      new THREE.TorusGeometry(0.155, 0.008, 12, 36),
      darkMetalMat,
    );
    outerChamfer.rotation.y = Math.PI * 0.5;
    outerChamfer.position.x = side * 0.083;

    const hubRing = new THREE.Mesh(new THREE.TorusGeometry(0.086, 0.009, 12, 32), darkMetalMat);
    hubRing.rotation.y = Math.PI * 0.5;
    hubRing.position.x = side * 0.084;

    const centerDot = new THREE.Mesh(
      new THREE.CylinderGeometry(0.032, 0.032, 0.01, 20),
      brushedMetalMat,
    );
    centerDot.rotation.z = Math.PI * 0.5;
    centerDot.position.x = side * 0.085;

    wheel.add(barrelMesh, outerCap, innerCap, outerChamfer, hubRing, centerDot);
    earGroup.add(wheel);

    return { group: earGroup, wheel };
  };

  const leftEar = buildMicrometerEar(-1);
  const rightEar = buildMicrometerEar(1);
  headRig.add(leftEar.group, rightEar.group);

  const basePos = {
    capY: capGroup.position.y,
    leftEarX: leftEar.group.position.x,
    rightEarX: rightEar.group.position.x,
    visorZ: visorGroup.position.z,
  };

  let currentMood: MascotMoodId = 'smile';
  let pointerTargetX = 0;
  let pointerTargetY = 0;
  let pointerActive = false;
  let gazeX = 0;
  let gazeY = 0;
  let patTimer = 0;

  const setExpression = (mood: MascotMoodId) => {
    currentMood = mood;
    (Object.keys(moodGroups) as MascotMoodId[]).forEach((key) => {
      moodGroups[key].visible = key === mood;
    });
    amberGlowMat.emissiveIntensity = mood === 'sleep' ? 1.15 : 1.72;
    amberHaloMat.opacity = mood === 'sleep' ? 0.45 : 0.84;
  };

  const setPointerTarget = (nx: number, ny: number, enabled: boolean) => {
    pointerActive = enabled;
    pointerTargetX = THREE.MathUtils.clamp(nx, -1, 1);
    pointerTargetY = THREE.MathUtils.clamp(ny, -1, 1);
  };

  const triggerPatReaction = () => {
    patTimer = 0.85;
  };

  const applyExplodedFactor = (factor: number) => {
    const offsets = computeExplodedOffsets(factor);
    capGroup.position.y = basePos.capY + offsets.capY;
    leftEar.group.position.x = basePos.leftEarX + offsets.leftEarX;
    rightEar.group.position.x = basePos.rightEarX + offsets.rightEarX;
    visorGroup.position.z = basePos.visorZ + offsets.visorZ;
  };

  const updateAnimation = (
    elapsedSec: number,
    dt: number,
    mood: MascotMoodId,
    isMoving: boolean,
  ): { floatHeight: number; isPatting: boolean } => {
    if (mood !== currentMood) {
      setExpression(mood);
    }

    const desiredGazeX = pointerActive && mood !== 'sleep' ? pointerTargetX : 0;
    const desiredGazeY = pointerActive && mood !== 'sleep' ? pointerTargetY : 0;
    gazeX = THREE.MathUtils.damp(gazeX, desiredGazeX, 6.5, Math.max(dt, 0.016));
    gazeY = THREE.MathUtils.damp(gazeY, desiredGazeY, 6.5, Math.max(dt, 0.016));

    let patBounceY = 0;
    let patTiltZ = 0;
    let patScaleX = 1;
    let patScaleY = 1;
    if (patTimer > 0) {
      patTimer = Math.max(0, patTimer - Math.max(dt, 0.016));
      const p = 1 - patTimer / 0.85;
      const env = Math.sin(p * Math.PI);
      const squash = Math.sin(p * Math.PI * 3.0) * env;
      patScaleX = 1 + squash * 0.055;
      patScaleY = 1 - squash * 0.055;
      patBounceY = Math.sin(p * Math.PI * 2.0) * 0.055 * env;
      patTiltZ = Math.sin(p * Math.PI * 4.0) * 0.11 * env;
      leftEar.wheel.rotation.x += dt * 7.5 * env;
      rightEar.wheel.rotation.x -= dt * 7.5 * env;
    }

    headRig.scale.set(patScaleX, patScaleY, patScaleX);

    const eyeShiftScale = mood === 'listen' ? 0.35 : 1.0;
    expressionGazeGroup.position.set(
      gazeX * 0.026 * eyeShiftScale,
      gazeY * 0.016 * eyeShiftScale,
      0,
    );

    if (!isMoving) {
      floatRig.position.y = 0.05 + patBounceY;
      const staticTiltZ =
        mood === 'wink' ? -0.075 : mood === 'think' ? 0.065 : mood === 'sleep' ? -0.055 : 0;
      const staticPitchX = mood === 'sleep' ? 0.11 : mood === 'think' ? -0.06 : 0;
      headRig.rotation.set(staticPitchX - gazeY * 0.16, gazeX * 0.28, staticTiltZ + patTiltZ);
      smileLeftEye.scale.y = 1;
      smileRightEye.scale.y = 1;
      return { floatHeight: patBounceY, isPatting: patTimer > 0 };
    }

    const floatSpeed = mood === 'sleep' ? 1.15 : mood === 'happy' ? 3.2 : 1.85;
    const floatAmp = mood === 'sleep' ? 0.032 : mood === 'happy' ? 0.058 : 0.046;
    const floatY = Math.sin(elapsedSec * floatSpeed) * floatAmp + patBounceY;
    floatRig.position.y = 0.05 + floatY;

    const blinkCycle = elapsedSec % 3.45;
    let blinkScaleY = 1;
    if (blinkCycle > 3.28) {
      const bt = (blinkCycle - 3.28) / 0.17;
      blinkScaleY = Math.max(0.08, 1 - Math.sin(bt * Math.PI) * 0.92);
    }
    smileLeftEye.scale.y = blinkScaleY;
    smileRightEye.scale.y = blinkScaleY;
    winkLeftEye.scale.y = blinkScaleY;

    let idlePitch = Math.sin(elapsedSec * 1.2) * 0.025;
    let idleYaw = Math.sin(elapsedSec * 0.85) * 0.055;
    let idleRoll = Math.sin(elapsedSec * 1.35) * 0.028;

    if (mood === 'happy') {
      idlePitch = -0.045 + Math.sin(elapsedSec * 3.2) * 0.035;
      idleRoll = Math.sin(elapsedSec * 3.2) * 0.075;
      leftEar.wheel.rotation.x += dt * 1.2;
      rightEar.wheel.rotation.x -= dt * 1.2;
    } else if (mood === 'love') {
      const beat = 1 + Math.pow(Math.max(0, Math.sin(elapsedSec * 4.4)), 4) * 0.16;
      leftHeart.scale.setScalar(beat);
      rightHeart.scale.setScalar(beat);
      idleRoll = Math.sin(elapsedSec * 2.1) * 0.06;
      idlePitch = -0.03;
    } else if (mood === 'wink') {
      idleRoll = -0.085 + Math.sin(elapsedSec * 2.2) * 0.032;
      idlePitch = -0.02;
    } else if (mood === 'think') {
      idlePitch = -0.07 + Math.sin(elapsedSec * 1.1) * 0.02;
      idleRoll = 0.075 + Math.sin(elapsedSec * 0.9) * 0.025;
      leftEar.wheel.rotation.x += dt * 1.85;
      rightEar.wheel.rotation.x -= dt * 1.85;
      thinkDots.forEach((dot, idx) => {
        const wave = Math.sin(elapsedSec * 4.8 - idx * 0.95);
        dot.position.y = -0.102 + Math.max(0, wave) * 0.022;
        const s = 0.88 + Math.max(0, wave) * 0.28;
        dot.scale.set(s, s, 0.42);
      });
    } else if (mood === 'listen') {
      idlePitch = Math.sin(elapsedSec * 2.4) * 0.02;
      idleRoll = Math.sin(elapsedSec * 1.7) * 0.035;
      leftEar.wheel.rotation.x += dt * 0.7;
      rightEar.wheel.rotation.x -= dt * 0.7;
      eqBars.forEach((bar, idx) => {
        const centerWeight = 1 - Math.abs(idx - 3) * 0.22;
        const voicePulse =
          0.45 +
          0.35 * Math.sin(elapsedSec * 7.8 + idx * 1.15) +
          0.25 * Math.sin(elapsedSec * 12.6 - idx * 1.7);
        const hScale = Math.max(
          0.24,
          (eqBaseHeights[idx] / 0.186) * (0.62 + voicePulse * 0.78 * centerWeight),
        );
        bar.scale.y = hScale;
      });
    } else if (mood === 'surprised') {
      const pop = 1 + Math.sin(elapsedSec * 5.2) * 0.05;
      surpLeftEye.scale.set(0.95 * pop, 1.08 * pop, 0.42);
      surpRightEye.scale.set(0.95 * pop, 1.08 * pop, 0.42);
      idlePitch = -0.055;
      idleRoll = Math.sin(elapsedSec * 2.8) * 0.03;
    } else if (mood === 'sleep') {
      idlePitch = 0.12 + Math.sin(elapsedSec * 1.15) * 0.03;
      idleYaw = Math.sin(elapsedSec * 0.5) * 0.03;
      idleRoll = -0.065 + Math.sin(elapsedSec * 0.8) * 0.02;
      sleepSparks.forEach((sp, idx) => {
        const phase = (elapsedSec * 0.65 + idx * 0.33) % 1;
        sp.position.y = sparkCoords[idx][1] + phase * 0.035;
        const s = Math.sin(phase * Math.PI);
        sp.scale.set(s, s, 0.35);
      });
    }

    headRig.rotation.set(idlePitch - gazeY * 0.18, idleYaw + gazeX * 0.32, idleRoll + patTiltZ);

    return { floatHeight: floatY, isPatting: patTimer > 0 };
  };

  const setWireframe = (enabled: boolean) => {
    for (const mat of allMaterials) {
      if (mat !== amberHaloMat && 'wireframe' in mat) {
        (mat as THREE.MeshStandardMaterial).wireframe = enabled;
      }
    }
  };

  const getGeometryStats = (): BoroGeometryStats => {
    let meshCount = 0;
    let triangleCount = 0;
    root.traverse((obj) => {
      if (obj instanceof THREE.Mesh) {
        meshCount += 1;
        const geo = obj.geometry;
        if (geo.index) {
          triangleCount += geo.index.count / 3;
        } else if (geo.attributes.position) {
          triangleCount += geo.attributes.position.count / 3;
        }
      }
    });
    return {
      meshCount,
      triangleCount: Math.round(triangleCount),
      materialCount: allMaterials.length,
      dimensionsMm: { width: 72, height: 68, depth: 56 },
    };
  };

  const dispose = () => {
    const disposedGeos = new Set<THREE.BufferGeometry>();
    root.traverse((obj) => {
      if (obj instanceof THREE.Mesh && !disposedGeos.has(obj.geometry)) {
        disposedGeos.add(obj.geometry);
        obj.geometry.dispose();
      }
    });
    for (const mat of allMaterials) {
      mat.dispose();
    }
  };

  return {
    root,
    setExpression,
    setPointerTarget,
    triggerPatReaction,
    applyExplodedFactor,
    updateAnimation,
    setWireframe,
    getGeometryStats,
    dispose,
  };
}
