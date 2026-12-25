package dev.tether.agent;

import android.graphics.PixelFormat;
import android.media.Image;
import android.media.ImageReader;
import android.media.ImageWriter;
import android.os.Handler;
import android.os.HandlerThread;
import android.view.Surface;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.IntBuffer;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

/**
 * Mirrors a turned display onto a surface that has the size of the screen as it is built. The
 * mirror shows what is upright for the person, so each picture is turned back on the way.
 *
 * The processor turns it and not OpenGL: on an emulator that draws with Lavapipe, what OpenGL
 * draws onto the surface of an encoder that runs in software never reaches the encoder, which
 * then sends whatever was in the buffer before.
 */
final class TurnedMirror implements Main.MirrorSession {
    private final HandlerThread thread = new HandlerThread("turned");
    private final Handler handler;
    private final int rotation;
    private final int width;
    private final int height;
    private final int uprightWidth;
    /** The upright picture, and one row of the turned one. */
    private final int[] upright;
    private final int[] row;
    private final ImageReader reader;
    private final ImageWriter writer;
    private final Main.MirrorSession mirror;

    TurnedMirror(Main.DisplayMetricsInfo info, int width, int height, Surface target)
            throws Exception {
        this.rotation = info.rotation;
        this.width = width;
        this.height = height;
        boolean sideways = rotation % 2 != 0;
        uprightWidth = sideways ? height : width;
        int uprightHeight = sideways ? width : height;
        upright = new int[width * height];
        row = new int[width];
        writer = ImageWriter.newInstance(target, 2, PixelFormat.RGBA_8888);
        reader = ImageReader.newInstance(uprightWidth, uprightHeight, PixelFormat.RGBA_8888, 3);
        thread.start();
        handler = new Handler(thread.getLooper());
        reader.setOnImageAvailableListener(ready -> pass(), handler);
        boolean started = false;
        try {
            mirror = Main.startMirror(info, uprightWidth, uprightHeight, reader.getSurface());
            started = true;
        } finally {
            if (!started) release();
        }
    }

    @Override
    public void close() {
        mirror.close();
        release();
    }

    /** Lets go of the pictures on the thread that uses them, so that none is under way. */
    private void release() {
        CountDownLatch done = new CountDownLatch(1);
        handler.post(() -> {
            reader.setOnImageAvailableListener(null, null);
            reader.close();
            writer.close();
            done.countDown();
        });
        thread.quitSafely();
        try {
            // A thread that is stuck ends with the process.
            done.await(5, TimeUnit.SECONDS);
        } catch (InterruptedException stopped) {
            Thread.currentThread().interrupt();
        }
    }

    private void pass() {
        try (Image picture = reader.acquireLatestImage()) {
            if (picture == null) return;
            Image turned = writer.dequeueInputImage();
            Image.Plane from = picture.getPlanes()[0];
            IntBuffer pixels = pixels(from);
            for (int y = 0; y < upright.length / uprightWidth; y++) {
                pixels.position(y * (from.getRowStride() / 4));
                pixels.get(upright, y * uprightWidth, uprightWidth);
            }
            Image.Plane to = turned.getPlanes()[0];
            IntBuffer target = pixels(to);
            for (int y = 0; y < height; y++) {
                turn(upright, row, y, width, height, rotation);
                target.position(y * (to.getRowStride() / 4));
                target.put(row);
            }
            turned.setTimestamp(picture.getTimestamp());
            writer.queueInputImage(turned);
        } catch (IllegalStateException gone) {
            // The encoder was let go meanwhile.
        }
    }

    private static IntBuffer pixels(Image.Plane plane) {
        ByteBuffer bytes = plane.getBuffer();
        return bytes.order(ByteOrder.nativeOrder()).asIntBuffer();
    }

    /**
     * Row {@code y} of the picture as the screen is built, {@code width} by {@code height}. Android
     * draws a display with rotation 1 a quarter turn clockwise on its panel.
     */
    static void turn(int[] upright, int[] row, int y, int width, int height, int rotation) {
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
