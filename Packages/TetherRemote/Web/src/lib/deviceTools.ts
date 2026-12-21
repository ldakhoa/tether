// Use the single-device pane after the sidebar and inspector have taken their
// space. The stage starts below any session or build banners and ends exactly
// at the top of the toolbar, which is the containing block for the capsule.
export function deviceToolPosition(
  room: { width: number; height: number; stageHeight: number },
  screenWidth: number | undefined,
  showsFrame: boolean,
  bodyWidth?: number,
): { bottom: string; left: string } | null {
  if (room.width < 740 || room.height < 480 || room.stageHeight < 180) return null;
  // Leave space for the bezel and hardware buttons. When zoomed, stop
  // inside the 64px gutter so the tools never scroll out of the pane.
  const limit = room.width - 52;
  const bezel = showsFrame && screenWidth ? (bodyWidth ? (bodyWidth - screenWidth) / 2 : 22) : 0;
  const beside = screenWidth ? (room.width + screenWidth) / 2 + bezel + 18 : limit;
  return { bottom: `calc(100% + ${room.stageHeight / 2}px)`, left: `${Math.min(limit, beside)}px` };
}
