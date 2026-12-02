/**
 * Pure analytical SDF and curved visor surface geometry math for the Brother Boro 3D head.
 * Kept free of DOM/WebGL imports so unit tests can verify geometry convergence directly in Node.
 */
export interface Vec3 {
  x: number;
  y: number;
  z: number;
}

/**
 * Polynomial smooth minimum (C1 continuous fillet blend between two SDF primitives).
 */
export function smin(a: number, b: number, k: number): number {
  const h = Math.max(k - Math.abs(a - b), 0.0) / k;
  return Math.min(a, b) - h * h * k * 0.25;
}

/**
 * Polynomial smooth maximum (C1 continuous rounded intersection/cut).
 */
export function smax(a: number, b: number, k: number): number {
  return -smin(-a, -b, k);
}

/**
 * Approximate signed distance to an axis-aligned ellipsoid centered at origin.
 */
export function sdEllipsoid(
  px: number,
  py: number,
  pz: number,
  rx: number,
  ry: number,
  rz: number,
): number {
  const k0 = Math.hypot(px / rx, py / ry, pz / rz);
  if (k0 < 1e-6) return -Math.min(rx, ry, rz);
  const k1 = Math.hypot(px / (rx * rx), py / (ry * ry), pz / (rz * rz));
  return (k0 * (k0 - 1.0)) / k1;
}

/**
 * Exact signed distance to a round cone / tapered capsule from A (radius r1) to B (radius r2).
 */
export function sdTaperedCapsule(
  px: number,
  py: number,
  pz: number,
  ax: number,
  ay: number,
  az: number,
  bx: number,
  by: number,
  bz: number,
  r1: number,
  r2: number,
): number {
  const bax = bx - ax;
  const bay = by - ay;
  const baz = bz - az;
  const pax = px - ax;
  const pay = py - ay;
  const paz = pz - az;

  const baLenSq = bax * bax + bay * bay + baz * baz;
  const t = Math.max(0, Math.min(1, (pax * bax + pay * bay + paz * baz) / baLenSq));
  const dx = pax - bax * t;
  const dy = pay - bay * t;
  const dz = paz - baz * t;
  const radius = r1 + (r2 - r1) * t;
  return Math.hypot(dx, dy, dz) - radius;
}

/**
 * Star-shaped ray origin strictly inside the seamless sculpted Brother 'b' helmet cap.
 */
export const BCAP_RAY_ORIGIN: Readonly<Vec3> = {
  x: -0.18,
  y: 0.2,
  z: -0.01,
};

/**
 * Smooth continuous brow height curve across the forehead & temples.
 */
export function evalBrowY(x: number, z: number): number {
  return 0.018 - 0.024 * (x * x) + 0.012 * Math.max(0, z);
}

/**
 * Evaluates the exact organic Signed Distance Field for Boro's unified Brother 'b' helmet cap
 * in capGroup local coordinates.
 */
export function evalBCapSDF(x: number, y: number, z: number): number {
  const dDome = sdEllipsoid(x, y - 0.01, z + 0.01, 0.635, 0.455, 0.568);
  const dStem = sdTaperedCapsule(x, y, z, -0.435, 0.05, -0.018, -0.438, 0.695, -0.018, 0.18, 0.168);
  const dUnion = smin(dDome, dStem, 0.115);
  const dBottom = evalBrowY(x, z) - y;
  return smax(dUnion, dBottom, 0.028);
}

/**
 * Projects a unit direction vector from BCAP_RAY_ORIGIN onto the zero-isosurface of evalBCapSDF,
 * returning both the exact surface point and analytical smooth gradient normal.
 */
export function traceBCapSurfacePoint(
  dx: number,
  dy: number,
  dz: number,
): {
  position: Vec3;
  normal: Vec3;
  residual: number;
} {
  const ox = BCAP_RAY_ORIGIN.x;
  const oy = BCAP_RAY_ORIGIN.y;
  const oz = BCAP_RAY_ORIGIN.z;

  let tLow = 0.0;
  let tHigh = 0.05;
  while (tHigh < 1.8) {
    const d = evalBCapSDF(ox + dx * tHigh, oy + dy * tHigh, oz + dz * tHigh);
    if (d >= 0) break;
    tLow = tHigh;
    tHigh += 0.035;
  }

  for (let i = 0; i < 18; i++) {
    const tMid = 0.5 * (tLow + tHigh);
    const dMid = evalBCapSDF(ox + dx * tMid, oy + dy * tMid, oz + dz * tMid);
    if (dMid < 0) {
      tLow = tMid;
    } else {
      tHigh = tMid;
    }
  }

  const t = 0.5 * (tLow + tHigh);
  const px = ox + dx * t;
  const py = oy + dy * t;
  const pz = oz + dz * t;
  const residual = evalBCapSDF(px, py, pz);

  const eps = 0.0022;
  const gx = evalBCapSDF(px + eps, py, pz) - evalBCapSDF(px - eps, py, pz);
  const gy = evalBCapSDF(px, py + eps, pz) - evalBCapSDF(px, py - eps, pz);
  const gz = evalBCapSDF(px, py, pz + eps) - evalBCapSDF(px, py, pz - eps);
  const gLen = Math.hypot(gx, gy, gz) || 1;

  return {
    position: { x: px, y: py, z: pz },
    normal: { x: gx / gLen, y: gy / gLen, z: gz / gLen },
    residual,
  };
}

/**
 * Finds the exact polar angle phi (from +Y pole) at longitude theta where the outward ray
 * from BCAP_RAY_ORIGIN intersects the smooth brow rim contour.
 */
export function findBCapBrowPhi(theta: number, rimOffset = 0.022): number {
  const cosT = Math.cos(theta);
  const sinT = Math.sin(theta);

  let phiLow = Math.PI * 0.45;
  let phiHigh = Math.PI * 0.85;

  for (let i = 0; i < 16; i++) {
    const phiMid = 0.5 * (phiLow + phiHigh);
    const sinP = Math.sin(phiMid);
    const dx = sinP * cosT;
    const dy = Math.cos(phiMid);
    const dz = sinP * sinT;
    const hit = traceBCapSurfacePoint(dx, dy, dz);
    const targetY = evalBrowY(hit.position.x, hit.position.z) + rimOffset;
    if (hit.position.y > targetY) {
      phiLow = phiMid;
    } else {
      phiHigh = phiMid;
    }
  }

  return 0.5 * (phiLow + phiHigh);
}

/**
 * Evaluates a point on Boro's curved superellipse optical visor front glass surface.
 */
export function evalVisorSurfacePoint(
  r: number,
  theta: number,
  halfW = 0.455,
  halfH = 0.315,
): Vec3 {
  const cosT = Math.cos(theta);
  const sinT = Math.sin(theta);

  const p = sinT >= 0 ? 3.25 : 2.42;
  const denom = Math.pow(Math.pow(Math.abs(cosT), p) + Math.pow(Math.abs(sinT), p), 1 / p);

  const bx = (cosT / denom) * halfW;
  const by = (sinT / denom) * halfH;

  const x = bx * r;
  const y = by * r;
  let z = 0.044 - (x * x * 0.285 + y * y * 0.22);

  if (r > 0.85) {
    const rimT = (r - 0.85) / 0.15;
    z -= rimT * rimT * 0.042;
  }

  return { x, y, z };
}
