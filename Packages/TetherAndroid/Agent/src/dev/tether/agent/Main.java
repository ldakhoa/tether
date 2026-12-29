package dev.tether.agent;

import android.content.ClipData;
import android.graphics.Rect;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.net.LocalServerSocket;
import android.net.LocalSocket;
import android.os.Build;
import android.os.IBinder;
import android.os.Looper;
import android.os.SystemClock;
import android.util.Base64;
import android.view.InputDevice;
import android.view.InputEvent;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.Surface;

import java.io.BufferedInputStream;
import java.io.BufferedOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.EOFException;
import java.io.IOException;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Lightweight on-device mirroring and input server for Tether.
 *
 * Launched over adb shell via {@code CLASSPATH=... app_process / dev.tether.agent.Main <socket>}.
 * Accepts two sequential connections on {@code localabstract:<socket>}:
 *   1. Video stream: emits display configuration headers (type 1) and Annex-B H.264 frames (type 2).
 *   2. Control stream: receives binary multi-touch, key, text and wake events and injects them
 *      through Android's InputManager.
 *
 * Reconfigures the virtual display and hardware H.264 encoder automatically whenever the device
 * rotates or a foldable switches between its cover and inner displays.
 */
public final class Main {
    private static final int PACKET_DISPLAY_CONFIG = 1;
    private static final int PACKET_VIDEO_FRAME = 2;

    private static final int FLAG_CODEC_CONFIG = 1;
    private static final int FLAG_KEY_FRAME = 2;

    private static final int CTRL_TOUCH = 1;
    private static final int CTRL_KEY = 2;
    private static final int CTRL_TEXT = 3;
    private static final int CTRL_WAKE = 4;

    private static final int TOUCH_BEGAN = 0;
    private static final int TOUCH_MOVED = 1;
    private static final int TOUCH_ENDED = 2;
    private static final int TOUCH_CANCELLED = 3;

    private static final int DEFAULT_BITRATE = 8_000_000;
    private static final int DEFAULT_FPS = 60;
    private static final int MAX_DIMENSION = 1920;

    private static final AtomicBoolean running = new AtomicBoolean(true);

    public static void main(String[] args) {
        if (args.length >= 3 && "--set-volume".equals(args[0])) {
            try {
                int stream = parseInt(args[1], 3);
                int index = parseInt(args[2], 0);
                setStreamVolume(stream, index);
                System.exit(0);
            } catch (Throwable t) {
                t.printStackTrace(System.err);
                System.exit(1);
            }
        }
        if (args.length >= 2 && "--paste-text".equals(args[0])) {
            try {
                byte[] decoded = Base64.decode(args[1], Base64.DEFAULT);
                String text = new String(decoded, StandardCharsets.UTF_8);
                InputInjector injector = new InputInjector();
                injectUnicodeText(injector, text);
                System.exit(0);
            } catch (Throwable t) {
                t.printStackTrace(System.err);
                System.exit(1);
            }
        }
        if (args.length >= 2 && "--set-clipboard".equals(args[0])) {
            try {
                byte[] decoded = Base64.decode(args[1], Base64.DEFAULT);
                setClipboardText(new String(decoded, StandardCharsets.UTF_8));
                System.exit(0);
            } catch (Throwable t) {
                t.printStackTrace(System.err);
                System.exit(1);
            }
        }
        if (args.length >= 1 && "--get-clipboard".equals(args[0])) {
            // Prints "text:" and the text in Base64, or "empty" when the clipboard holds no text,
            // so the Mac can tell an empty clipboard from an empty string.
            try {
                String text = getClipboardText();
                if (text == null) {
                    System.out.println("empty");
                } else {
                    byte[] bytes = text.getBytes(StandardCharsets.UTF_8);
                    System.out.println("text:" + Base64.encodeToString(bytes, Base64.NO_WRAP));
                }
                System.exit(0);
            } catch (Throwable t) {
                t.printStackTrace(System.err);
                System.exit(1);
            }
        }
        if (args.length < 1 || args[0].isEmpty()) {
            System.err.println("usage: dev.tether.agent.Main <socket-name> [display-id]");
            System.exit(2);
        }
        String socketName = args[0];
        int displayId = args.length >= 2 ? parseInt(args[1], 0) : 0;

        try {
            Looper.prepareMainLooper();
        } catch (Throwable ignored) {
            // Already prepared on some builds.
        }

        try (LocalServerSocket server = new LocalServerSocket(socketName)) {
            System.out.println("READY");
            System.out.flush();

            LocalSocket videoSocket = server.accept();
            LocalSocket controlSocket = server.accept();

            Thread controlThread = new Thread(() -> runControlLoop(controlSocket), "tether-control");
            controlThread.setDaemon(true);
            controlThread.start();

            runVideoLoop(videoSocket, displayId);

            running.set(false);
            closeQuietly(controlSocket);
            closeQuietly(videoSocket);
        } catch (Throwable t) {
            System.err.println("tether-agent error: " + t);
            t.printStackTrace(System.err);
            System.exit(1);
        }
    }

