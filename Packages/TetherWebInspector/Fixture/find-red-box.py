"""Prints the bounding box of the pure red pixels in a PNG screenshot, in points.

    python3 -I find-red-box.py screenshot.png <scale>

The fixture pages paint their target element #ff0000, so this finds where it really is on screen,
to compare with what TetherWebInspector computes. Only the standard library is used."""
import struct
import sys
import zlib


def read_png(path):
    data = open(path, "rb").read()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "not a PNG"
    position, chunks, header = 8, [], None
    while position < len(data):
        length, kind = struct.unpack(">I4s", data[position:position + 8])
        body = data[position + 8:position + 8 + length]
        position += 12 + length
        if kind == b"IHDR":
            header = struct.unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            chunks.append(body)
    width, height, depth, color, _, _, interlace = header
    assert depth == 8 and color in (2, 6) and interlace == 0, "unsupported PNG layout"
    channels = 3 if color == 2 else 4
    raw = zlib.decompress(b"".join(chunks))
    stride = width * channels
    rows, previous, offset = [], bytearray(stride), 0
    for _ in range(height):
        kind, line = raw[offset], bytearray(raw[offset + 1:offset + 1 + stride])
        offset += 1 + stride
        for i in range(stride):
            left = line[i - channels] if i >= channels else 0
            up = previous[i]
            corner = previous[i - channels] if i >= channels else 0
            if kind == 1:
                line[i] = (line[i] + left) & 0xFF
            elif kind == 2:
                line[i] = (line[i] + up) & 0xFF
            elif kind == 3:
                line[i] = (line[i] + (left + up) // 2) & 0xFF
            elif kind == 4:
                p = left + up - corner
                pa, pb, pc = abs(p - left), abs(p - up), abs(p - corner)
                predictor = left if pa <= pb and pa <= pc else (up if pb <= pc else corner)
                line[i] = (line[i] + predictor) & 0xFF
        rows.append(line)
        previous = line
    return width, height, channels, rows


def main():
    path, scale = sys.argv[1], float(sys.argv[2])
    width, height, channels, rows = read_png(path)
    xs, ys = [], []
    for y in range(0, height):
        line = rows[y]
        for x in range(0, width):
            r, g, b = line[x * channels], line[x * channels + 1], line[x * channels + 2]
            # Loose: screenshots may be in Display P3, where sRGB red is about (234, 51, 35).
            if r > 200 and g < 90 and b < 90 and r - g > 140:
                xs.append(x)
                ys.append(y)
    if not xs:
        print("red box: none")
        return
    left, top, right, bottom = min(xs) / scale, min(ys) / scale, (max(xs) + 1) / scale, (max(ys) + 1) / scale
    print("red box: %.1f,%.1f %.1f×%.1f centre %.0f,%.0f" % (
        left, top, right - left, bottom - top, (left + right) / 2, (top + bottom) / 2))


main()
