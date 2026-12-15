package dev.tether.agent;

import android.accessibilityservice.AccessibilityServiceInfo;
import android.app.UiAutomation;
import android.graphics.Rect;
import android.graphics.Region;
import android.os.Build;
import android.os.Bundle;
import android.view.Display;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityNodeInfo.AccessibilityAction;
import android.view.accessibility.AccessibilityWindowInfo;

import java.io.DataInputStream;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.util.List;

final class FocusedField {
    private int visited;
    private AccessibilityNodeInfo focused;

    private void find(AccessibilityNodeInfo node, int depth) {
        if (depth > 60 || ++visited > 3000) throw new IllegalStateException();
        if (node.isFocused() && node.isEditable()) {
            if (focused != null) throw new IllegalStateException();
            focused = node;
        }
        int count = node.getChildCount();
        if (count > 3000) throw new IllegalStateException();
        for (int index = 0; index < count; index++) {
            AccessibilityNodeInfo child = node.getChild(index);
            if (child == null) throw new IllegalStateException();
            find(child, depth + 1);
        }
    }

    static String perform(UiAutomation automation, String[] args) throws Exception {
        if (args.length != 1 || Build.VERSION.SDK_INT < 30) throw new IllegalArgumentException();
        AccessibilityAction action;
        Bundle options = null;
        if (args[0].equals("--ime-action")) {
            action = AccessibilityAction.ACTION_IME_ENTER;
        } else if (args[0].equals("--replace-text") && Build.VERSION.SDK_INT >= 33) {
            action = AccessibilityAction.ACTION_SET_TEXT;
            DataInputStream input = new DataInputStream(System.in);
            int length = input.readInt();
            if (length < 0 || length > 65536) throw new IllegalArgumentException();
            byte[] bytes = new byte[length];
            input.readFully(bytes);
            String text = StandardCharsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(bytes)).toString();
            if (text.indexOf('\0') >= 0) throw new IllegalArgumentException();
            options = new Bundle();
            options.putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, text);
        } else {
            throw new IllegalArgumentException();
        }
        int windowID = TouchMap.activeRoot(automation).getWindowId();
        List<AccessibilityWindowInfo> windows = automation.getWindows();
        AccessibilityWindowInfo app = null;
        for (AccessibilityWindowInfo window : windows) {
            if (window.getId() == windowID && window.isActive() && window.isFocused()
                    && window.getType() == AccessibilityWindowInfo.TYPE_APPLICATION
                    && window.getDisplayId() == Display.DEFAULT_DISPLAY) app = window;
        }
        if (app == null) return "no-window";
        AccessibilityServiceInfo info = automation.getServiceInfo();
        info.flags &= ~AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS;
        automation.setServiceInfo(info);
        if (Build.VERSION.SDK_INT >= 34) automation.clearCache();
        AccessibilityNodeInfo root = TouchMap.activeRoot(automation);
        if (root.getWindowId() != windowID) return "no-window";
        FocusedField search = new FocusedField();
        search.find(root, 0);
        AccessibilityNodeInfo field = search.focused;
        if (field == null || field.getWindowId() != root.getWindowId()) return "no-focus";
        if (!field.refresh() || !field.isFocused() || field.getWindowId() != windowID) return "stale";
        if (!field.isEnabled() || !field.isEditable() || !field.isVisibleToUser()) return "not-editable";
        Rect bounds = new Rect();
        field.getBoundsInScreen(bounds);
        Region region = new Region();
        app.getRegionInScreen(region);
        if (bounds.isEmpty() || !region.contains(bounds.centerX(), bounds.centerY())) return "not-editable";
        for (AccessibilityWindowInfo window : windows) {
            if (window == app || window.getLayer() < app.getLayer()
                    || window.getType() == AccessibilityWindowInfo.TYPE_INPUT_METHOD) continue;
            window.getRegionInScreen(region);
            if (region.op(bounds, Region.Op.INTERSECT)) return "not-editable";
        }
        if (!field.getActionList().contains(action)) return "unsupported";
        boolean secure = field.isPassword();
        if (!field.performAction(action.getId(), options)) return "rejected";
        if (options == null) return "applied";
        // Virtual accessibility nodes can echo the requested value before the
        // framework processes formatters and focus changes.
        android.os.SystemClock.sleep(250);
        if (!field.refresh() || !field.isFocused() || field.getWindowId() != windowID
                || !field.isEditable() || !field.isEnabled() || !field.isVisibleToUser()) return "unconfirmed";
        if (secure != field.isPassword()) return "unconfirmed";
        if (secure) return "applied";
        CharSequence expected = options.getCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE);
        // ACTION_SET_TEXT places the cursor at the end. Flutter predicts the
        // value even when all input is filtered out, leaving the old cursor.
        int cursor = field.getTextSelectionEnd();
        if (cursor >= 0 && cursor != expected.length()) return "unconfirmed";
        CharSequence actual = field.isShowingHintText() ? null : field.getText();
        return android.text.TextUtils.equals(expected, actual == null ? "" : actual) ? "applied" : "unconfirmed";
    }
}
