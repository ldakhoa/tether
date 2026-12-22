// A device that is not showing its picture, drawn as the mirror would draw it but with a black
// screen, as `DevicePlaceholder` in the Mac app: the same body, at the same place and size as the
// mirror's for a screen of the same size, so the device does not move when its picture arrives.

import { useLayoutEffect, useRef, useState } from 'react';
import type { CSSProperties, ReactNode } from 'react';
import { deviceMetalProperties, placeholderLayout } from '../lib/frame.ts';
import type { Device, Rect, Size } from '../types.ts';

const box = (rect: Rect): CSSProperties => ({
  left: `${rect.x}px`,
  top: `${rect.y}px`,
  width: `${rect.width}px`,
  height: `${rect.height}px`,
});

const radius = (corners: readonly number[], inset = 0): string =>
  corners.map((value) => `${Math.max(0, value - inset)}px`).join(' ');

/** Draws `device` filling the space it is given, with `children` centred on its screen. */
export function DevicePlaceholder({
  device,
  showsFrame,
  standalone = true,
  children,
}: {
  device: Device;
  showsFrame: boolean;
  standalone?: boolean;
  children?: ReactNode;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const [view, setView] = useState<Size | null>(null);

  useLayoutEffect(() => {
    const element = ref.current;
    if (!element) return undefined;
    const measure = () => {
      const { clientWidth: width, clientHeight: height } = element;
      setView((prev) => (prev && prev.width === width && prev.height === height ? prev : { width, height }));
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const layout = view ? placeholderLayout(device, showsFrame, view.width, view.height, standalone) : null;
  const bodyCorners = layout ? layout.bodyCorners ?? [layout.bodyRadius] : [];
  return (
    <div
      ref={ref}
      className="device-placeholder"
      style={showsFrame ? deviceMetalProperties(device) as CSSProperties : undefined}
    >
      {layout && showsFrame && (
        <div
          className="device-body"
          aria-hidden="true"
          style={{
            ...box(layout.body),
            '--body-radius': radius(bodyCorners),
            '--glass-radius': radius(bodyCorners, layout.band),
            '--band': `${layout.band}px`,
          } as CSSProperties}
        >
          {layout.homeButton && (
            <div
              className="device-home-button"
              style={box({ ...layout.homeButton, x: layout.homeButton.x - layout.body.x, y: layout.homeButton.y - layout.body.y })}
            />
          )}
        </div>
      )}
      {layout && (
        <div
          className="screen"
          aria-hidden="true"
          style={{ ...box(layout.screen), borderRadius: radius(layout.screenCorners ?? [layout.screenRadius]) }}
        />
      )}
      {layout?.hinge && layout.hingeKind && (
        <div className="device-hinge" aria-hidden="true" data-kind={layout.hingeKind} style={box(layout.hinge)} />
      )}
      {layout?.cutout && layout.cutoutKind && (
        <div className="device-cutout" aria-hidden="true" data-kind={layout.cutoutKind} style={box(layout.cutout)} />
      )}
      {layout && (
        <div
          className="device-placeholder-content"
          style={{ ...box(layout.screen), '--screen-width': `${layout.screen.width}px` } as CSSProperties}
        >
          {children}
        </div>
      )}
    </div>
  );
}