    private static int parseInt(String text, int fallback) {
        try {
            return Integer.parseInt(text);
        } catch (NumberFormatException e) {
            return fallback;
        }
    }

    private static void closeQuietly(LocalSocket socket) {
        if (socket == null) return;
        try {
            socket.shutdownInput();
        } catch (Throwable ignored) {
        }
        try {
            socket.shutdownOutput();
        } catch (Throwable ignored) {
        }
        try {
            socket.close();
        } catch (Throwable ignored) {
        }
    }

    // MARK: Display metadata

    static final class DisplayMetricsInfo {
        final int displayId;
        final int logicalWidth;
        final int logicalHeight;
        final int densityDpi;
        final int rotation;
        final int layerStack;

        DisplayMetricsInfo(int displayId, int logicalWidth, int logicalHeight, int densityDpi, int rotation, int layerStack) {
            this.displayId = displayId;
            this.logicalWidth = logicalWidth;
            this.logicalHeight = logicalHeight;
            this.densityDpi = densityDpi;
            this.rotation = rotation;
            this.layerStack = layerStack;
        }

        boolean sameGeometry(DisplayMetricsInfo other) {
            return other != null
                    && logicalWidth == other.logicalWidth
                    && logicalHeight == other.logicalHeight
                    && rotation == other.rotation
                    && layerStack == other.layerStack;
        }
    }

    static DisplayMetricsInfo queryDisplayInfo(int displayId) throws Exception {
        Class<?> dmgClass = Class.forName("android.hardware.display.DisplayManagerGlobal");
        Object dmg = dmgClass.getMethod("getInstance").invoke(null);
        Object info = dmgClass.getMethod("getDisplayInfo", int.class).invoke(dmg, displayId);
        if (info == null) {
            throw new IllegalStateException("No DisplayInfo for display " + displayId);
        }
        Class<?> infoClass = info.getClass();
        int width = getIntField(infoClass, info, "logicalWidth", 0);
        int height = getIntField(infoClass, info, "logicalHeight", 0);
        int density = getIntField(infoClass, info, "logicalDensityDpi", 320);
        int rotation = getIntField(infoClass, info, "rotation", 0);
        int layerStack = getIntField(infoClass, info, "layerStack", 0);
        if (width <= 0 || height <= 0) {
            throw new IllegalStateException("Invalid display dimensions " + width + "x" + height);
        }
        return new DisplayMetricsInfo(displayId, width, height, density, rotation, layerStack);
    }

    private static int getIntField(Class<?> cls, Object target, String name, int fallback) {
        try {
            Field field = cls.getField(name);
            return field.getInt(target);
        } catch (Throwable t) {
            return fallback;
        }
    }

    // MARK: Video loop

