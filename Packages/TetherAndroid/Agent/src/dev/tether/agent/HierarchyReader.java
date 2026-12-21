package dev.tether.agent;

import android.accessibilityservice.AccessibilityServiceInfo;
import android.app.UiAutomation;
import android.graphics.Rect;
import android.os.HandlerThread;
import android.os.Looper;
import android.os.SystemClock;
import android.util.Xml;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityNodeInfo;
import java.io.ByteArrayOutputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.lang.reflect.Constructor;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.util.Objects;
import org.xmlpull.v1.XmlSerializer;

/**
 * Short-lived, read-only UiAutomation session on Android 13+ emulators. Runs separately from
 * the video and input agent so a mirror can stay connected without occupying UiAutomation.
 * The only transport is the launching adb stream, with one request at a time. R requests a new
 * hierarchy as XML, T the touch map that TouchMap prints as JSON, and Q releases UiAutomation.
 * Each reply is a four-byte big-endian length and the payload. A request that fails, or one this
 * version does not know, ends the stream without a reply, and the host falls back.
 */
public final class HierarchyReader {
    private static final int MAX_BYTES = 4 * 1024 * 1024;
    private static volatile long expiresAt;

    // The same dex also contains the mirror agent, which builds with older SDKs.
    // Resolve these Android 13 and 11 methods once, only in the reader process.
    private final Method clearCache;
    private final Method stateDescription;

