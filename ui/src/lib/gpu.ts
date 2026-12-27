/**
 * Detect when WebGL is unavailable or would run on the CPU (software /
 * SwiftShader / llvmpipe). EnvKit ships with hardware acceleration OFF by
 * default and calls app.disableHardwareAcceleration(), so WebGL context
 * creation fails outright and this returns true — that is the signal for Lite
 * Mode. Callers use it to swap heavy WebGL and continuous animation for cheap
 * static visuals.
 */
let cached: boolean | null = null;

export function isSoftwareRenderer(): boolean {
  if (cached !== null) return cached;
  if (typeof document === 'undefined') {
    cached = false;
    return cached;
  }
  try {
    const canvas = document.createElement('canvas');
    const gl = (canvas.getContext('webgl') ||
      canvas.getContext('experimental-webgl')) as WebGLRenderingContext | null;
    if (!gl) {
      cached = true; // no WebGL at all → treat as "can't afford it"
      return cached;
    }
    const ext = gl.getExtension('WEBGL_debug_renderer_info');
    const renderer = ext
      ? String(gl.getParameter(ext.UNMASKED_RENDERER_WEBGL) ?? '')
      : String(gl.getParameter(gl.RENDERER) ?? '');
    cached = /swiftshader|software|llvmpipe|basic render|microsoft basic|\bcpu\b/i.test(renderer);
    gl.getExtension('WEBGL_lose_context')?.loseContext();
    return cached;
  } catch {
    cached = true;
    return cached;
  }
}

/**
 * Lite Mode: hardware acceleration is off, so skip WebGL scenes and continuous
 * animation entirely. Same signal as {@link isSoftwareRenderer}, named for the
 * intent rather than the mechanism.
 */
export const isLiteMode = isSoftwareRenderer;
