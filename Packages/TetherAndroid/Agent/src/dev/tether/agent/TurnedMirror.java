package dev.tether.agent;

import android.graphics.SurfaceTexture;
import android.opengl.EGL14;
import android.opengl.EGLConfig;
import android.opengl.EGLContext;
import android.opengl.EGLDisplay;
import android.opengl.EGLExt;
import android.opengl.EGLSurface;
import android.opengl.GLES11Ext;
import android.opengl.GLES20;
import android.os.Handler;
import android.os.HandlerThread;
import android.view.Surface;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.FloatBuffer;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

/**
 * Mirrors a turned display onto a surface that has the size of the screen as it is built. The
 * mirror shows what is upright for the person, so OpenGL turns it back on the way.
 */
final class TurnedMirror implements Main.MirrorSession {
    private static final String VERTEX = "uniform mat4 map; uniform vec2 turn;"
            + "attribute vec2 corner; varying vec2 at;"
            + "void main() {"
            + "  gl_Position = vec4(corner, 0.0, 1.0);"
            + "  vec2 upright = vec2(turn.x * corner.x - turn.y * corner.y,"
            + "      turn.y * corner.x + turn.x * corner.y);"
            + "  at = (map * vec4(upright * 0.5 + 0.5, 0.0, 1.0)).xy;"
            + "}";
    private static final String FRAGMENT = "#extension GL_OES_EGL_image_external : require\n"
            + "precision mediump float; uniform samplerExternalOES screen; varying vec2 at;"
            + "void main() { gl_FragColor = texture2D(screen, at); }";

    /** After this long without a new picture the last one is drawn once more. */
    private static final long SETTLED_MS = 150;

    private final HandlerThread thread = new HandlerThread("turned");
    private final Handler handler;
    private final Surface target;
    private final int width;
    private final int height;
    private final int rotation;
    private final float[] map = new float[16];
    private final Runnable again = this::paint;
    /** OpenGL reads it at every picture. */
    private final FloatBuffer corners = ByteBuffer.allocateDirect(32)
            .order(ByteOrder.nativeOrder()).asFloatBuffer();

    private EGLDisplay display = EGL14.EGL_NO_DISPLAY;
    private EGLContext context = EGL14.EGL_NO_CONTEXT;
    private EGLSurface window = EGL14.EGL_NO_SURFACE;
    private int program;
    private SurfaceTexture texture;
    private Surface source;
    private Exception failure;
    private Main.MirrorSession mirror;

    TurnedMirror(Main.DisplayMetricsInfo info, int width, int height, Surface target)
            throws Exception {
        this.target = target;
        this.width = width;
        this.height = height;
        this.rotation = info.rotation;
        boolean sideways = rotation % 2 != 0;
        int uprightWidth = sideways ? height : width;
        int uprightHeight = sideways ? width : height;
        thread.start();
        handler = new Handler(thread.getLooper());
        boolean started = false;
        try {
            run(() -> {
                try {
                    prepare(uprightWidth, uprightHeight);
                } catch (Exception error) {
                    failure = error;
                }
            });
            if (failure != null) throw failure;
            mirror = Main.startMirror(info, uprightWidth, uprightHeight, source);
            started = true;
        } finally {
            if (!started) close();
        }
    }

    @Override
    public void close() {
        if (mirror != null) mirror.close();
        try {
            run(this::release);
        } catch (Exception stuck) {
            // The process ends soon after; nothing else uses this thread.
        }
        thread.quitSafely();
    }

    private void run(Runnable work) throws Exception {
        CountDownLatch done = new CountDownLatch(1);
        handler.post(() -> {
            work.run();
            done.countDown();
        });
        if (!done.await(5, TimeUnit.SECONDS)) throw new IllegalStateException("OpenGL is stuck");
    }

    private void prepare(int uprightWidth, int uprightHeight) {
        display = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY);
        int[] version = new int[2];
        check(EGL14.eglInitialize(display, version, 0, version, 1), "display");
        int[] wanted = {
            EGL14.EGL_RED_SIZE, 8, EGL14.EGL_GREEN_SIZE, 8, EGL14.EGL_BLUE_SIZE, 8,
            EGL14.EGL_RENDERABLE_TYPE, EGL14.EGL_OPENGL_ES2_BIT,
            EGLExt.EGL_RECORDABLE_ANDROID, 1, EGL14.EGL_NONE
        };
        EGLConfig[] configs = new EGLConfig[1];
        int[] found = new int[1];
        check(EGL14.eglChooseConfig(display, wanted, 0, configs, 0, 1, found, 0) && found[0] > 0,
                "configuration");
        context = EGL14.eglCreateContext(display, configs[0], EGL14.EGL_NO_CONTEXT,
                new int[] {EGL14.EGL_CONTEXT_CLIENT_VERSION, 2, EGL14.EGL_NONE}, 0);
        window = EGL14.eglCreateWindowSurface(display, configs[0], target,
                new int[] {EGL14.EGL_NONE}, 0);
        check(EGL14.eglMakeCurrent(display, window, window, context), "surface");

