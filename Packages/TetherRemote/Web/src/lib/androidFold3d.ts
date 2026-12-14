import type { FoldableScreenMesh } from './foldable3d.ts';
import type { FrameLayout, FrameShape } from './frame.ts';

export interface AndroidFoldPose {
  shape: FrameShape;
  layout: FrameLayout;
  viewWidth: number;
  viewHeight: number;
  activeDisplay: 'cover' | 'inner';
  tilt: number;
}

export interface AndroidFoldFrame extends AndroidFoldPose {
  screen: FoldableScreenMesh;
  buttons: [];
  previewingOpening: false;
}

export function androidFoldPose(shape: FrameShape, layout: FrameLayout, angle: number): AndroidFoldPose {
  const { body } = layout;
  const cover = shape.family === 'androidFoldableCover';
  return {
    shape, layout, activeDisplay: cover ? 'cover' : 'inner',
    viewWidth: 2 * body.x + body.width,
    viewHeight: 2 * body.y + body.height,
    tilt: cover || angle <= 0 ? 0 : (180 - Math.min(angle, 180)) * Math.PI / 360,
  };
}

export function interpolateFold(from: AndroidFoldPose, to: AndroidFoldPose, fraction: number): AndroidFoldPose {
  const time = fraction * fraction * (3 - 2 * fraction);
  if (from.activeDisplay === to.activeDisplay) {
    return { ...to, tilt: from.tilt + (to.tilt - from.tilt) * time };
  }
  const side = time < 0.5 ? from : to;
  const edge = 1 - Math.abs(2 * time - 1);
  return { ...side, tilt: side.tilt + (Math.PI * 0.49 - side.tilt) * edge };
}

function screenOutline(width: number, height: number, shape: FrameShape): number[] {
  const outline: number[] = [];
  for (let corner = 0; corner < 4; corner++) {
    const radius = shape.screenCorners?.[corner] ?? shape.screenRadius;
    const centreX = corner === 1 || corner === 2 ? width - radius : radius;
    const centreY = corner >= 2 ? height - radius : radius;
    for (let step = 0; step <= 8; step++) {
      const angle = (corner + step / 8) * Math.PI / 2 + Math.PI;
      outline.push((centreX + radius * Math.cos(angle)) / width, (centreY + radius * Math.sin(angle)) / height);
    }
  }
  return outline;
}

export function androidFoldFrame(pose: AndroidFoldPose): AndroidFoldFrame {
  const { layout, shape, tilt, activeDisplay } = pose;
  const { screen, scale, turns } = layout;
  const { left, top, right, bottom } = shape.insets;
  const width = (turns % 2 ? screen.height : screen.width) / scale;
  const height = (turns % 2 ? screen.width : screen.height) / scale;
  const columns = tilt ? 32 : 2;
  const rows = tilt ? 8 : 1;
  const xs = [-left, ...Array.from({ length: columns + 1 }, (_, index) => width * index / columns), width + right];
  const ys = [-top, ...Array.from({ length: rows + 1 }, (_, index) => height * index / rows), height + bottom];
  const points: number[] = [];
  const depths: number[] = [];
  const camera = 3.5 * (width + left + right);
  const sine = Math.sin(tilt);
  const cosine = Math.cos(tilt);
  const near = camera - (width / 2 + Math.max(left, right)) * sine;
  const centreX = screen.x + screen.width / 2;
  const centreY = screen.y + screen.height / 2;
  for (const row of ys) {
    for (const column of xs) {
      const across = column - width / 2;
      const depth = camera - (activeDisplay === 'inner' ? Math.abs(across) : across) * sine;
      const factor = scale * near / depth;
      const horizontal = across * cosine * factor;
      const vertical = (row - height / 2) * factor;
      const direction = turns >= 2 ? -1 : 1;
      points.push(
        centreX + direction * (turns % 2 ? -vertical : horizontal),
        centreY + direction * (turns % 2 ? horizontal : vertical),
      );
      depths.push(depth);
    }
  }
  return {
    ...pose, buttons: [], previewingOpening: false,
    screen: {
      xs, ys, depths, points, outline: screenOutline(width, height, shape),
      screenColStart: 1, screenColEnd: xs.length - 2, screenRowStart: 1, screenRowEnd: ys.length - 2,
      screenX: 0, screenY: 0, screenWidth: width, screenHeight: height, displayWidth: width, displayHeight: height,
    },
  };
}

export const ANDROID_FOLD_FRAGMENT_SHADER = `#version 300 es
precision highp float;
in vec2 v_uv;
uniform sampler2D u_video;
uniform vec2 u_size;
uniform vec4 u_insets;
uniform vec4 u_radii;
uniform vec4 u_details;
uniform float u_bend;
out vec4 fragColor;

float roundedBox(vec2 point, vec2 size, vec2 radii) {
  float radius = point.x < size.x * 0.5 ? radii.x : radii.y;
  vec2 delta = abs(point - size * 0.5) - size * 0.5 + radius;
  return length(max(delta, 0.0)) + min(max(delta.x, delta.y), 0.0) - radius;
}

void main() {
  vec2 point = v_uv * u_size;
  vec2 body = point + u_insets.xy;
  float outside = roundedBox(body, u_size + u_insets.xy + u_insets.zw, u_radii.zw);
  float screen = roundedBox(point, u_size, u_radii.xy);
  float aa = max(fwidth(outside), 0.01);
  float band = u_details.x;
  float rim = -outside / band;
  float shine = 0.57 + 0.24 * cos(rim * 5.0 - 0.8) + 0.16 * cos(12.0 * v_uv.y);
  vec3 glass = vec3(0.024, 0.026, 0.031);
  vec3 metal = vec3(0.88, 0.91, 0.96) * shine;
  vec3 color = mix(glass, metal, smoothstep(-band - aa, -band, outside));
  vec3 picture = texture(u_video, v_uv).rgb;
  if (u_details.y > 0.0) {
    float spine = body.x / u_details.y;
    if (spine < 1.0) color = vec3(0.32, 0.34, 0.37) * (0.9 + 0.6 * sin(spine * 5.7));
    float hole = length(point - vec2(u_size.x * 0.5, u_details.w)) - u_details.z;
    picture *= smoothstep(-aa, aa, hole);
  } else {
    float seam = v_uv.x - 0.5;
    float shade = exp(-abs(seam) * 90.0);
    float glint = exp(-abs(seam + 0.012) * 135.0);
    picture *= 1.0 - shade * (0.055 + 0.22 * u_bend) - step(0.0, seam) * 0.075 * u_bend;
    picture += glint * (0.016 + 0.075 * u_bend);
  }
  color = mix(picture, color, smoothstep(-aa, 0.0, screen));
  float alpha = 1.0 - smoothstep(-aa, 0.0, outside);
  fragColor = vec4(color * alpha, alpha);
}
`;
