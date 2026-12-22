import init, { SoftwareDecoder } from '../pkg/tether_h264_wasm.js';
import wasmUrl from '../pkg/tether_h264_wasm_bg.wasm?url';
import type { SoftwareReply, SoftwareSample } from './softwareVideo.ts';

const scope = globalThis as unknown as {
  onmessage: (event: MessageEvent<SoftwareSample>) => void;
  postMessage(message: SoftwareReply, transfer?: Transferable[]): void;
};

let decoder: SoftwareDecoder | undefined;
let colorSpace: PredefinedColorSpace = 'srgb';
scope.onmessage = async ({ data: { description, data, colorSpace: space } }) => {
  let unsupported = true;
  try {
    if (description) {
      await init({ module_or_path: wasmUrl });
      decoder?.free();
      decoder = new SoftwareDecoder(description);
      colorSpace = space ?? 'srgb';
    }
    if (!decoder) throw new Error('Missing video configuration.');
    unsupported = false;
    const rgba = decoder.decode(data);
    unsupported = true;
    if (!(rgba.buffer instanceof ArrayBuffer)) throw new Error('Invalid picture buffer.');
    const pixels = new Uint8ClampedArray(rgba.buffer, rgba.byteOffset, rgba.byteLength);
    const image = new ImageData(pixels, decoder.width, decoder.height, { colorSpace });
    const bitmap = await createImageBitmap(image);
    scope.postMessage({ bitmap, colorSpace }, [bitmap]);
  } catch {
    scope.postMessage({ error: 'Software H.264 decoding failed.', unsupported });
  }
};
