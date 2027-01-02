// Crisp Lucide icons for standard macOS-style UI symbols + custom Tether SVG sprite
// (referenced via <use href> for device/foldable glyphs so CSP & bundled SVG checks hold).

import {
  BatteryMedium,
  ChevronLeft,
  Circle,
  CircleDotDashed,
  CodeXml,
  Contrast,
  Crosshair,
  Ellipsis,
  FileText,
  GalleryThumbnails,
  Gauge,
  Globe,
  Info,
  Keyboard,
  Link2,
  Mic,
  Layers,
  LayoutGrid,
  Navigation,
  Network,
  Palette,
  PanelLeft,
  PanelRight,
  PencilLine,
  Phone,
  Plane,
  Plug,
  RefreshCw,
  Ruler,
  Search,
  Signal,
  SlidersHorizontal,
  Smartphone,
  Sparkle,
  Timer,
  Square,
  SquareDashed,
  Type,
  Volume1,
  Volume2,
  VolumeX,
  Zap,
  ZoomIn,
  ZoomOut,
} from 'lucide-react';
import type { ComponentType } from 'react';
import iconsUrl from '../icons.svg';

interface LucideProps {
  className?: string;
  strokeWidth?: number;
  'aria-hidden'?: boolean;
}

const LUCIDE_MAP: Record<string, ComponentType<LucideProps>> = {
  sidebar: PanelLeft,
  inspector: PanelRight,
  refresh: RefreshCw,
  magnifier: Search,
  scope: Crosshair,
  'zoom-out': ZoomOut,
  'zoom-in': ZoomIn,
  ellipsis: Ellipsis,
  sliders: SlidersHorizontal,
  info: Info,
  keyboard: Keyboard,
  airplane: Plane,
  link: Link2,
  microphone: Mic,
  ruler: Ruler,
  back: ChevronLeft,
  'android-home': Circle,
  'android-recents': Square,
  'android-frame': Smartphone,
  apps: LayoutGrid,
  previews: GalleryThumbnails,
  code: CodeXml,
  document: FileText,
  bolt: Zap,
  appearance: Contrast,
  'color-filter': Palette,
  'text-size': Type,
  motion: CircleDotDashed,
  sparkle: Sparkle,
  borders: SquareDashed,
  transparency: Layers,
  'slow-anim': Gauge,
  location: Navigation,
  speaker: Volume2,
  'speaker-waiting': Volume1,
  'speaker-off': VolumeX,
  battery: BatteryMedium,
  plug: Plug,
  phone: Phone,
  timer: Timer,
  globe: Globe,
  network: Network,
  'status-bar': Signal,
  review: PencilLine,
};

export function Icon({ name, className = 'icon' }: { name: string; className?: string }) {
  const LucideIcon = LUCIDE_MAP[name];
  if (LucideIcon) {
    return <LucideIcon className={className} strokeWidth={1.75} aria-hidden />;
  }
  return (
    <svg className={className} aria-hidden="true">
      <use href={`${iconsUrl}#${name}`} />
    </svg>
  );
}