    private HierarchyReader() throws NoSuchMethodException {
        clearCache = UiAutomation.class.getMethod("clearCache");
        stateDescription = AccessibilityNodeInfo.class.getMethod("getStateDescription");
    }

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        HandlerThread events = new HandlerThread("accessibility");
        events.start();
        // Also release the binder if the host disappears or the device blocks in an AX call.
        expiresAt = SystemClock.elapsedRealtime() + 4000;
        new Thread(() -> {
            while (SystemClock.elapsedRealtime() < expiresAt) SystemClock.sleep(100);
            System.exit(1);
        }, "expiry").start();
        new Thread(() -> {
            try {
                new HierarchyReader().serve(events.getLooper());
            } catch (Exception failure) {
                // EOF tells the host to use its ordinary dump. Never write diagnostics into XML.
                System.exit(1);
            } finally {
                events.quitSafely();
            }
            System.exit(0);
        }, "hierarchy").start();
        Looper.loop();
    }

    private void serve(Looper looper) throws Exception {
        // The shell's UiAutomation connection and lifecycle are outside the public SDK.
        Object connection = Class.forName("android.app.UiAutomationConnection").getDeclaredConstructor().newInstance();
        Constructor<UiAutomation> constructor = UiAutomation.class.getDeclaredConstructor(
                Looper.class, Class.forName("android.app.IUiAutomationConnection"));
        constructor.setAccessible(true);
        UiAutomation reader = constructor.newInstance(looper, connection);
        UiAutomation.class.getDeclaredMethod("connect", int.class).invoke(
                reader, UiAutomation.FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES);
        try {
            AccessibilityServiceInfo service = reader.getServiceInfo();
            // The dump we replace reads the active window. Requesting every interactive
            // window changes which children Android exposes in that window.
            service.flags |= AccessibilityServiceInfo.FLAG_INCLUDE_NOT_IMPORTANT_VIEWS
                    | AccessibilityServiceInfo.FLAG_REPORT_VIEW_IDS;
            service.eventTypes = AccessibilityEvent.TYPES_ALL_MASK;
            service.notificationTimeout = 0;
            reader.setServiceInfo(service);

            DataOutputStream output = new DataOutputStream(System.out);
            boolean first = true;
            for (int request = System.in.read(); request == 'R' || request == 'T'; request = System.in.read()) {
                expiresAt = SystemClock.elapsedRealtime() + 3400;
                byte[] reply;
                if (request == 'R') {
                    reply = read(reader, first);
                    first = false;
                } else {
                    reply = touchMap(reader, service);
                    // The touch map asks for every interactive window, which can change the
                    // children Android exposes. The next hierarchy is read as if attaching anew.
                    first = true;
                }
                // The reply is complete before its first byte is written: a failure sends nothing.
                output.writeInt(reply.length);
                output.write(reply);
                output.flush();
                expiresAt = SystemClock.elapsedRealtime() + 2800;
            }
        } finally {
            UiAutomation.class.getDeclaredMethod("disconnect").invoke(reader);
        }
    }

    /**
     * What the one-shot TouchMap program prints, from this connection. Only this request sees
     * every interactive window: hierarchy reads keep the flags of the dump they replace.
     */
    private byte[] touchMap(UiAutomation reader, AccessibilityServiceInfo service) throws Exception {
        int flags = service.flags;
        service.flags = flags | AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS;
        reader.setServiceInfo(service);
        try {
            // A new connection starts with an empty cache; this one may hold the last walk.
            if (!Boolean.TRUE.equals(clearCache.invoke(reader))) {
                throw new IOException("Could not clear the accessibility cache");
            }
            return TouchMap.encode(reader);
        } finally {
            service.flags = flags;
            reader.setServiceInfo(service);
        }
    }

    private byte[] read(UiAutomation reader, boolean first) throws Exception {
        // Web content is published asynchronously, sometimes after its container. On first
        // attachment and on web screens require two fresh, complete walks with the same layout.
        long start = SystemClock.elapsedRealtime();
        Long previous = null;
        do {
            if (!Boolean.TRUE.equals(clearCache.invoke(reader))) {
                throw new IOException("Could not clear the accessibility cache");
            }
            AccessibilityNodeInfo root = reader.getRootInActiveWindow();
            if (root != null) {
                Hierarchy tree = new Hierarchy();
                byte[] xml = tree.serialize(root);
                if (tree.complete) {
                    if ((!first && !tree.web) || Objects.equals(previous, tree.layout)) return xml;
                    previous = tree.layout;
                } else {
                    previous = null;
                    first = true;
                }
            } else {
                previous = null;
                first = true;
            }
            SystemClock.sleep(32);
        } while (SystemClock.elapsedRealtime() - start < 500);
        throw new IOException("Incomplete hierarchy");
    }

    private final class Hierarchy {
        final ByteArrayOutputStream buffer = new ByteArrayOutputStream(32 * 1024);
        final XmlSerializer xml = Xml.newSerializer();
        boolean complete = true;
        boolean web;
        int count;
        long layout;
        Rect display;

        byte[] serialize(AccessibilityNodeInfo root) throws Exception {
            Main.DisplayMetricsInfo screen = Main.queryDisplayInfo(0);
            display = new Rect(0, 0, screen.logicalWidth, screen.logicalHeight);
            layout = screen.rotation;
            xml.setOutput(buffer, StandardCharsets.UTF_8.name());
            xml.startDocument(StandardCharsets.UTF_8.name(), true);
            xml.startTag(null, "hierarchy");
            xml.attribute(null, "rotation", Integer.toString(screen.rotation));
            write(root, 0);
            xml.endTag(null, "hierarchy");
            xml.endDocument();
            if (buffer.size() > MAX_BYTES) throw new IOException("Hierarchy too large");
            return buffer.toByteArray();
        }

        private void attribute(String key, CharSequence value) throws IOException {
            if (value == null || value.length() == 0) return;
            if (value.length() > MAX_BYTES || buffer.size() > MAX_BYTES) throw new IOException("Text too large");
            xml.attribute(null, key, value.toString());
        }

        private void flag(String key, boolean enabled) throws IOException {
            if (enabled) xml.attribute(null, key, "true");
        }

        private void write(AccessibilityNodeInfo node, int depth) throws IOException, ReflectiveOperationException {
            if (++count > 4096 || depth > 128 || buffer.size() > MAX_BYTES) throw new IOException("Hierarchy too large");
            Rect frame = new Rect();
            node.getBoundsInScreen(frame);
            frame.intersect(display);
            int children = node.getChildCount();
            CharSequence type = node.getClassName();
            boolean container = type != null && type.toString().endsWith("WebView");
            web |= container;
            layout = 31 * layout + Objects.hash(type, node.getViewIdResourceName(), frame, children);
            xml.startTag(null, "node");
            attribute("class", type);
            attribute("package", node.getPackageName());
            attribute("resource-id", node.getViewIdResourceName());
            if (!node.isPassword()) attribute("text", node.getText());
            attribute("content-desc", node.getContentDescription());
            attribute("hint", node.getHintText());
            attribute("state-description", (CharSequence) stateDescription.invoke(node));
            if (!node.isEnabled()) xml.attribute(null, "enabled", "false");
            flag("clickable", node.isClickable());
            flag("long-clickable", node.isLongClickable());
            flag("scrollable", node.isScrollable());
            // Absent means unknown here: an unchecked switch has the value "0", and only a field
            // known to hold no password may have its text compared.
            if (node.isCheckable()) {
                flag("checkable", true);
                xml.attribute(null, "checked", Boolean.toString(node.isChecked()));
            }
            flag("focused", node.isFocused());
            flag("selected", node.isSelected());
            if (node.isFocused() || node.isPassword()) {
                xml.attribute(null, "password", Boolean.toString(node.isPassword()));
            }
            xml.attribute(null, "bounds", frame.toShortString());
            // Among its siblings, a higher order is drawn later, in front. The host uses it to
            // leave out controls that a view drawn over them hides (a web page over buttons).
            xml.attribute(null, "drawing-order", Integer.toString(node.getDrawingOrder()));
            int beforeChildren = count;
            for (int i = 0; i < children; i++) {
                AccessibilityNodeInfo child = node.getChild(i);
                if (child == null) {
                    complete = false;
                } else if (child.isVisibleToUser()) {
                    write(child, depth + 1);
                }
            }
            if (container && count == beforeChildren) complete = false;
            xml.endTag(null, "node");
        }
    }
}
