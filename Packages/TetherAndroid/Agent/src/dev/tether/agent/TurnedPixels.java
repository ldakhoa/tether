package dev.tether.agent;

import java.nio.IntBuffer;

/** One upright RGBA picture and a row shared by comparison and rotation. Strides are in pixels. */
final class TurnedPixels {
    final int uprightWidth;
    final int uprightHeight;
    private final int width;
    private final int height;
    private final int rotation;
    private final int[] upright;
    private final int[] row;
    private boolean delivered;

    TurnedPixels(int width, int height, int rotation) {
        this.width = width;
        this.height = height;
        this.rotation = rotation;
        boolean sideways = rotation % 2 != 0;
        uprightWidth = sideways ? height : width;
        uprightHeight = sideways ? width : height;
        upright = new int[width * height];
        row = new int[Math.max(uprightWidth, width)];
    }

    /** A new timestamp can still show the same pixels. Ignore any padding between rows. */
    boolean read(IntBuffer source, int stride) {
        for (int y = 0; y < uprightHeight; y++) {
            int offset = y * uprightWidth;
            source.position(y * stride);
            if (!delivered) {
                source.get(upright, offset, uprightWidth);
                continue;
            }
            source.get(row, 0, uprightWidth);
            for (int x = 0; x < uprightWidth; x++) {
                if (row[x] != upright[offset + x]) {
                    // The rows before this one already match. Copy the rest directly.
                    delivered = false;
                    System.arraycopy(row, 0, upright, offset, uprightWidth);
                    break;
                }
            }
        }
        return !delivered;
    }

    void write(IntBuffer target, int stride) {
        for (int y = 0; y < height; y++) {
            turn(y);
            target.position(y * stride);
            target.put(row, 0, width);
        }
    }

    /** Only a successful queue can suppress the next picture. */
    void queued() {
        delivered = true;
    }

    /**
     * Row {@code y} of the picture as the screen is built, {@code width} by {@code height}. Android
     * draws a display with rotation 1 a quarter turn clockwise on its panel.
     */
    private void turn(int y) {
        int start;
        int step;
        switch (rotation) {
            case 1:
                start = (width - 1) * height + y;
                step = -height;
                break;
            case 2:
                start = (height - y) * width - 1;
                step = -1;
                break;
            case 3:
                start = height - 1 - y;
                step = height;
                break;
            default:
                start = y * width;
                step = 1;
        }
        for (int x = 0, at = start; x < width; x++, at += step) row[x] = upright[at];
    }
}