    private static void runVideoLoop(LocalSocket socket, int displayId) throws Exception {
        DataOutputStream out = new DataOutputStream(new BufferedOutputStream(socket.getOutputStream(), 131072));
        while (running.get()) {
            DisplayMetricsInfo current = queryDisplayInfo(displayId);
            int[] encodedDims = computeVideoSize(current.logicalWidth, current.logicalHeight, MAX_DIMENSION);
            int videoW = encodedDims[0];
            int videoH = encodedDims[1];

            // Announce display geometry before H.264 stream frames begin.
            synchronized (out) {
                out.writeByte(PACKET_DISPLAY_CONFIG);
                out.writeInt(current.logicalWidth);
                out.writeInt(current.logicalHeight);
                out.writeInt(videoW);
                out.writeInt(videoH);
                out.writeInt(current.densityDpi);
                out.writeInt(current.rotation);
                out.writeInt(displayId);
                out.flush();
            }

            MediaCodec codec = null;
            Surface inputSurface = null;
            MirrorSession mirror = null;
            try {
                codec = createEncoder(videoW, videoH, DEFAULT_BITRATE, true);
                inputSurface = codec.createInputSurface();
                codec.start();
                mirror = startMirror(current, videoW, videoH, inputSurface);

                MediaCodec.BufferInfo bufferInfo = new MediaCodec.BufferInfo();
                long lastCheckMs = SystemClock.uptimeMillis();
                byte[] copyBuffer = new byte[262144];

                while (running.get()) {
                    int index = codec.dequeueOutputBuffer(bufferInfo, 100_000);
                    if (index >= 0) {
                        try {
                            ByteBuffer encoded = codec.getOutputBuffer(index);
                            if (encoded != null && bufferInfo.size > 0) {
                                encoded.position(bufferInfo.offset);
                                encoded.limit(bufferInfo.offset + bufferInfo.size);
                                int len = bufferInfo.size;
                                if (copyBuffer.length < len) {
                                    copyBuffer = new byte[len];
                                }
                                encoded.get(copyBuffer, 0, len);
                                int flags = 0;
                                if ((bufferInfo.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0) {
                                    flags |= FLAG_CODEC_CONFIG;
                                }
                                if ((bufferInfo.flags & MediaCodec.BUFFER_FLAG_KEY_FRAME) != 0) {
                                    flags |= FLAG_KEY_FRAME;
                                }
                                synchronized (out) {
                                    out.writeByte(PACKET_VIDEO_FRAME);
                                    out.writeLong(bufferInfo.presentationTimeUs);
                                    out.writeInt(flags);
                                    out.writeInt(len);
                                    out.write(copyBuffer, 0, len);
                                    out.flush();
                                }
                            }
                        } finally {
                            codec.releaseOutputBuffer(index, false);
                        }
                    }

                    long nowMs = SystemClock.uptimeMillis();
                    if (nowMs - lastCheckMs >= 200) {
                        lastCheckMs = nowMs;
                        try {
                            DisplayMetricsInfo latest = queryDisplayInfo(displayId);
                            if (!current.sameGeometry(latest)) {
                                // Rotation or foldable display switch: rebuild encoder and display.
                                break;
                            }
                        } catch (Throwable ignored) {
                        }
                    }
                }
            } catch (IOException e) {
                // Socket closed by host.
                return;
            } finally {
                if (mirror != null) mirror.close();
                if (codec != null) {
                    try {
                        codec.stop();
                    } catch (Throwable ignored) {
                    }
                    try {
                        codec.release();
                    } catch (Throwable ignored) {
                    }
                }
                if (inputSurface != null) {
                    try {
                        inputSurface.release();
                    } catch (Throwable ignored) {
                    }
                }
            }
        }
    }

    static int[] computeVideoSize(int width, int height, int limit) {
        int w = width;
        int h = height;
        int longest = Math.max(w, h);
        if (longest > limit) {
            double ratio = (double) limit / (double) longest;
            w = (int) Math.round(w * ratio);
            h = (int) Math.round(h * ratio);
        }
        // Align to 8-pixel multiples so hardware AVC encoders (Qualcomm, Tensor, Exynos, MediaTek)
        // never reject odd-macroblock foldable sizes (e.g. 2076x2152) or emit stride artifacts.
        w = Math.max(16, (w + 4) & ~7);
        h = Math.max(16, (h + 4) & ~7);
        return new int[]{w, h};
    }

    private static MediaFormat buildEncoderFormat(int width, int height, int bitrate,
                                                  boolean lowLatencyExtras, boolean repeatFrames) {
        MediaFormat format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, width, height);
        format.setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface);
        format.setInteger(MediaFormat.KEY_BIT_RATE, bitrate);
        format.setInteger(MediaFormat.KEY_FRAME_RATE, DEFAULT_FPS);
        format.setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 10);
        if (repeatFrames) format.setLong(MediaFormat.KEY_REPEAT_PREVIOUS_FRAME_AFTER, 100_000L);
        if (Build.VERSION.SDK_INT >= 29) {
            format.setFloat(MediaFormat.KEY_MAX_FPS_TO_ENCODER, (float) DEFAULT_FPS);
            if (lowLatencyExtras) {
                format.setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0);
            }
        }
        if (lowLatencyExtras) {
            format.setInteger(MediaFormat.KEY_PRIORITY, 0);
            if (Build.VERSION.SDK_INT >= 30) {
                format.setInteger(MediaFormat.KEY_LATENCY, 0);
            }
        }
        return format;
    }

    static MediaCodec createEncoder(int width, int height, int bitrate, boolean repeatFrames) throws IOException {
        // 1. Hardware AVC encoder with realtime low-latency hints.
        try {
            MediaCodec codec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_VIDEO_AVC);
            try {
                codec.configure(buildEncoderFormat(width, height, bitrate, true, repeatFrames),
                        null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
                return codec;
            } catch (Throwable ignored) {
                // Retry without optional vendor low-latency keys (some OEM drivers reject KEY_LATENCY).
                try {
                    codec.reset();
                    codec.configure(buildEncoderFormat(width, height, bitrate, false, repeatFrames),
                            null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
                    return codec;
                } catch (Throwable retryFailed) {
                    codec.release();
                }
            }
        } catch (Throwable ignored) {
            // Fall through to software encoder.
        }
        // 2. Fallback to Android's bundled software AVC encoder.
        for (String name : new String[]{"c2.android.avc.encoder", "OMX.google.h264.encoder"}) {
            try {
                MediaCodec sw = MediaCodec.createByCodecName(name);
                sw.configure(buildEncoderFormat(width, height, bitrate, false, repeatFrames),
                        null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
                return sw;
            } catch (Throwable ignored) {
            }
        }
        throw new IOException("No H.264 encoder available for " + width + "x" + height);
    }

    // MARK: Virtual display mirroring (API 29..36)

    interface MirrorSession {
        void close();
    }

    static MirrorSession startMirror(DisplayMetricsInfo info, int videoW, int videoH, Surface surface) throws Exception {
        // Android 14+ (API 34+): try DisplayManager.createVirtualDisplay(name, w, h, displayIdToMirror, surface).
        if (Build.VERSION.SDK_INT >= 34) {
            try {
                Method create = DisplayManager.class.getDeclaredMethod(
                        "createVirtualDisplay", String.class, int.class, int.class, int.class, Surface.class);
                create.setAccessible(true);
                VirtualDisplay vd = (VirtualDisplay) create.invoke(
                        null, "tether-mirror", videoW, videoH, info.displayId, surface);
                if (vd != null) {
                    return vd::release;
                }
            } catch (Throwable ignored) {
                // Fall through to SurfaceControl path.
            }
        }

        // Android 10..13 (and fallback for builds exposing SurfaceControl.createDisplay).
        Class<?> scClass = Class.forName("android.view.SurfaceControl");
        IBinder displayToken = null;
        try {
            Method createDisplay = scClass.getDeclaredMethod("createDisplay", String.class, boolean.class);
            displayToken = (IBinder) createDisplay.invoke(null, "tether-mirror", Build.VERSION.SDK_INT < 31);
        } catch (NoSuchMethodException e) {
            // Android 14+ moved createVirtualDisplay to com.android.server.display.DisplayControl.
            Class<?> dcClass = Class.forName("com.android.server.display.DisplayControl");
            Method createVirtual = dcClass.getDeclaredMethod("createVirtualDisplay", String.class, boolean.class);
            displayToken = (IBinder) createVirtual.invoke(null, "tether-mirror", false);
        }
        if (displayToken == null) {
            throw new IllegalStateException("Could not create virtual display token");
        }
        final IBinder token = displayToken;
        Rect deviceRect = new Rect(0, 0, info.logicalWidth, info.logicalHeight);
        Rect displayRect = new Rect(0, 0, videoW, videoH);

        scClass.getMethod("openTransaction").invoke(null);
        try {
            scClass.getMethod("setDisplaySurface", IBinder.class, Surface.class).invoke(null, token, surface);
            scClass.getMethod("setDisplayProjection", IBinder.class, int.class, Rect.class, Rect.class)
                    .invoke(null, token, 0, deviceRect, displayRect);
            scClass.getMethod("setDisplayLayerStack", IBinder.class, int.class).invoke(null, token, info.layerStack);
        } finally {
            scClass.getMethod("closeTransaction").invoke(null);
        }

        return () -> {
            try {
                Method destroy = scClass.getDeclaredMethod("destroyDisplay", IBinder.class);
                destroy.invoke(null, token);
            } catch (Throwable ignored) {
                try {
                    Class<?> dcClass = Class.forName("com.android.server.display.DisplayControl");
                    dcClass.getDeclaredMethod("destroyVirtualDisplay", IBinder.class).invoke(null, token);
                } catch (Throwable ignored2) {
                }
            }
        };
    }

    // MARK: Binary control loop (multi-touch, keys, text, wake)

    private static final class PointerState {
        final int pointerId;
        float x;
        float y;
        float pressure;

        PointerState(int pointerId, float x, float y, float pressure) {
            this.pointerId = pointerId;
            this.x = x;
            this.y = y;
            this.pressure = pressure;
        }
    }

    private static void runControlLoop(LocalSocket socket) {
        try {
            InputInjector injector = new InputInjector();
            DataInputStream in = new DataInputStream(new BufferedInputStream(socket.getInputStream()));
            Map<Integer, PointerState> activePointers = new LinkedHashMap<>();
            long touchDownTime = 0;

            while (running.get()) {
                int type;
                try {
                    type = in.readUnsignedByte();
                } catch (EOFException e) {
                    break;
                }
                switch (type) {
                    case CTRL_TOUCH: {
                        int displayId = in.readInt();
                        int count = in.readUnsignedByte();
                        List<int[]> metas = new ArrayList<>(count);
                        List<float[]> coords = new ArrayList<>(count);
                        for (int i = 0; i < count; i++) {
                            int pointerId = in.readInt();
                            int phase = in.readUnsignedByte();
                            float x = in.readFloat();
                            float y = in.readFloat();
                            float pressure = in.readFloat();
                            metas.add(new int[]{pointerId, phase});
                            coords.add(new float[]{x, y, pressure});
                        }
                        touchDownTime = handleTouches(injector, activePointers, touchDownTime, displayId, metas, coords);
                        break;
                    }
                    case CTRL_KEY: {
                        int action = in.readUnsignedByte();
                        int keyCode = in.readInt();
                        int metaState = in.readInt();
                        long now = SystemClock.uptimeMillis();
                        KeyEvent event = new KeyEvent(
                                now, now,
                                action == 0 ? KeyEvent.ACTION_DOWN : KeyEvent.ACTION_UP,
                                keyCode, 0, metaState,
                                KeyCharacterMap.VIRTUAL_KEYBOARD, 0, 0,
                                InputDevice.SOURCE_KEYBOARD);
                        injector.inject(event);
                        break;
                    }
                    case CTRL_TEXT: {
                        int length = in.readInt();
                        if (length < 0 || length > 65536) break;
                        byte[] bytes = new byte[length];
                        in.readFully(bytes);
                        String text = new String(bytes, StandardCharsets.UTF_8);
                        KeyCharacterMap kcm = KeyCharacterMap.load(KeyCharacterMap.VIRTUAL_KEYBOARD);
                        KeyEvent[] events = isPrintableAscii(text) ? kcm.getEvents(text.toCharArray()) : null;
                        if (events != null) {
                            for (KeyEvent event : events) {
                                injector.inject(event);
                            }
                        } else {
                            // Full Unicode (Vietnamese, CJK, emoji, symbols) via IClipboard + KEYCODE_PASTE.
                            try {
                                injectUnicodeText(injector, text);
                            } catch (Throwable ignored) {
                            }
                        }
                        break;
                    }
                    case CTRL_WAKE: {
                        long now = SystemClock.uptimeMillis();
                        injector.inject(new KeyEvent(now, now, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_WAKEUP, 0));
                        injector.inject(new KeyEvent(now, now, KeyEvent.ACTION_UP, KeyEvent.KEYCODE_WAKEUP, 0));
                        break;
                    }
                    default:
                        return;
                }
            }
        } catch (Throwable ignored) {
            // Host closed or stream ended.
        } finally {
            running.set(false);
        }
    }

    private static long handleTouches(
            InputInjector injector,
            Map<Integer, PointerState> active,
            long downTime,
            int displayId,
            List<int[]> metas,
            List<float[]> coords
    ) {
        long now = SystemClock.uptimeMillis();

        // Update coordinates for moving fingers first.
        boolean anyMoved = false;
        for (int i = 0; i < metas.size(); i++) {
            int pointerId = metas.get(i)[0];
            int phase = metas.get(i)[1];
            float[] c = coords.get(i);
            if (phase == TOUCH_MOVED) {
                PointerState existing = active.get(pointerId);
                if (existing != null) {
                    existing.x = c[0];
                    existing.y = c[1];
                    existing.pressure = c[2];
                    anyMoved = true;
                }
            }
        }

        // Handle new fingers going down one by one (Android requires a separate ACTION_DOWN / ACTION_POINTER_DOWN).
        for (int i = 0; i < metas.size(); i++) {
            int pointerId = metas.get(i)[0];
            int phase = metas.get(i)[1];
            float[] c = coords.get(i);
            if (phase == TOUCH_BEGAN) {
                if (active.isEmpty()) {
                    downTime = now;
                }
                active.put(pointerId, new PointerState(pointerId, c[0], c[1], c[2]));
                int index = indexOf(active, pointerId);
                int action = active.size() == 1
                        ? MotionEvent.ACTION_DOWN
                        : MotionEvent.ACTION_POINTER_DOWN | (index << MotionEvent.ACTION_POINTER_INDEX_SHIFT);
                injector.injectTouch(active, downTime, now, action, displayId);
            }
        }

        // Emit a single ACTION_MOVE for all active fingers if any moved.
        if (anyMoved && !active.isEmpty()) {
            injector.injectTouch(active, downTime, now, MotionEvent.ACTION_MOVE, displayId);
        }

        // Handle lifted or cancelled fingers one by one.
        for (int i = 0; i < metas.size(); i++) {
            int pointerId = metas.get(i)[0];
            int phase = metas.get(i)[1];
            float[] c = coords.get(i);
            if (phase == TOUCH_ENDED || phase == TOUCH_CANCELLED) {
                PointerState state = active.get(pointerId);
                if (state == null) continue;
                state.x = c[0];
                state.y = c[1];
                state.pressure = 0f;
                int index = indexOf(active, pointerId);
                int action;
                if (phase == TOUCH_CANCELLED && active.size() == 1) {
                    action = MotionEvent.ACTION_CANCEL;
                } else if (active.size() == 1) {
                    action = MotionEvent.ACTION_UP;
                } else {
                    action = MotionEvent.ACTION_POINTER_UP | (index << MotionEvent.ACTION_POINTER_INDEX_SHIFT);
                }
                injector.injectTouch(active, downTime, now, action, displayId);
                active.remove(pointerId);
            }
        }
        return downTime;
    }

    private static int indexOf(Map<Integer, PointerState> active, int pointerId) {
        int idx = 0;
        for (Integer key : active.keySet()) {
            if (key == pointerId) return idx;
            idx++;
        }
        return 0;
    }

    private static final class InputInjector {
        private final Object manager;
        private final Method injectMethod;
        private final Method setDisplayIdMethod;

        InputInjector() throws Exception {
            Object mgr = null;
            Method inject = null;
            try {
                Class<?> globalClass = Class.forName("android.hardware.input.InputManagerGlobal");
                mgr = globalClass.getMethod("getInstance").invoke(null);
                inject = globalClass.getMethod("injectInputEvent", InputEvent.class, int.class);
            } catch (Throwable ignored) {
                Class<?> imClass = Class.forName("android.hardware.input.InputManager");
                mgr = imClass.getMethod("getInstance").invoke(null);
                inject = imClass.getMethod("injectInputEvent", InputEvent.class, int.class);
            }
            this.manager = mgr;
            this.injectMethod = inject;
            Method setDisp = null;
            try {
                setDisp = InputEvent.class.getMethod("setDisplayId", int.class);
            } catch (Throwable ignored) {
            }
            this.setDisplayIdMethod = setDisp;
        }

        void inject(InputEvent event) {
            try {
                injectMethod.invoke(manager, event, 0);
            } catch (Throwable ignored) {
            }
        }

        void injectTouch(Map<Integer, PointerState> active, long downTime, long eventTime, int action, int displayId) {
            int count = active.size();
            if (count == 0) return;
            MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[count];
            MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[count];
            int i = 0;
            for (PointerState state : active.values()) {
                MotionEvent.PointerProperties p = new MotionEvent.PointerProperties();
                p.id = state.pointerId;
                p.toolType = MotionEvent.TOOL_TYPE_FINGER;
                props[i] = p;

                MotionEvent.PointerCoords c = new MotionEvent.PointerCoords();
                c.x = state.x;
                c.y = state.y;
                c.pressure = state.pressure;
                c.size = 1.0f;
                coords[i] = c;
                i++;
            }
            MotionEvent event = MotionEvent.obtain(
                    downTime, eventTime, action, count, props, coords,
                    0, 0, 1.0f, 1.0f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
            if (setDisplayIdMethod != null && displayId > 0) {
                try {
                    setDisplayIdMethod.invoke(event, displayId);
                } catch (Throwable ignored) {
                }
            }
            try {
                inject(event);
            } finally {
                event.recycle();
            }
        }
    }

    private static boolean isPrintableAscii(String text) {
        for (int i = 0; i < text.length(); i++) {
            char c = text.charAt(i);
            if (c < 0x20 || c >= 0x7F) return false;
        }
        return true;
    }

    private static void injectUnicodeText(InputInjector injector, String text) throws Exception {
        setClipboardText(text);
        long now = SystemClock.uptimeMillis();
        // KeyEvent.KEYCODE_PASTE (279) is supported since API 24 across Views, Compose, Chrome & WebViews.
        injector.inject(new KeyEvent(now, now, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_PASTE, 0, 0,
                KeyCharacterMap.VIRTUAL_KEYBOARD, 0, 0, InputDevice.SOURCE_KEYBOARD));
        injector.inject(new KeyEvent(now, now, KeyEvent.ACTION_UP, KeyEvent.KEYCODE_PASTE, 0, 0,
                KeyCharacterMap.VIRTUAL_KEYBOARD, 0, 0, InputDevice.SOURCE_KEYBOARD));
    }

    private static void setClipboardText(String text) throws Exception {
        Class<?> sm = Class.forName("android.os.ServiceManager");
        Object binder = sm.getMethod("getService", String.class).invoke(null, "clipboard");
        if (binder == null) {
            throw new IllegalStateException("clipboard service unavailable");
        }
        Class<?> stub = Class.forName("android.content.IClipboard$Stub");
        Object clipboard = stub.getMethod("asInterface", IBinder.class).invoke(null, binder);
        ClipData clip = ClipData.newPlainText("tether", text);
        // Match UID 2000 calling package "com.android.shell" across Android 9..16 IClipboard overloads.
        for (Method m : clipboard.getClass().getMethods()) {
            if (!"setPrimaryClip".equals(m.getName())) continue;
            Class<?>[] p = m.getParameterTypes();
            if (p.length == 2 && p[0] == ClipData.class && p[1] == String.class) {
                m.invoke(clipboard, clip, "com.android.shell");
                return;
            }
            if (p.length == 3 && p[0] == ClipData.class && p[1] == String.class && p[2] == int.class) {
                m.invoke(clipboard, clip, "com.android.shell", 0);
                return;
            }
            if (p.length == 4 && p[0] == ClipData.class && p[1] == String.class && p[2] == String.class && p[3] == int.class) {
                m.invoke(clipboard, clip, "com.android.shell", null, 0);
                return;
            }
            if (p.length == 5 && p[0] == ClipData.class && p[1] == String.class && p[2] == String.class
                    && p[3] == int.class && p[4] == int.class) {
                m.invoke(clipboard, clip, "com.android.shell", null, 0, 0);
                return;
            }
            if (p.length == 6 && p[0] == ClipData.class && p[1] == String.class && p[2] == String.class
                    && p[3] == int.class && p[4] == int.class && p[5] == boolean.class) {
                m.invoke(clipboard, clip, "com.android.shell", null, 0, 0, true);
                return;
            }
        }
        throw new IllegalStateException("No matching IClipboard.setPrimaryClip method");
    }

    /**
     * The primary clip's text as the shell user (UID 2000, package "com.android.shell"), which
     * Android lets read the clipboard from the background; null when it holds no text.
     */
    private static String getClipboardText() throws Exception {
        Class<?> sm = Class.forName("android.os.ServiceManager");
        Object binder = sm.getMethod("getService", String.class).invoke(null, "clipboard");
        if (binder == null) {
            throw new IllegalStateException("clipboard service unavailable");
        }
        Class<?> stub = Class.forName("android.content.IClipboard$Stub");
        Object clipboard = stub.getMethod("asInterface", IBinder.class).invoke(null, binder);
        ClipData clip = null;
        boolean found = false;
        // IClipboard.getPrimaryClip's overloads across Android 9..16.
        for (Method m : clipboard.getClass().getMethods()) {
            if (!"getPrimaryClip".equals(m.getName())) continue;
            Class<?>[] p = m.getParameterTypes();
            if (p.length == 1 && p[0] == String.class) {
                clip = (ClipData) m.invoke(clipboard, "com.android.shell");
            } else if (p.length == 2 && p[0] == String.class && p[1] == int.class) {
                clip = (ClipData) m.invoke(clipboard, "com.android.shell", 0);
            } else if (p.length == 3 && p[0] == String.class && p[1] == String.class && p[2] == int.class) {
                clip = (ClipData) m.invoke(clipboard, "com.android.shell", null, 0);
            } else if (p.length == 4 && p[0] == String.class && p[1] == String.class && p[2] == int.class
                    && p[3] == int.class) {
                clip = (ClipData) m.invoke(clipboard, "com.android.shell", null, 0, 0);
            } else {
                continue;
            }
            found = true;
            break;
        }
        if (!found) {
            throw new IllegalStateException("No matching IClipboard.getPrimaryClip method");
        }
        if (clip == null || clip.getItemCount() == 0) return null;
        CharSequence text = clip.getItemAt(0).getText();
        return text == null ? null : text.toString();
    }

    private static void setStreamVolume(int stream, int index) throws Exception {
        Class<?> sm = Class.forName("android.os.ServiceManager");
        Object binder = sm.getMethod("getService", String.class).invoke(null, "audio");
        if (binder == null) {
            throw new IllegalStateException("audio service unavailable");
        }
        Class<?> stub = Class.forName("android.media.IAudioService$Stub");
        Object audio = stub.getMethod("asInterface", IBinder.class).invoke(null, binder);
        // Pass "com.android.shell" matching UID 2000 so Android 14/15 AppOps allows AUDIO_MEDIA_VOLUME
        // (working around AOSP VolumeCtrl passing "com.android.server.media").
        for (Method m : audio.getClass().getMethods()) {
            if (!"setStreamVolume".equals(m.getName())) continue;
            Class<?>[] p = m.getParameterTypes();
            if (p.length == 4 && p[0] == int.class && p[1] == int.class && p[2] == int.class && p[3] == String.class) {
                m.invoke(audio, stream, index, 0, "com.android.shell");
                return;
            }
        }
        for (Method m : audio.getClass().getMethods()) {
            if (!"setStreamVolumeWithAttribution".equals(m.getName())) continue;
            Class<?>[] p = m.getParameterTypes();
            if (p.length == 5 && p[0] == int.class && p[1] == int.class && p[2] == int.class
                    && p[3] == String.class && p[4] == String.class) {
                m.invoke(audio, stream, index, 0, "com.android.shell", null);
                return;
            }
        }
        throw new IllegalStateException("No matching IAudioService.setStreamVolume method");
    }
}
