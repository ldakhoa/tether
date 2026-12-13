// The buttons on the sides of the drawn device. A click presses one; where the device can hold a
// button, holding the mouse down and letting go holds it for as long, as in Tether's Mac window.

import { useRef, useState, useSyncExternalStore } from 'react';
import type { MouseEvent, PointerEvent } from 'react';
import type { Device, HardwareButton } from '../types.ts';
import type { LiveStore } from '../lib/liveStore.ts';
import { buttonName, frameClick, supportsButton } from '../lib/frameButtons.ts';
import type { PlacedButton } from '../lib/frameButtons.ts';
import { MacTooltip } from '../ui/MacTooltip.tsx';

/** How far outside a button the pointer may be let go and still count, in CSS pixels. */
const SLOP = 8;

export interface SideButtonsProps {
  store: LiveStore<PlacedButton[]>;
  device: Device | null;
  /** The device can have its buttons held, and the host takes the call that holds one. */
  canHold: boolean;
  canMute: boolean;
  muted: boolean;
  onPress: (button: HardwareButton) => void;
  onHold: (button: HardwareButton, ms: number) => void;
  onToggleMute: () => void;
}

export function SideButtons({ store, device, canHold, canMute, muted, onPress, onHold, onToggleMute }: SideButtonsProps) {
  const buttons = useSyncExternalStore(store.subscribe, store.getSnapshot);
  if (!device) return null;
  const offered = buttons.filter(({ control }) => (control === 'mute' ? canMute : supportsButton(device, control)));
  return offered.map((button) => (
    <SideButton
      key={button.control}
      button={button}
      name={buttonName(button.control, device, muted)}
      canHold={canHold}
      onClicked={(click) => {
        if (button.control === 'mute') onToggleMute();
        else if (click.type === 'hold') onHold(button.control, click.ms);
        else onPress(button.control);
      }}
    />
  ));
}

function SideButton({ button, name, canHold, onClicked }: {
  button: PlacedButton;
  name: string;
  canHold: boolean;
  onClicked: (click: ReturnType<typeof frameClick>) => void;
}) {
  const downAt = useRef<number | null>(null);
  const [pressed, setPressed] = useState(false);
  const holds = button.holds && canHold;

  function release(event: PointerEvent<HTMLButtonElement>) {
    const started = downAt.current;
    downAt.current = null;
    setPressed(false);
    if (started === null) return;
    // Sliding off the button before letting go takes the click back.
    const bounds = event.currentTarget.getBoundingClientRect();
    if (event.clientX < bounds.left - SLOP || event.clientX > bounds.right + SLOP
      || event.clientY < bounds.top - SLOP || event.clientY > bounds.bottom + SLOP) return;
    onClicked(frameClick(button, performance.now() - started, canHold));
  }

  return (
    <MacTooltip label={holds ? `${name} (hold, then let go, to hold it)` : name} side={button.edge}>
      <button
        type="button"
        className="side-button"
        data-control={button.control}
        data-edge={button.edge}
        data-pressed={pressed || undefined}
        aria-label={name}
        style={{
          left: button.rect.x,
          top: button.rect.y,
          width: button.rect.width,
          height: button.rect.height,
        }}
        onPointerDown={(event) => {
          if (event.button !== 0) return;
          // The keyboard stays where it was: pressing the side of a phone moves no cursor.
          event.preventDefault();
          event.currentTarget.setPointerCapture(event.pointerId);
          downAt.current = performance.now();
          setPressed(true);
        }}
        onPointerUp={release}
        onPointerCancel={() => {
          downAt.current = null;
          setPressed(false);
        }}
        // Space or Return on the focused button: a click that no pointer made.
        onClick={(event: MouseEvent) => {
          if (event.detail === 0) onClicked({ type: 'press' });
        }}
      />
    </MacTooltip>
  );
}
