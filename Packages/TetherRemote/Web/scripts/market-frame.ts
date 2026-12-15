// Runs in the page. Decode the quote and action clocks, then cross-check the marker against
// the actual chart, selection and scrolling coin icons. All coordinates match CryptoBenchmark.
export function marketFrame(ctx: CanvasRenderingContext2D, line: Uint8ClampedArray, pointHeight: number) {
  const { width: w, height: h } = ctx.canvas;
  function bits(start: number, length: number) {
    let value = 0;
    for (let i = 0; i < length; ++i) {
      const x = Math.floor(w * (0.05 + (start + i + 0.5) * 0.9 / 64));
      if (line[x * 4 + 1] > 96) value += 2 ** i;
    }
    return value;
  }
  const quote = bits(0, 24), event = bits(24, 24), action = bits(48, 5), offset = bits(53, 11);
  const chart = ctx.getImageData(0, Math.floor(h * 0.2), w, Math.floor(h * 0.16));
  const tops = [2, 7, 12, 17, 22].map(i => {
    const x = Math.floor(w * (0.05 + (i + 0.5) * 0.9 / 24));
    for (let y = 0; y < chart.height; ++y) {
      const n = (y * w + x) * 4;
      if (chart.data[n] > 165 || chart.data[n + 1] > 150) return y;
    }
    return -1;
  });
  // Look for the top of a circular badge at the expected phase of the moving list.
  // The scan is left of the letter in the badge. RGB maxima work for every badge hue.
  const scale = h / pointHeight;
  const row = pointHeight * 0.082;
  const y = (0.48 * pointHeight + (Math.ceil(offset / row) + 0.5) * row - offset - 14) * scale;
  const badge = ctx.getImageData(Math.floor(w * 0.067), Math.round(y) - 9, 1, 19).data;
  const bright = (p: number) => Math.max(badge[p], badge[p + 1], badge[p + 2]) > 135;
  const aligned = !bright(0) && bright(18 * 4);
  let selected = false;
  if (action >= 21 && action <= 24) {
    const x = Math.floor(w * (0.1 + (action - 21) * 0.225));
    selected = ctx.getImageData(x, Math.floor(h * 0.39), 1, 1).data[1] > 150;
  } else if (action > 0 && action <= 20) {
    const cy = (0.48 * pointHeight + (action - 0.5) * row - offset) * scale;
    selected = cy > h * 0.48 && cy < h * 0.97 && ctx.getImageData(Math.floor(w * 0.02), Math.floor(cy), 1, 1).data[2] > 38;
  }
  return { quote, event, action, offset, aligned, selected, tops };
}
