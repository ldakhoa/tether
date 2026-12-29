package dev.tether.agent;

import android.media.MediaCodec;
import android.os.Bundle;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Surface;
import java.io.BufferedOutputStream;
import java.io.DataOutputStream;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * The screen as H.264 over the adb stream that launched it, for a host that shows an emulator to
 * somebody. Unlike the mirror of {@link Main} the picture is always sent as the screen is built:
 * while the device is turned, {@link TurnedMirror} turns its picture back.
 *
 * Out, big-endian: S, width, height and quarter turns of the device (each four bytes) whenever the
 * pictures that follow have a new shape; P, one byte (1 for a key picture), the length and one
 * whole picture in Annex B, a key picture with its parameter sets in front; N when this device has
 * no encoder, as the last message. In: K asks for a key picture. The end of the input ends the
 * process, so nothing stays behind when the host goes away.
 */
public final class LiveScreen {
    private static final int LONGEST_SIDE = 1280;
    private static final int BITRATE = 4_000_000;
    /** How long an encoder may take over a key picture; one that gets no new picture makes none. */
    private static final long KEY_LIMIT_MS = 250;
    private static final long GEOMETRY_CHECK_MS = 200;

    private static final AtomicBoolean keyWanted = new AtomicBoolean();

    private LiveScreen() {
    }

    public static void main(String[] args) {
        int code = 1;
        try {
            Looper.prepareMainLooper();
            DataOutputStream out = new DataOutputStream(
                    new BufferedOutputStream(new FileOutputStream(FileDescriptor.out), 131072));
            // Whatever a system class prints must not end up between the pictures.
            System.setOut(System.err);
            Thread input = new Thread(LiveScreen::follow, "host");
            input.setDaemon(true);
            input.start();
            while (stream(out)) {
                // The next round has the new shape, or begins with the key picture asked for.
            }
            code = 0;
        } catch (Throwable failure) {
            failure.printStackTrace(System.err);
        }
        System.exit(code);
    }

    private static void follow() {
        try {
            for (int command = System.in.read(); command >= 0; command = System.in.read()) {
                if (command == 'K') keyWanted.set(true);
            }
        } catch (IOException gone) {
            // The same as its end.
        }
        System.exit(0);
    }

    /** One encoder's pictures. Says whether another is to go on. */
    private static boolean stream(DataOutputStream out) throws Exception {
        Main.DisplayMetricsInfo info = Main.queryDisplayInfo(0);
        boolean sideways = info.rotation % 2 != 0;
        int[] size = Main.computeVideoSize(
                sideways ? info.logicalHeight : info.logicalWidth,
                sideways ? info.logicalWidth : info.logicalHeight,
                LONGEST_SIDE);
        MediaCodec codec;
        try {
            // A still Fleet screen stays quiet. A key request can restart the encoder below.
            codec = Main.createEncoder(size[0], size[1], BITRATE, false);
        } catch (IOException none) {
            out.writeByte('N');
            out.flush();
            return false;
        }
        Surface surface = null;
        Main.MirrorSession mirror = null;
        try {
            surface = codec.createInputSurface();
            codec.start();
            mirror = info.rotation == 0
                    ? Main.startMirror(info, size[0], size[1], surface)
                    : new TurnedMirror(info, size[0], size[1], surface);
            out.writeByte('S');
            out.writeInt(size[0]);
            out.writeInt(size[1]);
            out.writeInt(info.rotation);
            // This encoder begins with a key picture.
            keyWanted.set(false);
            send(codec, info, out);
            return true;
        } finally {
            if (mirror != null) mirror.close();
            try {
                codec.stop();
            } catch (IllegalStateException broken) {
                // It is let go below all the same.
            }
            codec.release();
            if (surface != null) surface.release();
        }
    }

    /** Sends pictures until the device was turned or a key picture needs a new encoder. */
    private static void send(MediaCodec codec, Main.DisplayMetricsInfo info, DataOutputStream out)
            throws Exception {
        MediaCodec.BufferInfo buffer = new MediaCodec.BufferInfo();
        byte[] sets = new byte[0];
        long checked = SystemClock.uptimeMillis();
        long keyLimit = 0;
        while (true) {
            int index = codec.dequeueOutputBuffer(buffer, 50_000);
            if (index >= 0) {
                byte[] data = new byte[buffer.size];
                ByteBuffer encoded = codec.getOutputBuffer(index);
                if (encoded != null) {
                    encoded.position(buffer.offset);
                    encoded.get(data);
                }
                codec.releaseOutputBuffer(index, false);
                if ((buffer.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0) {
                    sets = data;
                } else if (data.length > 0) {
                    boolean key = (buffer.flags & MediaCodec.BUFFER_FLAG_KEY_FRAME) != 0;
                    if (key) keyLimit = 0;
                    out.writeByte('P');
                    out.writeByte(key ? 1 : 0);
                    out.writeInt(data.length + (key ? sets.length : 0));
                    if (key) out.write(sets);
                    out.write(data);
                    out.flush();
                }
            }
            long now = SystemClock.uptimeMillis();
            if (keyWanted.getAndSet(false) && keyLimit == 0) {
                Bundle wish = new Bundle();
                wish.putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0);
                codec.setParameters(wish);
                keyLimit = now + KEY_LIMIT_MS;
            }
            if (keyLimit != 0 && now >= keyLimit) return;
            if (now - checked >= GEOMETRY_CHECK_MS) {
                checked = now;
                if (!info.sameGeometry(Main.queryDisplayInfo(0))) return;
            }
        }
    }
}
