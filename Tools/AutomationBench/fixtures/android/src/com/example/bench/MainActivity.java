package com.example.bench;

import android.app.Activity;
import android.app.Dialog;
import android.graphics.Color;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.text.Editable;
import android.text.TextWatcher;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowInsets;
import android.webkit.JavascriptInterface;
import android.webkit.WebView;
import android.widget.ArrayAdapter;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.ScrollView;
import android.widget.Switch;
import android.widget.TextView;

import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.Iterator;
import java.util.List;

/**
 * The benchmark fixture with classic Android views: a scroll view of nested linear layouts, a
 * {@code ListView} of 200 rows, a dialog with a text field. The {@code webview} flavour (decided by
 * the package name) adds a {@code WebView} beside the native controls and a full-screen web page
 * that covers them. See {@code Tools/AutomationBench/README.md} for the contract every fixture
 * shares; the iOS fixtures show the same screens.
 */
public class MainActivity extends Activity {
    static final int ROWS = 200;
    static final String[] NAMES = {"Alpha", "Bravo", "Charlie", "Delta", "Echo"};
    static final int DELAY_MS = 450;

    private final Handler main = new Handler(Looper.getMainLooper());
    private FrameLayout root;
    private TextView homeStatus;
    private String screen = "home";
    private boolean webFlavour;
    private WebView overlay;
    private List<String> order = new ArrayList<>(Arrays.asList(NAMES));

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        BenchLog.open(this);
        BenchLog.launch();
        webFlavour = getPackageName().endsWith("webview");
        root = new FrameLayout(this);
        root.setBackgroundColor(Color.WHITE);
        // Android 15 draws an app that targets it edge to edge. Keep every screen clear of the system
        // bars: a label under a tall status bar (one with a display cutout) is hidden from
        // accessibility clients, and drivers that skip hidden views then cannot find it.
        root.setOnApplyWindowInsetsListener(new View.OnApplyWindowInsetsListener() {
            @Override public WindowInsets onApplyWindowInsets(View view, WindowInsets insets) {
                view.setPadding(insets.getSystemWindowInsetLeft(), insets.getSystemWindowInsetTop(),
                    insets.getSystemWindowInsetRight(), insets.getSystemWindowInsetBottom());
                return insets.consumeSystemWindowInsets();
            }
        });
        setContentView(root);
        showHome();
    }

    // -- helpers -------------------------------------------------------------------------------

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }

    private int id(String name) {
        return getResources().getIdentifier(name, "id", getPackageName());
    }

    private Button button(String text, String name, final Runnable action) {
        Button button = new Button(this);
        button.setText(text);
        button.setAllCaps(false);
        button.setId(id(name));
        button.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View view) { action.run(); }
        });
        return button;
    }

    private TextView label(String text, String name) {
        TextView view = new TextView(this);
        view.setText(text);
        view.setTextSize(18);
        view.setId(id(name));
        return view;
    }

    private LinearLayout column() {
        LinearLayout layout = new LinearLayout(this);
        layout.setOrientation(LinearLayout.VERTICAL);
        layout.setPadding(dp(16), dp(16), dp(16), dp(16));
        return layout;
    }

    private void setScreen(View content, String name) {
        root.removeAllViews();
        root.addView(content, new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        screen = name;
    }

    private void goHome() {
        showHome();
        BenchLog.screen("home");
    }

    @Override
    public void onBackPressed() {
        if (overlay != null) {
            closeOverlay();
        } else if (!screen.equals("home")) {
            goHome();
        } else {
            super.onBackPressed();
        }
    }

    // -- home ----------------------------------------------------------------------------------

    private void showHome() {
        LinearLayout content = column();
        homeStatus = label("Ready", "status");
        content.addView(homeStatus);

        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.addView(button("Apply now", "btn_now", new Runnable() {
            @Override public void run() {
                int n = BenchLog.tap("btn_now");
                homeStatus.setText("Now " + n);
                BenchLog.state("btn_now", "status", "Now " + n);
            }
        }));
        row.addView(button("Apply later", "btn_later", new Runnable() {
            @Override public void run() {
                final int n = BenchLog.tap("btn_later");
                main.postDelayed(new Runnable() {
                    @Override public void run() {
                        homeStatus.setText("Later " + n);
                        BenchLog.state("btn_later", "status", "Later " + n);
                    }
                }, DELAY_MS);
            }
        }));
        if (webFlavour) {
            row.addView(button("Show export page", "btn_overlay", new Runnable() {
                @Override public void run() { showOverlay(); }
            }));
        }
        content.addView(row);

        if (webFlavour) {
            WebView web = new WebView(this);
            web.getSettings().setJavaScriptEnabled(true);
            web.addJavascriptInterface(new PageBridge(false), "bench");
            web.loadUrl("file:///android_asset/page.html");
            content.addView(web, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f));
            setScreen(content, "home");
            return;
        }

        Switch flag = new Switch(this);
        flag.setText("Notifications");
        flag.setId(id("sw_flag"));
        flag.setTextSize(18);
        flag.setOnCheckedChangeListener(new android.widget.CompoundButton.OnCheckedChangeListener() {
            @Override public void onCheckedChanged(android.widget.CompoundButton view, boolean on) {
                BenchLog.tap("sw_flag");
                String text = on ? "Flag on" : "Flag off";
                homeStatus.setText(text);
                BenchLog.state("sw_flag", "status", text, "value", on);
            }
        });
        content.addView(flag);

        final LinearLayout lane = new LinearLayout(this);
        final Button moving = button("Slide", "btn_moving", new Runnable() {
            @Override public void run() { }
        });
        moving.setOnClickListener(new View.OnClickListener() {
            private boolean right;
            @Override public void onClick(View view) {
                int n = BenchLog.tap("btn_moving");
                right = !right;
                float distance = lane.getWidth() - moving.getWidth();
                moving.animate().translationX(right ? distance : 0).setDuration(300).start();
                homeStatus.setText("Moved " + n);
                BenchLog.state("btn_moving", "status", "Moved " + n, "right", right);
            }
        });
        lane.addView(moving);
        content.addView(lane);

        content.addView(button("Open details", "nav_details", new Runnable() {
            @Override public void run() { BenchLog.tap("nav_details"); showDetails(); BenchLog.screen("details"); }
        }));
        content.addView(button("Open list", "nav_list", new Runnable() {
            @Override public void run() { BenchLog.tap("nav_list"); showList(); BenchLog.screen("list"); }
        }));
        content.addView(button("Duplicates", "nav_dups", new Runnable() {
            @Override public void run() { BenchLog.tap("nav_dups"); showDups(); BenchLog.screen("dups"); }
        }));
        content.addView(button("Reorder", "nav_reorder", new Runnable() {
            @Override public void run() { BenchLog.tap("nav_reorder"); showReorder(); BenchLog.screen("reorder"); }
        }));
        content.addView(button("Open sheet", "btn_sheet", new Runnable() {
            @Override public void run() { BenchLog.tap("btn_sheet"); showSheet(); BenchLog.screen("sheet"); }
        }));
        ScrollView scroll = new ScrollView(this);
        scroll.setId(id("home_scroll"));
        scroll.addView(content);
        setScreen(scroll, "home");
    }

    // -- the other screens ---------------------------------------------------------------------

    private LinearLayout screen(String statusName, String initial, final String closeName, String closeText) {
        LinearLayout layout = column();
        layout.addView(label(initial, statusName));
        layout.addView(button(closeText, closeName, new Runnable() {
            @Override public void run() { BenchLog.tap(closeName); goHome(); }
        }));
        return layout;
    }

    private TextView statusOf(LinearLayout layout) {
        return (TextView) layout.getChildAt(0);
    }

    private void showDetails() {
        LinearLayout layout = screen("detail_title", "Details", "btn_detail_back", "Close details");
        layout.addView(label("Detail 1", "detail_value"), 1);
        setScreen(layout, "details");
    }

    private void showList() {
        final LinearLayout layout = screen("list_status", "No row picked", "btn_list_back", "Close list");
        final TextView status = statusOf(layout);
        List<String> rows = new ArrayList<>();
        for (int i = 0; i < ROWS; i++) {
            rows.add("Row " + i);
        }
        ListView list = new ListView(this);
        list.setId(id("list"));
        list.setAdapter(new ArrayAdapter<String>(this, android.R.layout.simple_list_item_1, rows) {
            @Override public View getView(int position, View convert, ViewGroup parent) {
                View view = super.getView(position, convert, parent);
                view.setId(id("row_" + position));
                return view;
            }
        });
        list.setOnItemClickListener(new android.widget.AdapterView.OnItemClickListener() {
            @Override public void onItemClick(android.widget.AdapterView<?> parent, View view, int position, long rowId) {
                BenchLog.tap("row_" + position);
                String text = "Picked row " + position;
                status.setText(text);
                BenchLog.state("row_" + position, "status", text);
            }
        });
        layout.addView(list, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f));
        setScreen(layout, "list");
    }

    private void showDups() {
        final LinearLayout layout = screen("dup_status", "No edit", "btn_dups_back", "Close duplicates");
        final TextView status = statusOf(layout);
        String[] names = {"A", "B", "C"};
        for (int k = 0; k < names.length; k++) {
            final int index = k;
            LinearLayout row = new LinearLayout(this);
            TextView caption = new TextView(this);
            caption.setText("Item " + names[k]);
            caption.setTextSize(18);
            row.addView(caption, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
            row.addView(button("Edit", "dup_" + k, new Runnable() {
                @Override public void run() {
                    BenchLog.tap("dup_" + index);
                    status.setText("Edited " + index);
                    BenchLog.state("dup_" + index, "status", "Edited " + index);
                }
            }));
            layout.addView(row);
        }
        setScreen(layout, "dups");
    }

    private void showReorder() {
        final LinearLayout layout = screen("order_status", "Not picked", "btn_reorder_back", "Close reorder");
        final TextView status = statusOf(layout);
        final LinearLayout items = new LinearLayout(this);
        items.setOrientation(LinearLayout.VERTICAL);
        layout.addView(items);
        layout.addView(button("Reverse order", "btn_shuffle", new Runnable() {
            @Override public void run() {
                BenchLog.tap("btn_shuffle");
                Collections.reverse(order);
                fillItems(items, status);
                BenchLog.state("btn_shuffle", "order", new ArrayList<>(order));
            }
        }));
        fillItems(items, status);
        setScreen(layout, "reorder");
    }

    private void fillItems(LinearLayout items, final TextView status) {
        items.removeAllViews();
        for (final String name : order) {
            items.addView(button(name, "item_" + name, new Runnable() {
                @Override public void run() {
                    BenchLog.tap("item_" + name);
                    status.setText("Picked " + name);
                    BenchLog.state("item_" + name, "status", "Picked " + name, "order", new ArrayList<>(order));
                }
            }));
        }
    }

    private void showSheet() {
        final Dialog dialog = new Dialog(this);
        dialog.requestWindowFeature(Window.FEATURE_NO_TITLE);
        LinearLayout layout = column();
        TextView heading = new TextView(this);
        heading.setText("Add a note");
        heading.setTextSize(20);
        layout.addView(heading);
        final EditText field = new EditText(this);
        field.setHint("Note");
        field.setSingleLine(true);
        field.setId(id("sheet_field"));
        final TextView echo = label("Typed: ", "sheet_echo");
        field.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int a, int b, int c) { }
            @Override public void onTextChanged(CharSequence s, int a, int b, int c) { }
            @Override public void afterTextChanged(Editable s) {
                echo.setText("Typed: " + s);
                BenchLog.state("sheet_field", "text", s.toString());
            }
        });
        layout.addView(field);
        layout.addView(echo);
        layout.addView(button("Done", "btn_sheet_done", new Runnable() {
            @Override public void run() {
                BenchLog.tap("btn_sheet_done");
                String text = "Note: " + field.getText();
                homeStatus.setText(text);
                dialog.dismiss();
                BenchLog.state("btn_sheet_done", "status", text);
                BenchLog.screen("home");
            }
        }));
        dialog.setContentView(layout);
        dialog.show();
        dialog.getWindow().setLayout(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        dialog.getWindow().setGravity(Gravity.BOTTOM);
    }

    // -- web -----------------------------------------------------------------------------------

    private void showOverlay() {
        BenchLog.tap("btn_overlay");
        overlay = new WebView(this);
        overlay.setBackgroundColor(Color.WHITE);
        overlay.getSettings().setJavaScriptEnabled(true);
        overlay.addJavascriptInterface(new PageBridge(true), "bench");
        overlay.loadUrl("file:///android_asset/export.html");
        root.addView(overlay, new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        BenchLog.screen("export");
    }

    private void closeOverlay() {
        if (overlay != null) {
            root.removeView(overlay);
            overlay.destroy();
            overlay = null;
        }
        BenchLog.screen("home");
    }

    /** Receives {@code {event, control, ...}} messages from the pages and writes them to the log. */
    private final class PageBridge {
        private final boolean exportPage;

        PageBridge(boolean exportPage) { this.exportPage = exportPage; }

        @JavascriptInterface
        public void post(String json) {
            try {
                JSONObject body = new JSONObject(json);
                String event = body.getString("event");
                String control = body.optString("control");
                if (event.equals("tap")) {
                    BenchLog.tap(control);
                } else if (event.equals("state")) {
                    List<Object> pairs = new ArrayList<>();
                    Iterator<String> keys = body.keys();
                    while (keys.hasNext()) {
                        String key = keys.next();
                        if (!key.equals("event") && !key.equals("control")) {
                            pairs.add(key);
                            pairs.add(body.get(key));
                        }
                    }
                    BenchLog.state(control, pairs.toArray());
                } else if (event.equals("close") && exportPage) {
                    main.post(new Runnable() {
                        @Override public void run() { closeOverlay(); }
                    });
                }
            } catch (JSONException ignored) {
                // A malformed message shows up as a missing event.
            }
        }
    }
}
