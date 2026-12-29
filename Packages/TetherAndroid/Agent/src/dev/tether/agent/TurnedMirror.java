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
    private final TurnedPixels frame;
    private final ImageReader reader;
    private final ImageWriter writer;
    private final Main.MirrorSession mirror;

    TurnedMirror(Main.DisplayMetricsInfo info, int width, int height, Surface target)
            throws Exception {
        frame = new TurnedPixels(width, height, info.rotation);
        writer = ImageWriter.newInstance(target, 2, PixelFormat.RGBA_8888);
        reader = ImageReader.newInstance(frame.uprightWidth, frame.uprightHeight, PixelFormat.RGBA_8888, 3);
        thread.start();
        handler = new Handler(thread.getLooper());
        reader.setOnImageAvailableListener(ready -> pass(), handler);
        boolean started = false;
        try {
            mirror = Main.startMirror(info, frame.uprightWidth, frame.uprightHeight, reader.getSurface());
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
            Image.Plane from = picture.getPlanes()[0];
            if (!frame.read(pixels(from), from.getRowStride() / 4)) return;
            Image turned = writer.dequeueInputImage();
            try {
                Image.Plane to = turned.getPlanes()[0];
                frame.write(pixels(to), to.getRowStride() / 4);
                turned.setTimestamp(picture.getTimestamp());
                writer.queueInputImage(turned);
                frame.queued();
            } catch (RuntimeException failure) {
                turned.close();
                throw failure;
            }
        } catch (IllegalStateException gone) {
            // The encoder was let go meanwhile.
        }
    }

    private static IntBuffer pixels(Image.Plane plane) {
        ByteBuffer bytes = plane.getBuffer();
        return bytes.order(ByteOrder.nativeOrder()).asIntBuffer();
    }
}