        program = GLES20.glCreateProgram();
        GLES20.glAttachShader(program, shader(GLES20.GL_VERTEX_SHADER, VERTEX));
        GLES20.glAttachShader(program, shader(GLES20.GL_FRAGMENT_SHADER, FRAGMENT));
        GLES20.glLinkProgram(program);
        int[] linked = new int[1];
        GLES20.glGetProgramiv(program, GLES20.GL_LINK_STATUS, linked, 0);
        check(linked[0] != 0, "program");
        GLES20.glUseProgram(program);
        // Android draws a display with rotation 1 a quarter turn clockwise on its panel, so a
        // point of the panel shows the point of the upright picture a quarter turn back.
        int[] cosine = {1, 0, -1, 0};
        int[] sine = {0, 1, 0, -1};
        GLES20.glUniform2f(GLES20.glGetUniformLocation(program, "turn"),
                cosine[rotation], sine[rotation]);
        corners.put(new float[] {-1, -1, 1, -1, -1, 1, 1, 1}).position(0);
        int corner = GLES20.glGetAttribLocation(program, "corner");
        GLES20.glEnableVertexAttribArray(corner);
        GLES20.glVertexAttribPointer(corner, 2, GLES20.GL_FLOAT, false, 0, corners);
        GLES20.glViewport(0, 0, width, height);

        int[] names = new int[1];
        GLES20.glGenTextures(1, names, 0);
        GLES20.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, names[0]);
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES,
                GLES20.GL_TEXTURE_MIN_FILTER, GLES20.GL_LINEAR);
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES,
                GLES20.GL_TEXTURE_MAG_FILTER, GLES20.GL_LINEAR);
        texture = new SurfaceTexture(names[0]);
        texture.setDefaultBufferSize(uprightWidth, uprightHeight);
        texture.setOnFrameAvailableListener(ready -> draw(), handler);
        source = new Surface(texture);
    }

    private void draw() {
        if (texture == null) return;
        texture.updateTexImage();
        texture.getTransformMatrix(map);
        paint();
        // An emulator that draws in software may give out a picture before it is finished. While
        // the screen moves the next one follows at once; the last one is drawn again.
        handler.removeCallbacks(again);
        handler.postDelayed(again, SETTLED_MS);
    }

    private void paint() {
        if (texture == null) return;
        GLES20.glUniformMatrix4fv(GLES20.glGetUniformLocation(program, "map"), 1, false, map, 0);
        GLES20.glDrawArrays(GLES20.GL_TRIANGLE_STRIP, 0, 4);
        // The encoder reads the picture as soon as it has it.
        GLES20.glFinish();
        EGLExt.eglPresentationTimeANDROID(display, window, System.nanoTime());
        EGL14.eglSwapBuffers(display, window);
    }

    private void release() {
        if (source != null) source.release();
        if (texture != null) texture.release();
        texture = null;
        if (display != EGL14.EGL_NO_DISPLAY) {
            EGL14.eglMakeCurrent(display, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE,
                    EGL14.EGL_NO_CONTEXT);
            if (window != EGL14.EGL_NO_SURFACE) EGL14.eglDestroySurface(display, window);
            if (context != EGL14.EGL_NO_CONTEXT) EGL14.eglDestroyContext(display, context);
            EGL14.eglTerminate(display);
        }
    }

    private static int shader(int kind, String text) {
        int shader = GLES20.glCreateShader(kind);
        GLES20.glShaderSource(shader, text);
        GLES20.glCompileShader(shader);
        int[] compiled = new int[1];
        GLES20.glGetShaderiv(shader, GLES20.GL_COMPILE_STATUS, compiled, 0);
        check(compiled[0] != 0, "shader");
        return shader;
    }

    private static void check(boolean worked, String part) {
        if (!worked) throw new IllegalStateException("no OpenGL " + part);
    }
}
