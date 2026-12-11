// Connect a Device: what the stage shows when no device is chosen, after the Mac's
// ConnectDeviceView. The puppeteer from the app icon hovers over the outline of a phone that is not
// there yet, its loose strings swinging and the sparkles around it twinkling.
//
// The two images are copies of the Mac's `EmptyStateSlot` and `EmptyStateRig`, drawn by
// `Tools/make-icon.swift --empty-state`; copy them again when that script changes. The strings and
// sparkles are drawn here at the places the script leaves for them, and move with CSS animations
// (`.connect-illustration` in style.css) that stop when the system asks for reduced motion.

import rig1x from '../images/empty-state-rig.png';
import rig2x from '../images/empty-state-rig@2x.png';
import slot1x from '../images/empty-state-slot.png';
import slot2x from '../images/empty-state-slot@2x.png';
import type { StageMessage } from '../types.ts';

/** Where the strings leave the bar, in the images' 240 × 302 points. */
const BAR_Y = 106.3;

/** The loose strings: where each leaves the bar and how long it hangs. How each swings is in CSS. */
const STRANDS = [
  { x: 58.3, length: 80.9 },
  { x: 120, length: 35 },
  { x: 181.7, length: 67.9 },
] as const;

/** The sparkles' centres and radii. Their colours and how each twinkles are in CSS. */
const SPARKLES = [
  { x: 21.9, y: 83, radius: 7.5 },
  { x: 221.5, y: 90.5, radius: 6.5 },
  { x: 26.7, y: 259.2, radius: 4.8 },
  { x: 218.1, y: 269.5, radius: 5.5 },
] as const;

/** A four-pointed star with pinched sides, as on the app icon. */
function sparklePath(x: number, y: number, radius: number): string {
  const k = radius * 0.18;
  const n = (value: number) => Number(value.toFixed(2));
  return [
    `M ${n(x)} ${n(y - radius)}`,
    `Q ${n(x + k)} ${n(y - k)} ${n(x + radius)} ${n(y)}`,
    `Q ${n(x + k)} ${n(y + k)} ${n(x)} ${n(y + radius)}`,
    `Q ${n(x - k)} ${n(y + k)} ${n(x - radius)} ${n(y)}`,
    `Q ${n(x - k)} ${n(y - k)} ${n(x)} ${n(y - radius)}`,
    'Z',
  ].join(' ');
}

function ConnectIllustration() {
  return (
    <div className="connect-illustration" aria-hidden="true">
      <img src={slot1x} srcSet={`${slot1x} 1x, ${slot2x} 2x`} width={240} height={302} alt="" draggable={false} />
      <svg className="connect-sparkles" viewBox="0 0 240 302" width={240} height={302}>
        {SPARKLES.map((sparkle, index) => (
          <path key={index} className="connect-sparkle" d={sparklePath(sparkle.x, sparkle.y, sparkle.radius)} />
        ))}
      </svg>
      <div className="connect-rig">
        <svg viewBox="0 0 240 302" width={240} height={302}>
          {STRANDS.map((strand, index) => (
            <g key={index} className="connect-strand">
              <line className="connect-thread" x1={strand.x} y1={BAR_Y} x2={strand.x} y2={BAR_Y + strand.length} />
              <circle className="connect-knot" cx={strand.x} cy={BAR_Y + strand.length} r={3.75} />
            </g>
          ))}
        </svg>
        <img src={rig1x} srcSet={`${rig1x} 1x, ${rig2x} 2x`} width={240} height={302} alt="" draggable={false} />
      </div>
    </div>
  );
}

/** The illustration with the message's title and text (`CONNECT_DEVICE` in lib/selection.ts). */
export function ConnectDevice({ message }: { message: StageMessage }) {
  return (
    <div id="stage-message" className="connect-device" role="status" hidden={!message.visible}>
      <ConnectIllustration />
      <div className="flex flex-col items-center gap-1.5">
        <h3 id="stage-title" className="text-[17px] font-semibold text-primary">{message.title}</h3>
        <p id="stage-text" className="text-[13px] leading-snug text-secondary whitespace-pre-line">
          {message.text}
        </p>
      </div>
    </div>
  );
}
