package dev.tether.agent;

import android.accessibilityservice.AccessibilityServiceInfo;
import android.app.UiAutomation;
import android.graphics.Rect;
import android.graphics.Region;
import android.graphics.RegionIterator;
import android.os.Build;
import android.os.HandlerThread;
import android.os.Looper;
import android.os.SystemClock;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityWindowInfo;

import org.json.JSONArray;
import org.json.JSONObject;

import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.util.List;

public final class TouchMap {
    static final int MAX_BYTES = 2 * 1024 * 1024;

    private final JSONArray nodes = new JSONArray();
    private final JSONArray covers = new JSONArray();
    private int characters;

    public static void main(String[] args) {
        if (Looper.getMainLooper() == null) Looper.prepareMainLooper();
        HandlerThread callbacks = new HandlerThread("tether-touch-map");
        callbacks.start();
        int result = 1;
        try {
            Class<?> connection = Class.forName("android.app.IUiAutomationConnection");
            Object bridge = Class.forName("android.app.UiAutomationConnection").getConstructor().newInstance();
            UiAutomation automation = UiAutomation.class.getConstructor(Looper.class, connection)
                    .newInstance(callbacks.getLooper(), bridge);
            UiAutomation.class.getMethod("connect", int.class).invoke(automation,
                    UiAutomation.FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES);
            byte[] bytes;
            try {
                AccessibilityServiceInfo info = automation.getServiceInfo();
                info.flags |= AccessibilityServiceInfo.FLAG_REPORT_VIEW_IDS
                        | AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS
                        | AccessibilityServiceInfo.FLAG_INCLUDE_NOT_IMPORTANT_VIEWS;
                automation.setServiceInfo(info);
                if (args.length == 0) {
                    bytes = encode(automation);
                } else if (args.length == 1 && "--keyboard".equals(args[0])) {
                    bytes = KeyboardArea.read(automation).toString().getBytes(StandardCharsets.US_ASCII);
                } else {
                    bytes = FocusedField.perform(automation, args).getBytes(StandardCharsets.US_ASCII);
                }
            } finally {
                UiAutomation.class.getMethod("disconnect").invoke(automation);
            }
            if (bytes.length <= MAX_BYTES) {
                System.out.write(bytes);
                System.out.flush();
                result = 0;
            }
        } catch (Throwable failure) {
            System.err.println(failure.getClass().getSimpleName());
        } finally {
            callbacks.quitSafely();
        }
        System.exit(result);
    }

    /**
     * The touch map of the active window as UTF-8 JSON: its nodes, and the regions of the
     * windows above it. The automation must have FLAG_RETRIEVE_INTERACTIVE_WINDOWS set. Both
     * this program and the persistent HierarchyReader answer with these bytes.
     */
    static byte[] encode(UiAutomation automation) throws Exception {
        byte[] bytes = new TouchMap().read(automation).toString().getBytes(StandardCharsets.UTF_8);
        if (bytes.length > MAX_BYTES) throw new IllegalStateException();
        return bytes;
    }

    static AccessibilityNodeInfo activeRoot(UiAutomation automation) throws Exception {
        long deadline = SystemClock.uptimeMillis() + 500;
        AccessibilityNodeInfo root = automation.getRootInActiveWindow();
        while (root == null) {
            long remaining = deadline - SystemClock.uptimeMillis();
            if (remaining <= 0) throw new IllegalStateException();
            Thread.sleep(Math.min(40, remaining));
            root = automation.getRootInActiveWindow();
        }
        return root;
    }

    private JSONObject read(UiAutomation automation) throws Exception {
        Main.DisplayMetricsInfo display = Main.queryDisplayInfo(0);
        AccessibilityNodeInfo root = activeRoot(automation);
        int windowID = root.getWindowId();
        readWindows(automation, windowID);
        append(root, -1, 0);
        if (!display.sameGeometry(Main.queryDisplayInfo(0))) throw new IllegalStateException();
        return new JSONObject().put("width", display.logicalWidth).put("height", display.logicalHeight)
                .put("rotation", display.rotation).put("nodes", nodes).put("covers", covers);
    }

    private void readWindows(UiAutomation automation, int windowID) throws Exception {
        List<AccessibilityWindowInfo> windows = automation.getWindows();
        AccessibilityWindowInfo active = null;
        for (AccessibilityWindowInfo window : windows) {
            if (window.getId() == windowID) active = window;
        }
        if (active == null) throw new IllegalStateException();
        Rect bounds = new Rect();
        Method regionInScreen = Build.VERSION.SDK_INT >= 30
                ? AccessibilityWindowInfo.class.getMethod("getRegionInScreen", Region.class) : null;
        for (AccessibilityWindowInfo window : windows) {
            if (window == active || window.getLayer() < active.getLayer()) continue;
            if (regionInScreen != null) {
                Region region = new Region();
                regionInScreen.invoke(window, region);
                RegionIterator iterator = new RegionIterator(region);
                while (iterator.next(bounds)) addCover(bounds);
            } else {
                window.getBoundsInScreen(bounds);
                addCover(bounds);
            }
        }
    }

    private void addCover(Rect bounds) {
        if (covers.length() >= 1024) throw new IllegalStateException();
        covers.put(bounds.toShortString());
    }

    private void attribute(JSONObject attributes, String key, CharSequence value) throws Exception {
        if (value == null || value.length() == 0) return;
        characters += value.length();
        if (characters > 512 * 1024) throw new IllegalStateException();
        attributes.put(key, value.toString());
    }

    private void append(AccessibilityNodeInfo node, int parent, int depth) throws Exception {
        if (depth > 60 || nodes.length() >= 3000) throw new IllegalStateException();
        Rect bounds = new Rect();
        node.getBoundsInScreen(bounds);
        JSONObject attributes = new JSONObject().put("bounds", bounds.toShortString());
        attribute(attributes, "class", node.getClassName());
        attribute(attributes, "resource-id", node.getViewIdResourceName());
        attribute(attributes, "content-desc", node.getContentDescription());
        boolean readable = !node.isPassword() && !node.isEditable();
        if (readable) attribute(attributes, "text", node.getText());
        if (!node.isEnabled()) attributes.put("enabled", "false");
        if (node.isPassword()) attributes.put("password", "true");
        if (node.isClickable()) attributes.put("clickable", "true");
        if (node.isScrollable()) attributes.put("scrollable", "true");
        // A guarded tap checks this fresh hit against the earlier hierarchy.
        // Keep an explicit false distinct from a node with no checked state.
        if (readable && node.isCheckable()) {
            attributes.put("checkable", "true");
            attributes.put("checked", Boolean.toString(node.isChecked()));
        }
        int index = nodes.length();
        nodes.put(new JSONObject().put("parent", parent).put("order", node.getDrawingOrder())
                .put("attributes", attributes));
        int count = node.getChildCount();
        if (count > 3000) throw new IllegalStateException();
        for (int childIndex = 0; childIndex < count; childIndex++) {
            AccessibilityNodeInfo child = node.getChild(childIndex);
            if (child == null) throw new IllegalStateException();
            if (child.isVisibleToUser()) append(child, index, depth + 1);
        }
    }
}
