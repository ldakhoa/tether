package dev.tether.agent;

import android.app.UiAutomation;
import android.graphics.Rect;
import android.graphics.Region;
import android.view.Display;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityWindowInfo;

import org.json.JSONObject;

final class KeyboardArea {
    private Rect submit;
    private Rect space;
    private int visited;

    static JSONObject read(UiAutomation automation) throws Exception {
        Main.DisplayMetricsInfo display = Main.queryDisplayInfo(0);
        int windowID = TouchMap.activeRoot(automation).getWindowId();
        AccessibilityWindowInfo app = null;
        AccessibilityWindowInfo input = null;
        for (AccessibilityWindowInfo window : automation.getWindows()) {
            if (window.getDisplayId() != Display.DEFAULT_DISPLAY) continue;
            if (window.getId() == windowID && window.isFocused() && window.isActive()
                    && window.getType() == AccessibilityWindowInfo.TYPE_APPLICATION) {
                app = window;
            }
            if (window.getType() == AccessibilityWindowInfo.TYPE_INPUT_METHOD) {
                if (input != null) throw new IllegalStateException();
                input = window;
            }
        }
        if (app == null) throw new IllegalStateException();
        JSONObject result = new JSONObject().put("width", display.logicalWidth).put("height", display.logicalHeight)
                .put("rotation", display.rotation).put("keyboard", JSONObject.NULL).put("action", JSONObject.NULL);
        if (input != null) {
            if (input.getLayer() <= app.getLayer()) throw new IllegalStateException();
            Region region = new Region();
            input.getRegionInScreen(region);
            Rect bounds = region.getBounds();
            if (bounds.isEmpty()) throw new IllegalStateException();
            result.put("keyboard", bounds.toShortString());
            KeyboardArea keys = new KeyboardArea();
            if (keys.find(input.getRoot(), region, 0) && keys.submit != null && keys.space != null
                    && !Rect.intersects(keys.submit, keys.space)
                    && Math.abs(keys.submit.centerY() - keys.space.centerY()) < keys.space.height() * 0.5) {
                result.put("action", keys.submit.toShortString());
            }
        }
        if (!display.sameGeometry(Main.queryDisplayInfo(0))) throw new IllegalStateException();
        return result;
    }

    private boolean find(AccessibilityNodeInfo node, Region region, int depth) {
        if (node == null || depth > 16 || ++visited > 256) return false;
        if (node.isVisibleToUser() && node.isClickable() && !node.isEditable() && !node.isPassword()
                && "android.widget.Button".contentEquals(node.getClassName() == null ? "" : node.getClassName())) {
            CharSequence label = node.getContentDescription();
            if (label == null || label.length() == 0) label = node.getText();
            boolean isSpace = named(label, "space") || named(label, "spacebar");
            if (isSpace || named(label, "done") || named(label, "search")) {
                Rect bounds = new Rect();
                node.getBoundsInScreen(bounds);
                if ((isSpace ? space : submit) != null || !node.isEnabled() || bounds.isEmpty()
                        || !region.contains(bounds.centerX(), bounds.centerY())) return false;
                if (isSpace) space = bounds;
                else submit = bounds;
            }
        }
        int count = node.getChildCount();
        if (count > 256 - visited) return false;
        for (int index = 0; index < count; index++) {
            if (!find(node.getChild(index), region, depth + 1)) return false;
        }
        return true;
    }

    private static boolean named(CharSequence label, String name) {
        return label != null && label.length() == name.length() && name.equalsIgnoreCase(label.toString());
    }
}
