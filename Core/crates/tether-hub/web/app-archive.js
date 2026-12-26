'use strict';

// Xcode builds an .app, which is a folder, and a browser can only send files. This packs a
// dropped .app into a ZIP with that folder at its root, the form in which the hub takes an iOS app.
const appArchive = (() => {
  const table = Uint32Array.from({ length: 256 }, (_, index) => {
    let value = index;
    for (let bit = 0; bit < 8; bit++) value = value & 1 ? 0xedb88320 ^ (value >>> 1) : value >>> 1;
    return value;
  });

  function checksum(bytes, sum) {
    for (let index = 0; index < bytes.length; index++) sum = table[(sum ^ bytes[index]) & 255] ^ (sum >>> 8);
    return sum;
  }

  // A browser does not say which files may be executed, so the file's own first bytes decide:
  // Mach-O, a universal binary or a script.
  function executable(bytes) {
    if (bytes.length < 4) return false;
    const magic = new DataView(bytes.buffer, bytes.byteOffset).getUint32(0);
    return [0xcffaedfe, 0xcefaedfe, 0xcafebabe, 0xcafebabf].includes(magic) || magic >>> 16 === 0x2321;
  }

  async function files(folder, path, found) {
    found.push({ path: `${path}/`, file: null });
    const reader = folder.createReader();
    for (;;) {
      // The browser hands out a folder in parts, and an empty part ends it.
      const entries = await new Promise((resolve, reject) => reader.readEntries(resolve, reject));
      if (!entries.length) return found;
      for (const entry of entries) {
        if (entry.name === '.DS_Store') continue;
        const inside = `${path}/${entry.name}`;
        if (entry.isDirectory) await files(entry, inside, found);
        else found.push({ path: inside, file: await new Promise((resolve, reject) => entry.file(resolve, reject)) });
      }
    }
  }

  // The parts stay references to the files on disk, so a large app is not held in memory.
  async function pack(folder, tooLarge) {
    const found = await files(folder, folder.name, []);
    const size = found.reduce((sum, { file }) => sum + (file?.size ?? 0), 0);
    if (tooLarge(size)) return null;
    if (found.length > 0xfffe || size > 0xf0000000) throw new Error('This app is too large to pack.');
    const parts = [];
    const directory = [];
    let offset = 0;
    let directorySize = 0;
    for (const { path, file } of found) {
      let sum = 0xffffffff;
      let runs = !file;
      const length = file?.size ?? 0;
      for (let start = 0; start < length; start += 4194304) {
        const bytes = new Uint8Array(await file.slice(start, start + 4194304).arrayBuffer());
        if (!start) runs = executable(bytes);
        sum = checksum(bytes, sum);
      }
      const name = new TextEncoder().encode(path);
      // Version 2.0, UTF-8 names, stored as they are, 1 January 1980.
      const fields = new DataView(new ArrayBuffer(26));
      [20, 0x800, 0, 0, 0x21].forEach((value, index) => fields.setUint16(index * 2, value, true));
      [sum ^ 0xffffffff, length, length].forEach((value, index) => fields.setUint32(10 + index * 4, value, true));
      fields.setUint16(22, name.length, true);
      const local = new DataView(new ArrayBuffer(4));
      local.setUint32(0, 0x04034b50, true);
      parts.push(local.buffer, fields.buffer, name);
      if (file) parts.push(file);
      const central = new DataView(new ArrayBuffer(6));
      central.setUint32(0, 0x02014b50, true);
      central.setUint16(4, 0x314, true); // Made on Unix, so the permissions below count.
      const attributes = new DataView(new ArrayBuffer(14));
      attributes.setUint32(6, (((file ? 0o100000 : 0o040000) | (runs ? 0o755 : 0o644)) << 16) >>> 0, true);
      attributes.setUint32(10, offset, true);
      directory.push(central.buffer, fields.buffer, attributes.buffer, name);
      offset += 30 + name.length + length;
      directorySize += 46 + name.length;
    }
    const end = new DataView(new ArrayBuffer(22));
    end.setUint32(0, 0x06054b50, true);
    end.setUint16(8, found.length, true);
    end.setUint16(10, found.length, true);
    end.setUint32(12, directorySize, true);
    end.setUint32(16, offset, true);
    return new File([...parts, ...directory, end.buffer], `${folder.name}.zip`, { type: 'application/zip' });
  }

  return { pack };
})();
