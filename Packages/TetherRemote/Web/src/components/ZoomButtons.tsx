import { MacTooltip } from '../ui/MacTooltip.tsx';
import { Icon } from './Icon.tsx';

export interface ZoomControlsState {
  mode: 'fit' | number;
  canZoomIn: boolean;
  canZoomOut: boolean;
}

export function ZoomButtons({ canZoom, zoom, onZoomOut, onZoomFit, onZoomActual, onZoomIn }: {
  canZoom: boolean;
  zoom: ZoomControlsState;
  onZoomOut: () => void;
  onZoomFit: () => void;
  onZoomActual: () => void;
  onZoomIn: () => void;
}) {
  return (
    <>
      <MacTooltip label="Zoom Out" shortcut="⌘−">
        <button
          id="button-zoom-out"
          type="button"
          className="capsule-button"
          aria-label="Zoom Out"
          disabled={!canZoom || !zoom.canZoomOut}
          onClick={onZoomOut}
        >
          <Icon name="zoom-out" className="icon w-4 h-4" />
        </button>
      </MacTooltip>
      <MacTooltip label="Zoom to Fit" shortcut="⌘0">
        <button
          id="button-zoom-fit"
          type="button"
          className="capsule-button"
          aria-label="Zoom to Fit"
          aria-pressed={zoom.mode === 'fit'}
          disabled={!canZoom}
          onClick={onZoomFit}
        >
          <Icon name="zoom-fit" className="icon w-4 h-4" />
        </button>
      </MacTooltip>
      <MacTooltip label="Actual Size" shortcut="⌘1">
        <button
          id="button-zoom-actual"
          type="button"
          className="capsule-button"
          aria-label="Actual Size"
          aria-pressed={zoom.mode === 1}
          disabled={!canZoom}
          onClick={onZoomActual}
        >
          <Icon name="zoom-actual" className="icon w-4 h-4" />
        </button>
      </MacTooltip>
      <MacTooltip label="Zoom In" shortcut="⌘+">
        <button
          id="button-zoom-in"
          type="button"
          className="capsule-button"
          aria-label="Zoom In"
          disabled={!canZoom || !zoom.canZoomIn}
          onClick={onZoomIn}
        >
          <Icon name="zoom-in" className="icon w-4 h-4" />
        </button>
      </MacTooltip>
    </>
  );
}
