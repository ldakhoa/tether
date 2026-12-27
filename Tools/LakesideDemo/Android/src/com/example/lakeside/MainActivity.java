package com.example.lakeside;

import android.Manifest;
import android.app.Activity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.res.ColorStateList;
import android.content.res.Configuration;
import android.graphics.Color;
import android.graphics.Insets;
import android.graphics.Outline;
import android.graphics.Typeface;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.InsetDrawable;
import android.graphics.drawable.RippleDrawable;
import android.location.Location;
import android.location.LocationListener;
import android.location.LocationManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.text.Editable;
import android.text.InputType;
import android.text.TextWatcher;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewOutlineProvider;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.webkit.JavascriptInterface;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.ImageButton;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import java.io.IOException;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public final class MainActivity extends Activity {
    private static final int ACCENT = 0xFF105BFF;
    private static final int FAVORITE = 0xFFFF3B5C;
    private static final int MATCH = ViewGroup.LayoutParams.MATCH_PARENT;
    private static final int WRAP = ViewGroup.LayoutParams.WRAP_CONTENT;
    private static final String[] PHOTO_CAPTIONS = {
        "Wooden cabin on a lake below the mountains",
        "Rowing boat on a turquoise mountain lake",
    };
    private static final int[] PHOTOS = { R.drawable.cabin, R.drawable.lake };
    private static final ExecutorService WORKER = Executors.newCachedThreadPool();
    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static final int ASK_NOTIFICATIONS = 1;
    private static final int ASK_LOCATION = 2;
    private static final String CRASH_MESSAGE = "Lakeside demo crash (lakeside-demo://crash)";
    private static MainActivity current;

    private DemoState state;
    private Palette palette;
    private FrameLayout root;
    private int topInset;
    private int bottomInset;
    private View topBar;
    private LinearLayout sheet;
    private LinearLayout sheetContent;
    private PinnedSheet pinned;
    private LinearLayout staysContent;
    private ImageButton favoriteButton;
    private ImageView photoView;
    private LinearLayout dots;
    private TextView signInError;
    private Button signInButton;
    private FrameLayout.LayoutParams dotsParams;
    private Button reminderButton;
    private Button distanceButton;
    private LocationListener locationListener;
    private boolean started;
    private boolean wide;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        state = DemoState.shared();
        state.storage = new Storage(this);
        // The activity is created again when the device's or the app's language changes.
        Texts.readSystem(getResources().getConfiguration());
        Texts.use(state.options.language);
        if (savedInstanceState == null || state.generation == 0) startFrom(getIntent());
        Window window = getWindow();
        if (Build.VERSION.SDK_INT >= 30) {
            window.setDecorFitsSystemWindows(false);
        }
        window.setStatusBarColor(Color.TRANSPARENT);
        window.setNavigationBarColor(Color.TRANSPARENT);
        window.setNavigationBarContrastEnforced(false);
        window.setStatusBarContrastEnforced(false);
        root = new FrameLayout(this);
        root.setOnApplyWindowInsetsListener(this::onInsets);
        setContentView(root);
        current = this;
        render();
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        Texts.readSystem(getResources().getConfiguration());
        boolean changed = false;
        if (intent.hasExtra("tether.arguments")) {
            state.launch(DemoOptions.fromLaunchArguments(intent.getStringArrayExtra("tether.arguments")));
            changed = true;
        }
        if (follow(intent)) changed = true;
        if (changed) render();
    }

    /** Follows a lakeside-demo:// link or an opened reminder; true when the screen changed. */
    private boolean follow(Intent intent) {
        if (intent == null) return false;
        if (Reminders.ACTION_OPEN_TRIP.equals(intent.getAction())) {
            Events.info("reminder opened");
            state.show(DemoOptions.StartScreen.TRIP);
            return true;
        }
        switch (state.open(intent.getData())) {
            case CHANGED:
                return true;
            case CRASH:
                // Thrown from the main looper, outside any lifecycle call, so the crash report
                // shows this message and nothing of the activity's state.
                MAIN.post(() -> {
                    throw new RuntimeException(CRASH_MESSAGE);
                });
                return false;
            default:
                return false;
        }
    }

    @Override
    protected void onStart() {
        super.onStart();
        started = true;
        updateLocationTracking();
    }

    @Override
    protected void onStop() {
        started = false;
        updateLocationTracking();
        super.onStop();
    }

    @Override
    protected void onResume() {
        super.onResume();
        current = this;
    }

    @Override
    protected void onDestroy() {
        if (current == this) current = null;
        super.onDestroy();
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        if (state.screen == DemoState.Screen.LISTING || state.screen == DemoState.Screen.RULES) {
            goBack();
            return;
        }
        super.onBackPressed();
    }

    private void startFrom(Intent intent) {
        String[] arguments = intent == null ? null : intent.getStringArrayExtra("tether.arguments");
        state.launch(DemoOptions.fromLaunchArguments(arguments));
        follow(intent);
    }

    private static void refreshCurrent(boolean full) {
        MainActivity activity = current;
        if (activity == null) return;
        if (full) {
            activity.render();
        } else if (activity.state.screen == DemoState.Screen.SIGN_IN) {
            activity.updateSignIn();
        } else if (activity.state.screen == DemoState.Screen.LISTING) {
            activity.renderSheet();
        }
    }

    private boolean isDark() {
        switch (state.options.appearance) {
            case DARK: return true;
            case LIGHT: return false;
            default:
                int mode = getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK;
                return mode == Configuration.UI_MODE_NIGHT_YES;
        }
    }

    /**
     * Whether the screen shows the photo and the sheet side by side: a tablet, an open foldable or
     * a phone on its side. Phones held upright keep one column. The same rule as the iOS app's.
     */
    private boolean isWide() {
        Configuration configuration = getResources().getConfiguration();
        int width = configuration.screenWidthDp;
        int height = configuration.screenHeightDp;
        return width > height || width >= 700;
    }

    /** Too little height for a sheet's usual spacing: a phone on its side. */
    private boolean isShort() {
        return getResources().getConfiguration().screenHeightDp < 480;
    }

    private void render() {
        Texts.use(state.options.language);
        Reminders.renameChannel(this);
        palette = new Palette(isDark());
        wide = isWide();
        root.removeAllViews();
        topBar = null;
        sheet = null;
        sheetContent = null;
        pinned = null;
        staysContent = null;
        favoriteButton = null;
        photoView = null;
        dots = null;
        signInError = null;
        signInButton = null;
        dotsParams = null;
        reminderButton = null;
        distanceButton = null;
        hideKeyboard();
        root.setBackgroundColor(state.screen == DemoState.Screen.STAYS ? palette.group : palette.sheet);
        switch (state.screen) {
            case SIGN_IN: buildSignIn(); break;
            case STAYS: buildStays(); break;
            case RULES: buildRules(); break;
            default: buildListing(); break;
        }
        applySystemBars();
        applyInsets();
        root.requestApplyInsets();
        if (root.getChildCount() > 0) {
            View content = root.getChildAt(0);
            content.setAlpha(0f);
            content.animate().alpha(1f).setDuration(200).start();
        }
        updateLocationTracking();
    }

    private WindowInsets onInsets(View view, WindowInsets insets) {
        int top;
        int bottom;
        if (Build.VERSION.SDK_INT >= 30) {
            Insets bars = insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
            Insets ime = insets.getInsets(WindowInsets.Type.ime());
            top = bars.top;
            bottom = Math.max(bars.bottom, ime.bottom);
        } else {
            top = legacyTopInset(insets);
            bottom = legacyBottomInset(insets);
        }
        if (top != topInset || bottom != bottomInset) {
            topInset = top;
            bottomInset = bottom;
            applyInsets();
        }
        return insets;
    }

    @SuppressWarnings("deprecation")
    private static int legacyTopInset(WindowInsets insets) {
        return insets.getSystemWindowInsetTop();
    }

    @SuppressWarnings("deprecation")
    private static int legacyBottomInset(WindowInsets insets) {
        return insets.getSystemWindowInsetBottom();
    }

    private void applyInsets() {
        if (topBar != null) {
            FrameLayout.LayoutParams params = (FrameLayout.LayoutParams) topBar.getLayoutParams();
            params.topMargin = topInset + dp(4);
            topBar.setLayoutParams(params);
        }
        if (dotsParams != null && wide) {
            dotsParams.bottomMargin = dp(16) + bottomInset;
            dots.setLayoutParams(dotsParams);
        }
        if (sheet != null && wide) {
            // The sheet's column is at most 420 dp wide, centred in the right half.
            int pane = dp(getResources().getConfiguration().screenWidthDp / 2f);
            int side = Math.max(dp(32), (pane - dp(420)) / 2);
            // A phone on its side gives up some of the space above and below, most of all where
            // there is much to show.
            int top = 24;
            int bottom = 24;
            if (isShort()) {
                // Sign in's form is small enough to stay centred between the usual margins.
                if (state.screen != DemoState.Screen.SIGN_IN) bottom = 20;
                if (state.screen == DemoState.Screen.RULES) bottom = 12;
                if (state.screen == DemoState.Screen.LISTING && state.sheet == DemoState.Sheet.TRIP) top = bottom = 8;
                // The keyboard is up: there is room for the field being typed in and the button.
                if (bottomInset > dp(120)) {
                    top = 0;
                    bottom = 4;
                }
            }
            sheet.setPadding(side, topInset + dp(top), side, bottomInset + dp(bottom));
        } else if (sheet != null) {
            sheet.setPadding(dp(20), dp(24), dp(20), dp(16) + bottomInset);
        }
        if (staysContent != null) staysContent.setPadding(dp(20), topInset + dp(12), dp(20), bottomInset + dp(16));
    }

    @SuppressWarnings("deprecation")
    private void applySystemBars() {
        // Side by side the status bar also crosses the sheet, so its icons follow the appearance.
        boolean darkStatusIcons = (state.screen == DemoState.Screen.STAYS || wide) && !palette.dark;
        boolean darkNavigationIcons = !palette.dark;
        View decor = getWindow().getDecorView();
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController controller = decor.getWindowInsetsController();
            if (controller == null) controller = getWindow().getInsetsController();
            if (controller != null) {
                int mask = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                    | WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
                int value = (darkStatusIcons ? WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS : 0)
                    | (darkNavigationIcons ? WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS : 0);
                controller.setSystemBarsAppearance(value, mask);
            }
        } else {
            int flags = View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION;
            if (darkStatusIcons) flags |= View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR;
            if (darkNavigationIcons) flags |= View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR;
            decor.setSystemUiVisibility(flags);
        }
    }

    private void buildPhotoScreen(boolean actions) {
        if (wide) {
            buildWidePhotoScreen(actions);
            return;
        }
        LinearLayout column = new LinearLayout(this);
        column.setOrientation(LinearLayout.VERTICAL);
        root.addView(column, new FrameLayout.LayoutParams(MATCH, MATCH));

        column.addView(buildPhoto(), new LinearLayout.LayoutParams(MATCH, 0, 1f));

        sheet = new LinearLayout(this);
        sheet.setOrientation(LinearLayout.VERTICAL);
        GradientDrawable background = new GradientDrawable();
        background.setColor(palette.sheet);
        float radius = dp(28);
        background.setCornerRadii(new float[] { radius, radius, radius, radius, 0, 0, 0, 0 });
        sheet.setBackground(background);
        LinearLayout.LayoutParams sheetParams = new LinearLayout.LayoutParams(MATCH, WRAP);
        sheetParams.topMargin = -dp(28);
        column.addView(sheet, sheetParams);

        sheetContent = new SheetContent(this, false);
        sheetContent.setOrientation(LinearLayout.VERTICAL);
        sheetContent.setMinimumHeight(dp(300));
        sheet.addView(sheetContent, new LinearLayout.LayoutParams(MATCH, WRAP));

        if (actions) {
            topBar = buildTopBar();
            root.addView(topBar, new FrameLayout.LayoutParams(MATCH, WRAP, Gravity.TOP));
        }
    }

    /** The photo in the left half, edge to edge, and the sheet centred in the right half. */
    private void buildWidePhotoScreen(boolean actions) {
        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        root.addView(row, new FrameLayout.LayoutParams(MATCH, MATCH));

        FrameLayout photo = (FrameLayout) buildPhoto();
        row.addView(photo, new LinearLayout.LayoutParams(0, MATCH, 1f));
        if (actions) {
            topBar = buildTopBar();
            photo.addView(topBar, new FrameLayout.LayoutParams(MATCH, WRAP, Gravity.TOP));
        }

        sheet = new LinearLayout(this);
        sheet.setOrientation(LinearLayout.VERTICAL);
        sheet.setGravity(Gravity.CENTER_VERTICAL);
        sheet.setBackgroundColor(palette.sheet);

        // The column is held to the height of the screen, so that a screen's button stays in view
        // and what is above it scrolls (see PinnedSheet). House rules on a tall screen is the one
        // exception: its button is part of a web page, which scrolls with the rest there.
        boolean rules = state.screen == DemoState.Screen.RULES;
        boolean bounded = !rules || isShort();
        if (bounded) {
            row.addView(sheet, new LinearLayout.LayoutParams(0, MATCH, 1f));
        } else {
            ScrollView scroll = new ScrollView(this);
            scroll.setFillViewport(true);
            scroll.setVerticalScrollBarEnabled(false);
            scroll.setBackgroundColor(palette.sheet);
            row.addView(scroll, new LinearLayout.LayoutParams(0, MATCH, 1f));
            scroll.addView(sheet, new FrameLayout.LayoutParams(MATCH, MATCH));
        }

        sheetContent = new SheetContent(this, bounded);
        sheetContent.setOrientation(LinearLayout.VERTICAL);
        sheetContent.setMinimumHeight(dp(300));
        sheet.addView(sheetContent, new LinearLayout.LayoutParams(MATCH, rules && bounded ? MATCH : WRAP));
    }

    /**
     * Where a sheet's content goes, ahead of its button: the sheet itself in one column, and side by
     * side a column of its own that scrolls above the button when the screen is too short for both.
     */
    private LinearLayout beginBody() {
        if (!wide) return sheetContent;
        LinearLayout body = new LinearLayout(this);
        body.setOrientation(LinearLayout.VERTICAL);
        ScrollView scroll = new ScrollView(this);
        scroll.setVerticalScrollBarEnabled(false);
        scroll.setVerticalFadingEdgeEnabled(true);
        scroll.setFadingEdgeLength(dp(16));
        scroll.addView(body, new FrameLayout.LayoutParams(MATCH, WRAP));
        pinned = new PinnedSheet(this, scroll, dp(4), dp(56));
        sheetContent.addView(pinned, new LinearLayout.LayoutParams(MATCH, WRAP));
        return body;
    }

    /**
     * A sheet's main button, {@code gap} dp under the content: right after it, or with
     * {@code atBottom} at the bottom of the sheet however little is above.
     */
    private void addAction(Button button, int gap, boolean atBottom) {
        if (wide) {
            pinned.setAction(button, dp(52), dp(gap), atBottom ? sheetContent.getMinimumHeight() : 0, atBottom);
            return;
        }
        if (!atBottom) {
            add(sheetContent, button, MATCH, dp(52), gap);
            return;
        }
        sheetContent.addView(new View(this), new LinearLayout.LayoutParams(MATCH, dp(gap)));
        sheetContent.addView(new View(this), new LinearLayout.LayoutParams(MATCH, 0, 1f));
        add(sheetContent, button, MATCH, dp(52), 0);
    }

    private View buildPhoto() {
        FrameLayout frame = new FrameLayout(this);
        frame.setBackgroundColor(0xFF2C4A3E);

        photoView = new ImageView(this);
        photoView.setId(R.id.photo_pager);
        photoView.setScaleType(ImageView.ScaleType.CENTER_CROP);
        frame.addView(photoView, new FrameLayout.LayoutParams(MATCH, MATCH));

        View shade = new View(this);
        GradientDrawable gradient = new GradientDrawable();
        gradient.setOrientation(GradientDrawable.Orientation.TOP_BOTTOM);
        if (wide && !palette.dark) {
            // Side by side the status bar's icons are dark (they also cross the white sheet), so
            // the top of the photo fades towards white to keep the ones over it readable.
            gradient.setColors(new int[] { 0xE6FFFFFF, 0xA6FFFFFF, 0x00FFFFFF, 0x00021126, 0x4D021126 }, new float[] { 0f, 0.07f, 0.2f, 0.73f, 1f });
        } else {
            gradient.setColors(new int[] { 0x6B0B182C, 0x000B182C, 0x00021126, 0x4D021126 }, new float[] { 0f, 0.38f, 0.73f, 1f });
        }
        shade.setBackground(gradient);
        shade.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        frame.addView(shade, new FrameLayout.LayoutParams(MATCH, MATCH));

        dots = new LinearLayout(this);
        dots.setOrientation(LinearLayout.HORIZONTAL);
        dots.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS);
        for (int index = 0; index < PHOTOS.length; index++) {
            View dot = new View(this);
            LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(dp(6), dp(6));
            if (index > 0) params.leftMargin = dp(6);
            dots.addView(dot, params);
        }
        dotsParams = new FrameLayout.LayoutParams(WRAP, WRAP, Gravity.BOTTOM | Gravity.CENTER_HORIZONTAL);
        dotsParams.bottomMargin = wide ? dp(16) + bottomInset : dp(28 + 16);
        frame.addView(dots, dotsParams);

        final float[] start = new float[2];
        frame.setOnTouchListener((view, event) -> {
            switch (event.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    start[0] = event.getX();
                    start[1] = event.getY();
                    return true;
                case MotionEvent.ACTION_UP:
                    float dx = event.getX() - start[0];
                    float dy = event.getY() - start[1];
                    if (Math.abs(dx) > dp(40) && Math.abs(dx) > Math.abs(dy)) {
                        showPhoto(state.photo + (dx < 0 ? 1 : -1), true);
                    } else {
                        view.performClick();
                    }
                    return true;
                default:
                    return true;
            }
        });
        showPhoto(state.photo, false);
        return frame;
    }

    private void showPhoto(int index, boolean animated) {
        int next = Math.max(0, Math.min(PHOTOS.length - 1, index));
        if (animated && next == state.photo) return;
        state.photo = next;
        if (photoView == null) return;
        photoView.setImageResource(PHOTOS[next]);
        if (state.options.auditFaults) {
            // One of the audit's faults: the photo is exposed to accessibility with no label.
            photoView.setContentDescription(null);
            photoView.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_YES);
        } else {
            photoView.setContentDescription(Texts.photo(next + 1, PHOTOS.length) + Texts.sentence() + Texts.t(PHOTO_CAPTIONS[next]));
        }
        if (animated) {
            photoView.setAlpha(0.35f);
            photoView.animate().alpha(1f).setDuration(240).start();
        }
        for (int position = 0; position < dots.getChildCount(); position++) {
            GradientDrawable dot = new GradientDrawable();
            dot.setShape(GradientDrawable.OVAL);
            dot.setColor(position == next ? Color.WHITE : 0x80FFFFFF);
            dots.getChildAt(position).setBackground(dot);
        }
    }

    private View buildTopBar() {
        LinearLayout bar = new LinearLayout(this);
        bar.setOrientation(LinearLayout.HORIZONTAL);
        bar.setGravity(Gravity.CENTER_VERTICAL);
        bar.setPadding(dp(10), 0, dp(10), 0);

        ImageButton back = chip(R.drawable.ic_back, "Back", R.id.back, false);
        back.setOnClickListener(view -> goBack());
        bar.addView(back);

        bar.addView(new View(this), new LinearLayout.LayoutParams(0, 1, 1f));
        if (state.screen == DemoState.Screen.RULES) return bar;

        boolean small = state.options.smallSaveButton || state.options.auditFaults;
        favoriteButton = chip(R.drawable.ic_heart, "Save to favorites", R.id.save_favorite, small);
        favoriteButton.setOnClickListener(view -> toggleFavorite());
        bar.addView(favoriteButton);
        updateFavorite();
        return bar;
    }

    private ImageButton chip(int icon, String label, int id, boolean small) {
        ImageButton button = new ImageButton(this);
        button.setId(id);
        button.setContentDescription(Texts.t(label));
        button.setImageResource(icon);
        button.setScaleType(ImageView.ScaleType.FIT_CENTER);
        int visual = small ? dp(24) : dp(36);
        int touch = small ? visual : dp(48);
        int inset = (touch - visual) / 2;
        GradientDrawable circle = new GradientDrawable();
        circle.setShape(GradientDrawable.OVAL);
        circle.setColor(palette.chip);
        Drawable shape = new InsetDrawable(circle, inset);
        button.setBackground(new RippleDrawable(ColorStateList.valueOf(palette.ripple), shape, shape));
        int padding = small ? dp(5) : inset + dp(9);
        button.setPadding(padding, padding, padding, padding);
        button.setImageTintList(ColorStateList.valueOf(palette.chipInk));
        button.setLayoutParams(new LinearLayout.LayoutParams(touch, touch));
        return button;
    }

    private void updateFavorite() {
        if (favoriteButton == null) return;
        boolean favorite = state.favorite;
        favoriteButton.setImageResource(favorite ? R.drawable.ic_heart_filled : R.drawable.ic_heart);
        favoriteButton.setImageTintList(ColorStateList.valueOf(favorite ? FAVORITE : palette.chipInk));
        favoriteButton.setSelected(favorite);
        if (Build.VERSION.SDK_INT >= 30) favoriteButton.setStateDescription(Texts.t(favorite ? "Saved" : "Not saved"));
    }

    private void buildSignIn() {
        buildPhotoScreen(false);
        sheetContent.setMinimumHeight(0);
        LinearLayout content = beginBody();

        TextView title = text("Welcome back", 28, 600, palette.ink);
        title.setId(R.id.sign_in_title);
        title.setAccessibilityHeading(true);
        title.setLetterSpacing(-0.02f);
        add(content, title, MATCH, WRAP, 0);

        EditText email = field("Email", R.id.email,
            InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_EMAIL_ADDRESS, EditorInfo.IME_ACTION_NEXT);
        email.setText(state.email);
        email.addTextChangedListener(new Watcher(value -> state.email = value));
        // Announce only the expected test states, never a user's field contents.
        email.addOnLayoutChangeListener((v, left, top, right, bottom, l, t, r, b) -> v.post(() -> {
            int[] pos = new int[2];
            v.getLocationOnScreen(pos);
            android.util.Log.i("TestField", "box " + (pos[0] + v.getWidth() / 2) + " " +
                (pos[1] + v.getHeight() / 2) + " " + v.getRootView().getWidth() + " " + v.getRootView().getHeight());
        }));
        email.addTextChangedListener(new Watcher(value -> {
            if ("a".equals(value)) android.util.Log.i("TestField", "first");
            if ("ab".equals(value)) android.util.Log.i("TestField", "pair");
            if ("ađổi".equals(value)) email.postDelayed(() -> {
                if (email.hasFocus() && "ađổi".contentEquals(email.getText()))
                    android.util.Log.i("TestField", "unicode");
            }, 1000);
        }));
        add(content, email, MATCH, dp(50), 18);

        EditText password = field("Password", R.id.password,
            InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD, EditorInfo.IME_ACTION_GO);
        password.setText(state.password);
        password.addTextChangedListener(new Watcher(value -> state.password = value));
        password.setOnEditorActionListener((view, action, event) -> {
            if (action == EditorInfo.IME_ACTION_GO) {
                signIn();
                return true;
            }
            return false;
        });
        add(content, password, MATCH, dp(50), 14);

        signInError = text("", 13, 500, palette.failInk);
        signInError.setId(R.id.sign_in_error);
        signInError.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        add(content, signInError, MATCH, WRAP, 12);

        signInButton = button("Sign in", R.id.sign_in, false, this::signIn);
        addAction(signInButton, 14, false);
        updateSignIn();
    }

    private void updateSignIn() {
        if (signInButton == null) return;
        signInButton.setText(Texts.t(state.signingIn ? "Signing in…" : "Sign in"));
        signInButton.setEnabled(!state.signingIn);
        signInError.setText(state.signInError == null ? "" : Texts.t(state.signInError));
        signInError.setVisibility(state.signInError == null ? View.GONE : View.VISIBLE);
    }

    private EditText field(String hint, int id, int inputType, int imeAction) {
        EditText field = new EditText(this);
        field.setId(id);
        field.setHint(Texts.t(hint));
        localize(field);
        field.setSingleLine(true);
        field.setInputType(inputType);
        field.setImeOptions(imeAction | EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        field.setTypeface(Typeface.DEFAULT);
        field.setTextSize(TypedValue.COMPLEX_UNIT_SP, 16);
        field.setTextColor(palette.ink);
        field.setHintTextColor(palette.caption);
        field.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        field.setPadding(dp(16), 0, dp(16), 0);
        GradientDrawable background = new GradientDrawable();
        background.setColor(palette.field);
        background.setStroke(Math.max(1, dp(1)), palette.fieldBorder);
        background.setCornerRadius(dp(12));
        field.setBackground(background);
        return field;
    }

    private void signIn() {
        if (state.signingIn) return;
        hideKeyboard();
        state.signInError = null;
        if (state.email.trim().isEmpty() || state.password.isEmpty()) {
            Events.error("sign_in failed reason=empty_fields");
            state.signInError = "Enter your email and password.";
            updateSignIn();
            return;
        }
        final boolean accepted = DemoState.acceptsCredentials(state.email, state.password);
        final String email = state.email.trim().toLowerCase(java.util.Locale.ROOT);
        state.signingIn = true;
        updateSignIn();
        final int generation = state.generation;
        MAIN.postDelayed(() -> {
            DemoState shared = DemoState.shared();
            if (generation != shared.generation) return;
            shared.signingIn = false;
            if (accepted) {
                Events.info("sign_in ok");
                if (shared.options.remember && shared.storage != null) {
                    shared.storage.storeSession(email);
                    Events.info("session stored");
                }
                shared.screen = DemoState.Screen.LISTING;
                shared.sheet = DemoState.Sheet.DETAILS;
                refreshCurrent(true);
            } else {
                Events.error("sign_in failed reason=wrong_credentials");
                shared.signInError = "Email or password is incorrect.";
                refreshCurrent(false);
            }
        }, 700);
    }

    private void hideKeyboard() {
        InputMethodManager manager = getSystemService(InputMethodManager.class);
        if (manager != null && root != null) manager.hideSoftInputFromWindow(root.getWindowToken(), 0);
    }

    private void buildListing() {
        buildPhotoScreen(true);
        renderSheet(false);
    }

    private void renderSheet() {
        renderSheet(true);
    }

    private void renderSheet(boolean animated) {
        if (sheetContent == null) return;
        sheetContent.removeAllViews();
        sheetContent.setGravity(Gravity.NO_GRAVITY);
        switch (state.sheet) {
            case OUTCOME:
                fillOutcome(state.outcome);
                break;
            case TRIP:
                fillTrip(state.tripCode);
                break;
            default:
                fillDetails(state.sheet == DemoState.Sheet.RESERVING);
                break;
        }
        if (animated && state.sheet != DemoState.Sheet.RESERVING && state.sheet != DemoState.Sheet.CONFIRMING) {
            sheetContent.setAlpha(0f);
            sheetContent.setTranslationY(dp(12));
            sheetContent.animate().alpha(1f).translationY(0f).setDuration(260).start();
        }
        applyInsets();
        updateLocationTracking();
    }

    private void fillDetails(boolean reserving) {
        LinearLayout content = beginBody();

        TextView title = text("Lakeside Cabin", 28, 600, palette.ink);
        title.setId(R.id.listing_title);
        title.setAccessibilityHeading(true);
        title.setLetterSpacing(-0.02f);
        add(content, title, MATCH, WRAP, 0);

        LinearLayout place = row();
        ImageView pin = icon(R.drawable.ic_pin, 15, palette.caption);
        pin.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        place.addView(pin);
        // With -LakesideAuditFaults YES the place is drawn in a grey with too little contrast.
        int placeColor = state.options.auditFaults ? (palette.dark ? 0xFF4A4D55 : 0xFFB8BCC4) : palette.caption;
        TextView location = text("Dolomites, Italy", 14, 400, placeColor);
        location.setId(R.id.location);
        LinearLayout.LayoutParams locationParams = new LinearLayout.LayoutParams(0, WRAP, 1f);
        locationParams.leftMargin = dp(4);
        place.addView(location, locationParams);
        TextView rating = text("4.9", 14, 600, palette.ink);
        rating.setId(R.id.rating);
        Drawable star = getDrawable(R.drawable.ic_star).mutate();
        star.setTint(palette.ink);
        star.setBounds(0, 0, dp(13), dp(13));
        rating.setCompoundDrawablesRelative(star, null, null, null);
        rating.setCompoundDrawablePadding(dp(3));
        rating.setContentDescription(Texts.t("Rated 4.9 out of 5"));
        place.addView(rating);
        add(content, place, MATCH, WRAP, 6);

        add(content, divider(), MATCH, hairline(), 18);
        LinearLayout pair = row();
        pair.setPadding(0, dp(14), 0, dp(14));
        pair.addView(detail("Dates", "Jun 12 – 15", R.id.dates), new LinearLayout.LayoutParams(0, WRAP, 1f));
        pair.addView(divider(), new LinearLayout.LayoutParams(hairline(), MATCH));
        View guests = detail("Guests", "2 adults", R.id.guests);
        guests.setPadding(dp(16), 0, 0, 0);
        pair.addView(guests, new LinearLayout.LayoutParams(0, WRAP, 1f));
        add(content, pair, MATCH, WRAP, 0);
        add(content, divider(), MATCH, hairline(), 0);

        add(content, summary("Total", "$384", R.id.total), MATCH, WRAP, 16);

        boolean confirming = state.sheet == DemoState.Sheet.CONFIRMING;
        String label = confirming ? "Confirming…" : reserving ? "Reserving…" : "Reserve";
        Button reserve = button(label, R.id.reserve, false, this::reserve);
        reserve.setEnabled(!reserving && !confirming);
        addAction(reserve, 16, false);
    }

    private void fillOutcome(BookingClient.Result result) {
        LinearLayout content = beginBody();
        content.setGravity(Gravity.CENTER_HORIZONTAL);
        boolean booked = result.kind == BookingClient.Kind.CONFIRMED;

        FrameLayout badge = new FrameLayout(this);
        GradientDrawable circle = new GradientDrawable();
        circle.setShape(GradientDrawable.OVAL);
        circle.setColor(booked ? palette.successBack : palette.failBack);
        badge.setBackground(circle);
        badge.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS);
        if (booked) {
            badge.addView(icon(R.drawable.ic_check, 34, palette.successInk),
                new FrameLayout.LayoutParams(dp(34), dp(34), Gravity.CENTER));
        } else {
            TextView mark = text("!", 34, 600, palette.failInk);
            mark.setGravity(Gravity.CENTER);
            badge.addView(mark, new FrameLayout.LayoutParams(WRAP, WRAP, Gravity.CENTER));
        }
        add(content, badge, dp(72), dp(72), 4);

        String title;
        String message;
        if (booked) {
            title = "You’re booked!";
            message = "Lakeside Cabin · Jun 12 – 15";
        } else if (result.kind == BookingClient.Kind.REJECTED) {
            title = "Booking failed";
            message = "We couldn’t confirm your stay.";
        } else if (result.kind == BookingClient.Kind.NOT_CONFIRMED) {
            title = "Not confirmed";
            message = "We couldn’t confirm it’s you.";
        } else if (result.kind == BookingClient.Kind.UNAVAILABLE) {
            title = "Not confirmed";
            message = "Biometrics are not set up on this device.";
        } else {
            title = "No connection";
            message = "We saved your details.";
        }
        TextView heading = centered(text(title, 22, 600, palette.ink));
        heading.setId(R.id.outcome_title);
        heading.setAccessibilityHeading(true);
        add(content, heading, MATCH, WRAP, 18);
        TextView body = centered(text(message, 14, 400, palette.caption));
        body.setId(R.id.outcome_message);
        add(content, body, MATCH, WRAP, 6);
        if (!booked && result.status > 0) {
            TextView detail = centered(text(Texts.serverAnswered(result.status), 13, 400, palette.caption));
            detail.setId(R.id.outcome_detail);
            add(content, detail, MATCH, WRAP, 4);
        }
        final String code = result.code;
        Button action = booked
            ? button("View trip", R.id.outcome_action, true, () -> viewTrip(code))
            : button("Try again", R.id.outcome_action, false, this::reserve);
        addAction(action, 24, true);
    }

    private void fillTrip(String code) {
        LinearLayout content = beginBody();
        // On a phone on its side the spacing is tighter and the two rows share one line.
        boolean tight = wide && isShort();

        TextView status = text("Confirmed", 14, 600, palette.successInk);
        status.setId(R.id.trip_status);
        Drawable check = getDrawable(R.drawable.ic_check).mutate();
        check.setTint(palette.successInk);
        check.setBounds(0, 0, dp(16), dp(16));
        status.setCompoundDrawablesRelative(check, null, null, null);
        status.setCompoundDrawablePadding(dp(4));
        add(content, status, WRAP, WRAP, 0);

        TextView title = text("Your trip", 28, 600, palette.ink);
        title.setId(R.id.trip_title);
        title.setAccessibilityHeading(true);
        title.setLetterSpacing(-0.02f);
        add(content, title, MATCH, WRAP, 6);
        add(content, text("Lakeside Cabin · Dolomites, Italy", 14, 400, palette.caption), MATCH, WRAP, 4);

        add(content, divider(), MATCH, hairline(), tight ? 12 : 18);
        LinearLayout pair = row();
        pair.setPadding(0, dp(tight ? 10 : 14), 0, dp(tight ? 10 : 14));
        pair.addView(detail("Confirmation", code == null ? BookingClient.DEFAULT_CODE : code, R.id.trip_code),
            new LinearLayout.LayoutParams(0, WRAP, 1f));
        pair.addView(divider(), new LinearLayout.LayoutParams(hairline(), MATCH));
        View dates = detail("Dates", "Jun 12 – 15", R.id.trip_dates);
        dates.setPadding(dp(16), 0, 0, 0);
        pair.addView(dates, new LinearLayout.LayoutParams(0, WRAP, 1f));
        add(content, pair, MATCH, WRAP, 0);
        add(content, divider(), MATCH, hairline(), 0);

        add(content, summary("Paid", "$384", R.id.trip_total), MATCH, WRAP, tight ? 12 : 16);

        reminderButton = actionRow("Remind me", R.drawable.ic_bell, R.id.trip_reminder, this::remind);
        distanceButton = actionRow("Show distance", R.drawable.ic_pin, R.id.trip_distance, this::showDistance);
        if (tight) {
            LinearLayout actions = row();
            actions.addView(reminderButton, new LinearLayout.LayoutParams(0, dp(48), 1f));
            actions.addView(distanceButton, new LinearLayout.LayoutParams(0, dp(48), 1f));
            add(content, actions, MATCH, WRAP, 6);
        } else {
            add(content, reminderButton, MATCH, dp(48), 10);
            add(content, distanceButton, MATCH, dp(48), 0);
        }
        // Granted beforehand (by Tether, for example): the row starts locating by itself.
        boolean located = state.locating == DemoState.Locating.LOCATING || state.locating == DemoState.Locating.SHOWN;
        if (hasLocationPermission()) {
            if (!located) state.locating = DemoState.Locating.LOCATING;
        } else if (located) {
            state.locating = DemoState.Locating.IDLE;
        }
        updateTripRows();
        addAction(button("Done", R.id.trip_done, true, this::finishTrip), tight ? 8 : 12, true);
    }

    /** A row of Your trip that acts when pressed: an icon and a label in the accent colour. */
    private Button actionRow(String title, int icon, int id, Runnable action) {
        Button row = new Button(this);
        row.setId(id);
        row.setText(Texts.t(title));
        localize(row);
        row.setAllCaps(false);
        row.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        row.setTextSize(TypedValue.COMPLEX_UNIT_SP, 16);
        row.setTypeface(Typeface.create(Typeface.DEFAULT, 500, false));
        row.setStateListAnimator(null);
        row.setMinHeight(0);
        row.setMinimumHeight(0);
        row.setMinWidth(0);
        row.setMinimumWidth(0);
        row.setPadding(dp(4), 0, dp(4), 0);
        Drawable glyph = getDrawable(icon).mutate();
        glyph.setBounds(0, 0, dp(20), dp(20));
        row.setCompoundDrawablesRelative(glyph, null, null, null);
        row.setCompoundDrawablePadding(dp(12));
        GradientDrawable mask = new GradientDrawable();
        mask.setColor(Color.WHITE);
        mask.setCornerRadius(dp(12));
        row.setBackground(new RippleDrawable(ColorStateList.valueOf(palette.ripple), null, mask));
        row.setOnClickListener(view -> action.run());
        return row;
    }

    private int link() {
        return palette.dark ? 0xFF6E9BFF : ACCENT;
    }

    /** Sets the Reminder and Distance rows' labels and colours from the state. */
    private void updateTripRows() {
        if (reminderButton != null) {
            String label;
            switch (state.reminder) {
                case SET: label = "Reminder set"; break;
                case OFF: label = "Notifications are off"; break;
                default: label = "Remind me"; break;
            }
            styleRow(reminderButton, label, state.reminder == DemoState.Reminder.IDLE);
        }
        if (distanceButton != null) {
            String label;
            switch (state.locating) {
                case LOCATING: label = "Locating…"; break;
                case SHOWN: label = Texts.distance(state.shownKilometres); break;
                case OFF: label = "Location is off"; break;
                default: label = "Show distance"; break;
            }
            styleRow(distanceButton, label, state.locating == DemoState.Locating.IDLE);
        }
    }

    /** A row that still asks for something is drawn in the accent colour; one that reports, in ink. */
    private void styleRow(Button row, String label, boolean actionable) {
        row.setText(Texts.t(label));
        int color = actionable ? link() : palette.ink;
        row.setTextColor(color);
        for (Drawable drawable : row.getCompoundDrawablesRelative()) {
            if (drawable != null) drawable.setTint(actionable ? color : palette.caption);
        }
    }

    // MARK: Reminder

    private void remind() {
        if (Build.VERSION.SDK_INT >= 33
            && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[] { Manifest.permission.POST_NOTIFICATIONS }, ASK_NOTIFICATIONS);
            return;
        }
        notificationsAnswered(Reminders.enabled(this));
    }

    private void notificationsAnswered(boolean granted) {
        Events.info("notifications " + (granted ? "granted" : "denied"));
        if (granted) {
            state.reminder = DemoState.Reminder.SET;
            Reminders.schedule(this);
        } else {
            state.reminder = DemoState.Reminder.OFF;
        }
        updateTripRows();
    }

    // MARK: Distance

    private boolean hasLocationPermission() {
        return checkSelfPermission(Manifest.permission.ACCESS_FINE_LOCATION) == PackageManager.PERMISSION_GRANTED
            || checkSelfPermission(Manifest.permission.ACCESS_COARSE_LOCATION) == PackageManager.PERMISSION_GRANTED;
    }

    private void showDistance() {
        if (state.locating == DemoState.Locating.LOCATING || state.locating == DemoState.Locating.SHOWN) return;
        if (!hasLocationPermission()) {
            // Fine location is asked for with coarse, as Android 12 and newer require; the person
            // may still grant only an approximate location, which the row uses as well.
            requestPermissions(new String[] {
                Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION,
            }, ASK_LOCATION);
            return;
        }
        locationAnswered(true);
    }

    private void locationAnswered(boolean granted) {
        Events.info("location " + (granted ? "granted" : "denied"));
        state.locating = granted ? DemoState.Locating.LOCATING : DemoState.Locating.OFF;
        updateTripRows();
        updateLocationTracking();
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        boolean any = false;
        for (int result : grantResults) any |= result == PackageManager.PERMISSION_GRANTED;
        if (requestCode == ASK_NOTIFICATIONS) {
            notificationsAnswered(any && Reminders.enabled(this));
        } else if (requestCode == ASK_LOCATION) {
            locationAnswered(any);
        }
    }

    /**
     * Listens to the device's location while Your trip shows a distance on a started activity, and
     * stops listening otherwise.
     */
    private void updateLocationTracking() {
        boolean wanted = started
            && state.screen == DemoState.Screen.LISTING
            && state.sheet == DemoState.Sheet.TRIP
            && (state.locating == DemoState.Locating.LOCATING || state.locating == DemoState.Locating.SHOWN)
            && hasLocationPermission();
        LocationManager manager = getSystemService(LocationManager.class);
        if (manager == null) return;
        if (!wanted) {
            if (locationListener != null) manager.removeUpdates(locationListener);
            locationListener = null;
            return;
        }
        if (locationListener != null) return;
        // Every method is implemented: on Android 10 (API 29) only onLocationChanged has no
        // default body, and a lambda would fail when a provider is turned on or off.
        locationListener = new LocationListener() {
            @Override
            public void onLocationChanged(Location location) {
                located(location);
            }

            @Override
            @SuppressWarnings("deprecation")
            public void onStatusChanged(String provider, int status, Bundle extras) {}

            @Override
            public void onProviderEnabled(String provider) {}

            @Override
            public void onProviderDisabled(String provider) {}
        };
        Location newest = null;
        try {
            for (String provider : manager.getProviders(true)) {
                if (LocationManager.PASSIVE_PROVIDER.equals(provider)) continue;
                manager.requestLocationUpdates(provider, 1000L, 0f, locationListener, Looper.getMainLooper());
                Location last = manager.getLastKnownLocation(provider);
                if (last != null && (newest == null || last.getTime() > newest.getTime())) newest = last;
            }
        } catch (SecurityException | IllegalArgumentException error) {
            Events.error("location unavailable: " + error.getMessage());
        }
        if (newest != null) located(newest);
    }

    private void located(Location location) {
        long shown = Distance.shownKilometres(
            Distance.kilometresToCabin(location.getLatitude(), location.getLongitude()));
        boolean changed = shown != state.shownKilometres;
        state.shownKilometres = shown;
        if (changed) Events.info("distance km=" + shown);
        if (changed || state.locating != DemoState.Locating.SHOWN) {
            state.locating = DemoState.Locating.SHOWN;
            updateTripRows();
        }
    }

    private View detail(String title, String value, int id) {
        LinearLayout column = new LinearLayout(this);
        column.setOrientation(LinearLayout.VERTICAL);
        column.setId(id);
        column.setFocusable(true);
        column.setContentDescription(Texts.pair(title, value));
        TextView label = text(title, 13, 400, palette.caption);
        label.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        column.addView(label);
        TextView text = text(value, 16, 600, palette.ink);
        text.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(WRAP, WRAP);
        params.topMargin = dp(4);
        column.addView(text, params);
        return column;
    }

    private View summary(String title, String value, int id) {
        LinearLayout line = row();
        line.setId(id);
        line.setFocusable(true);
        line.setContentDescription(Texts.pair(title, value));
        TextView label = text(title, 16, 500, palette.ink);
        label.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        line.addView(label, new LinearLayout.LayoutParams(0, WRAP, 1f));
        TextView amount = text(value, 20, 600, palette.ink);
        amount.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        line.addView(amount);
        return line;
    }

    private void goBack() {
        state.generation++;
        state.screen = DemoState.Screen.STAYS;
        state.sheet = DemoState.Sheet.DETAILS;
        render();
    }

    private void toggleFavorite() {
        state.favorite = !state.favorite;
        Events.info("favorite " + (state.favorite ? "saved" : "removed"));
        updateFavorite();
        favoriteButton.animate().scaleX(1.15f).scaleY(1.15f).setDuration(110)
            .withEndAction(() -> favoriteButton.animate().scaleX(1f).scaleY(1f).setDuration(140).start()).start();
    }

    /**
     * Reserve and Try again. With -LakesideConfirm biometrics the person confirms first, and
     * nothing is sent unless they do; otherwise the booking starts at once.
     */
    private void reserve() {
        if (state.sheet == DemoState.Sheet.RESERVING || state.sheet == DemoState.Sheet.CONFIRMING) return;
        if (state.options.confirm == DemoOptions.Confirm.NONE) {
            book();
            return;
        }
        state.sheet = DemoState.Sheet.CONFIRMING;
        renderSheet();
        Events.info("confirm start");
        final int generation = state.generation;
        state.confirmation = Confirmation.ask(this, new Confirmation.Answer() {
            @Override
            public void confirmed() {
                DemoState shared = DemoState.shared();
                if (!answers(shared, generation)) return;
                shared.confirmation = null;
                Events.info("confirm ok");
                MainActivity activity = current;
                if (activity != null) {
                    activity.book();
                } else {
                    shared.sheet = DemoState.Sheet.DETAILS;
                }
            }

            @Override
            public void notConfirmed(Confirmation.Failure failure) {
                DemoState shared = DemoState.shared();
                if (!answers(shared, generation)) return;
                shared.confirmation = null;
                Events.error("confirm failed reason=" + failure.name().toLowerCase(java.util.Locale.ROOT));
                BookingClient.Kind kind = failure == Confirmation.Failure.UNAVAILABLE
                    ? BookingClient.Kind.UNAVAILABLE : BookingClient.Kind.NOT_CONFIRMED;
                shared.outcome = new BookingClient.Result(kind, null, 0);
                shared.sheet = DemoState.Sheet.OUTCOME;
                refreshCurrent(false);
            }
        });
    }

    /** Whether an answer of the biometric prompt still belongs to what the app shows. */
    private static boolean answers(DemoState shared, int generation) {
        return generation == shared.generation && shared.sheet == DemoState.Sheet.CONFIRMING;
    }

    private void book() {
        state.sheet = DemoState.Sheet.RESERVING;
        state.attempts++;
        renderSheet();
        final int attempt = state.attempts;
        final int generation = state.generation;
        final DemoOptions options = state.options.copy();
        final Storage storage = state.storage;
        Events.info("reserve start attempt=" + attempt);
        final long start = SystemClock.elapsedRealtime();
        WORKER.execute(() -> {
            BookingClient.Result result = BookingClient.book(options, attempt);
            long duration = SystemClock.elapsedRealtime() - start;
            switch (result.kind) {
                case CONFIRMED:
                    Events.info("reserve booked id=" + result.code + " duration_ms=" + duration);
                    if (options.remember && storage != null) {
                        try {
                            Events.info("trips saved count=" + storage.appendTrip(result.code));
                        } catch (IOException error) {
                            Events.error("trips not saved: " + error.getMessage());
                        }
                    }
                    break;
                case REJECTED:
                    Events.error("reserve failed status=" + (result.status > 0 ? String.valueOf(result.status) : "none")
                        + " duration_ms=" + duration);
                    break;
                default:
                    Events.error("reserve offline duration_ms=" + duration);
                    break;
            }
            MAIN.post(() -> {
                DemoState shared = DemoState.shared();
                if (generation != shared.generation) return;
                shared.outcome = result;
                shared.sheet = DemoState.Sheet.OUTCOME;
                refreshCurrent(false);
            });
        });
    }

    private void viewTrip(String code) {
        state.tripCode = code;
        state.sheet = DemoState.Sheet.TRIP;
        renderSheet();
    }

    private void finishTrip() {
        state.sheet = DemoState.Sheet.DETAILS;
        renderSheet();
    }

    private void buildStays() {
        ScrollView scroll = new ScrollView(this);
        scroll.setFillViewport(true);
        root.addView(scroll, new FrameLayout.LayoutParams(MATCH, MATCH));
        staysContent = new LinearLayout(this);
        staysContent.setOrientation(LinearLayout.VERTICAL);
        scroll.addView(staysContent, new FrameLayout.LayoutParams(MATCH, WRAP));

        LinearLayout header = row();
        TextView title = text("Stays", 32, 700, palette.ink);
        title.setId(R.id.stays_title);
        title.setAccessibilityHeading(true);
        header.addView(title, new LinearLayout.LayoutParams(0, WRAP, 1f));
        Button signOut = new Button(this);
        signOut.setId(R.id.sign_out);
        signOut.setText(Texts.t("Sign out"));
        localize(signOut);
        signOut.setAllCaps(false);
        signOut.setTextSize(TypedValue.COMPLEX_UNIT_SP, 16);
        signOut.setTypeface(Typeface.create(Typeface.DEFAULT, 500, false));
        signOut.setTextColor(palette.dark ? 0xFF6E9BFF : ACCENT);
        signOut.setStateListAnimator(null);
        GradientDrawable mask = new GradientDrawable();
        mask.setColor(Color.WHITE);
        mask.setCornerRadius(dp(24));
        signOut.setBackground(new RippleDrawable(ColorStateList.valueOf(palette.ripple), null, mask));
        signOut.setPadding(dp(12), 0, dp(12), 0);
        signOut.setMinWidth(0);
        signOut.setMinimumWidth(0);
        signOut.setOnClickListener(view -> signOut());
        header.addView(signOut, new LinearLayout.LayoutParams(WRAP, dp(48)));
        add(staysContent, header, MATCH, WRAP, 0);

        LinearLayout card = row();
        card.setId(R.id.stay_lakeside_cabin);
        card.setClickable(true);
        card.setFocusable(true);
        card.setPadding(dp(12), dp(12), dp(14), dp(12));
        GradientDrawable cardShape = new GradientDrawable();
        cardShape.setColor(palette.card);
        cardShape.setCornerRadius(dp(16));
        card.setBackground(new RippleDrawable(ColorStateList.valueOf(palette.ripple), cardShape, cardShape));
        String bookedId = state.options.remember && state.storage != null ? state.storage.latestTripId() : null;
        card.setContentDescription(Texts.t("Lakeside Cabin, Dolomites, Italy, rated 4.9, $128 a night")
            + (state.favorite ? Texts.t(", saved") : "")
            + (bookedId != null ? Texts.t(", booked, ") + bookedId : ""));
        card.setOnClickListener(view -> openListing());

        ImageView thumbnail = new ImageView(this);
        thumbnail.setImageResource(R.drawable.cabin);
        thumbnail.setScaleType(ImageView.ScaleType.CENTER_CROP);
        thumbnail.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        thumbnail.setOutlineProvider(new ViewOutlineProvider() {
            @Override
            public void getOutline(View view, Outline outline) {
                outline.setRoundRect(0, 0, view.getWidth(), view.getHeight(), dp(12));
            }
        });
        thumbnail.setClipToOutline(true);
        card.addView(thumbnail, new LinearLayout.LayoutParams(dp(64), dp(64)));

        LinearLayout texts = new LinearLayout(this);
        texts.setOrientation(LinearLayout.VERTICAL);
        texts.addView(text("Lakeside Cabin", 17, 600, palette.ink));
        if (bookedId != null) {
            TextView status = text(Texts.booked(bookedId), 14, 600, palette.successInk);
            status.setId(R.id.stay_status);
            texts.addView(status);
        }
        texts.addView(text("Dolomites, Italy · ★ 4.9", 14, 400, palette.caption));
        texts.addView(text("$128 night · $384 total", 14, 400, palette.ink));
        LinearLayout.LayoutParams textParams = new LinearLayout.LayoutParams(0, WRAP, 1f);
        textParams.leftMargin = dp(14);
        card.addView(texts, textParams);

        if (state.favorite) {
            ImageView saved = icon(R.drawable.ic_heart_filled, 20, FAVORITE);
            saved.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
            LinearLayout.LayoutParams savedParams = new LinearLayout.LayoutParams(dp(20), dp(20));
            savedParams.rightMargin = dp(10);
            card.addView(saved, savedParams);
        }
        ImageView chevron = icon(R.drawable.ic_chevron_right, 16, palette.caption);
        chevron.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        card.addView(chevron, new LinearLayout.LayoutParams(dp(16), dp(16)));
        add(staysContent, card, MATCH, WRAP, 16);

        TextView footer = text("One stay matches Jun 12 – 15 for 2 adults.", 13, 400, palette.caption);
        footer.setPadding(dp(4), 0, dp(4), 0);
        add(staysContent, footer, MATCH, WRAP, 12);

        // Sign out sits in the title bar, so House rules is the last row of the list.
        LinearLayout rules = row();
        rules.setId(R.id.house_rules);
        rules.setClickable(true);
        rules.setFocusable(true);
        rules.setMinimumHeight(dp(56));
        rules.setPadding(dp(14), dp(12), dp(14), dp(12));
        GradientDrawable rulesShape = new GradientDrawable();
        rulesShape.setColor(palette.card);
        rulesShape.setCornerRadius(dp(16));
        rules.setBackground(new RippleDrawable(ColorStateList.valueOf(palette.ripple), rulesShape, rulesShape));
        rules.setContentDescription(Texts.t("House rules"));
        rules.setOnClickListener(view -> openRules());
        ImageView rulesIcon = icon(R.drawable.ic_rules, 22, link());
        rulesIcon.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        rules.addView(rulesIcon, new LinearLayout.LayoutParams(dp(22), dp(22)));
        TextView rulesLabel = text("House rules", 17, 500, palette.ink);
        LinearLayout.LayoutParams rulesLabelParams = new LinearLayout.LayoutParams(0, WRAP, 1f);
        rulesLabelParams.leftMargin = dp(14);
        rules.addView(rulesLabel, rulesLabelParams);
        ImageView rulesChevron = icon(R.drawable.ic_chevron_right, 16, palette.caption);
        rulesChevron.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        rules.addView(rulesChevron, new LinearLayout.LayoutParams(dp(16), dp(16)));
        add(staysContent, rules, MATCH, WRAP, 24);
    }

    private void openRules() {
        state.show(DemoOptions.StartScreen.RULES);
        render();
    }

    /**
     * House rules: the photo with Back over it, and on the sheet the heading and a web view of the
     * bundled house-rules.html. The page is inspectable, and takes the app's look through the
     * data-theme attribute; the web view stays hidden until that is set so it never flashes.
     */
    private void buildRules() {
        buildPhotoScreen(true);
        LinearLayout content = sheetContent;

        TextView title = text("House rules", 28, 600, palette.ink);
        title.setId(R.id.house_rules_title);
        title.setAccessibilityHeading(true);
        title.setLetterSpacing(-0.02f);
        add(content, title, MATCH, WRAP, 0);

        WebView.setWebContentsDebuggingEnabled(true);
        WebView web = new WebView(this);
        web.setId(R.id.house_rules_web);
        web.getSettings().setJavaScriptEnabled(true);
        web.setBackgroundColor(Color.TRANSPARENT);
        web.setVerticalScrollBarEnabled(false);
        web.setAlpha(0f);
        // The page's look and language are attributes of its <html> element; the page redraws
        // its texts when data-lang changes. The activity, and with it this web view, is created
        // again when the device's language changes, and a change of -LakesideLanguage through
        // lakeside-demo://configure draws the screen again, so the attributes are set on load.
        // The page keeps "I agree" to itself, and a rotation or a change of look creates the
        // activity and this web view again. So the page's button also tells the app, and a page
        // loaded again in the same visit has its button pressed for it.
        final int generation = state.generation;
        web.addJavascriptInterface(new RulesPage(generation), "lakesideApp");
        // On a phone on its side the web view takes the height that is left and the page scrolls
        // inside it, with what it says about agreeing and its button held at the bottom.
        final boolean tight = wide && isShort();
        final String sheetColor = String.format(java.util.Locale.ROOT, "#%06X", palette.sheet & 0xFFFFFF);
        final String pin = !tight ? "" : "(function () { var status = document.getElementById('status');"
            + " var foot = document.createElement('div');"
            + " foot.style.cssText = 'position:sticky;bottom:0;padding-bottom:2px;background:" + sheetColor
            + ";box-shadow:0 -10px 10px -2px " + sheetColor + "';"
            + " status.before(foot); foot.append(status, document.getElementById('agree'));"
            + " status.style.margin = '0 0 8px'; document.body.style.paddingBottom = '0'; })(); ";
        final String script = pin + "document.documentElement.setAttribute('data-theme', '" + (palette.dark ? "dark" : "light")
            + "'); document.documentElement.setAttribute('data-lang', '" + Texts.code() + "');"
            + " document.getElementById('agree').addEventListener('click', function () { lakesideApp.agreed(); });"
            + (state.rulesAgreedGeneration == generation ? " document.getElementById('agree').click();" : "");
        web.setWebViewClient(new WebViewClient() {
            private boolean loaded;

            @Override
            public void onPageFinished(WebView view, String url) {
                if (loaded) return;
                loaded = true;
                // A page is a whole number of CSS pixels wide, rounded up from the view's width,
                // which cuts the right edge off its button. Give the body the view's exact width.
                String fit = view.getWidth() == 0 ? "" : "document.body.style.width = '"
                    + view.getWidth() / getResources().getDisplayMetrics().density + "px'; ";
                view.evaluateJavascript(fit + script, value -> view.animate().alpha(1f).setDuration(160).start());
                // Once per visit: a rotation loads the page again but is not a new event.
                DemoState shared = DemoState.shared();
                if (generation == shared.generation && shared.rulesLoggedGeneration != generation) {
                    shared.rulesLoggedGeneration = generation;
                    Events.info("rules loaded");
                }
            }
        });
        web.loadUrl("file:///android_asset/house-rules.html");
        if (tight) {
            LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(MATCH, 0, 1f);
            params.topMargin = dp(8);
            content.addView(web, params);
        } else {
            add(content, web, MATCH, WRAP, 8);
        }
    }

    /** What the House rules page calls: `lakesideApp.agreed()` when its rules are agreed to. */
    private static final class RulesPage {
        private final int generation;

        RulesPage(int generation) {
            this.generation = generation;
        }

        /** Called on the web view's own thread, so the state is changed on the main one. */
        @JavascriptInterface
        public void agreed() {
            new Handler(Looper.getMainLooper()).post(() -> {
                DemoState shared = DemoState.shared();
                if (shared.generation == generation) shared.rulesAgreedGeneration = generation;
            });
        }
    }

    private void openListing() {
        state.screen = DemoState.Screen.LISTING;
        state.sheet = DemoState.Sheet.DETAILS;
        render();
    }

    private void signOut() {
        if (state.options.remember && state.storage != null && state.storage.session() != null) {
            state.storage.removeSession();
            Events.info("session removed");
        }
        state.generation++;
        state.email = "";
        state.password = "";
        state.signInError = null;
        state.signingIn = false;
        state.screen = DemoState.Screen.SIGN_IN;
        render();
    }

    private int dp(float value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }

    private int hairline() {
        return Math.max(1, Math.round(getResources().getDisplayMetrics().density * 0.75f));
    }

    private TextView text(String value, float size, int weight, int color) {
        TextView view = new TextView(this);
        view.setText(Texts.t(value));
        localize(view);
        view.setTextSize(TypedValue.COMPLEX_UNIT_SP, size);
        view.setTypeface(Typeface.create(Typeface.DEFAULT, weight, false));
        view.setTextColor(color);
        return view;
    }

    /**
     * Draws Japanese with Japanese glyphs also on a device in another language: without this, the
     * Han characters a text shares with Chinese are drawn in the device locale's style.
     */
    private static void localize(TextView view) {
        if (Texts.japanese()) view.setTextLocale(Texts.JAPANESE);
    }

    private static TextView centered(TextView view) {
        view.setGravity(Gravity.CENTER_HORIZONTAL);
        return view;
    }

    private ImageView icon(int drawable, int size, int tint) {
        ImageView view = new ImageView(this);
        view.setImageResource(drawable);
        view.setImageTintList(ColorStateList.valueOf(tint));
        view.setLayoutParams(new LinearLayout.LayoutParams(dp(size), dp(size)));
        return view;
    }

    private LinearLayout row() {
        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        return row;
    }

    private View divider() {
        View view = new View(this);
        view.setBackgroundColor(palette.divider);
        view.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        return view;
    }

    private Button button(String title, int id, boolean strong, Runnable action) {
        Button button = new Button(this);
        button.setId(id);
        button.setText(Texts.t(title));
        localize(button);
        button.setAllCaps(false);
        button.setTextSize(TypedValue.COMPLEX_UNIT_SP, 17);
        button.setTypeface(Typeface.create(Typeface.DEFAULT, 600, false));
        button.setTextColor(strong ? palette.strongInk : Color.WHITE);
        button.setStateListAnimator(null);
        button.setMinHeight(0);
        button.setMinimumHeight(0);
        button.setMinWidth(0);
        button.setMinimumWidth(0);
        GradientDrawable shape = new GradientDrawable();
        shape.setColor(strong ? palette.strong : ACCENT);
        shape.setCornerRadius(dp(26));
        button.setBackground(new RippleDrawable(ColorStateList.valueOf(0x33FFFFFF), shape, null));
        button.setOnClickListener(view -> action.run());
        return button;
    }

    private void add(LinearLayout parent, View child, int width, int height, int topMargin) {
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(width, height);
        params.topMargin = dp(topMargin);
        parent.addView(child, params);
    }

    private interface TextSink {
        void accept(String value);
    }

    /**
     * The sheet's column, as tall as what it holds or its minimum height, whichever is more. A
     * LinearLayout measured "at most" hands that whole height to a weighted child, so the spacer
     * that keeps an outcome's button at the bottom would push the photo off the screen. Side by
     * side the column is bounded by the screen's height instead.
     */
    private static final class SheetContent extends LinearLayout {
        private final boolean bounded;

        SheetContent(android.content.Context context, boolean bounded) {
            super(context);
            this.bounded = bounded;
        }

        @Override
        protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {
            if (!bounded && MeasureSpec.getMode(heightMeasureSpec) == MeasureSpec.AT_MOST) {
                heightMeasureSpec = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED);
            }
            super.onMeasure(widthMeasureSpec, heightMeasureSpec);
        }
    }

    /**
     * A sheet's content and its main button, side by side with the photo. The button follows the
     * content, or sits at the bottom of the sheet, as long as both fit; on a screen too short for
     * that the content scrolls and the button stays in view, whatever the content's height.
     */
    private static final class PinnedSheet extends ViewGroup {
        private final ScrollView body;
        /** Under a height of {@code room} the content could not be used, so the gap gives way. */
        private final int smallestGap;
        private final int room;
        private View action;
        private int actionHeight;
        private int gap;
        private int measuredGap;
        private int minimumHeight;
        private boolean atBottom;

        PinnedSheet(android.content.Context context, ScrollView body, int smallestGap, int room) {
            super(context);
            this.body = body;
            this.smallestGap = smallestGap;
            this.room = room;
            addView(body);
        }

        void setAction(View action, int height, int gap, int minimumHeight, boolean atBottom) {
            this.action = action;
            this.actionHeight = height;
            this.gap = gap;
            this.minimumHeight = minimumHeight;
            this.atBottom = atBottom;
            addView(action);
        }

        @Override
        protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {
            int width = MeasureSpec.getSize(widthMeasureSpec);
            int exactWidth = MeasureSpec.makeMeasureSpec(width, MeasureSpec.EXACTLY);
            boolean limited = MeasureSpec.getMode(heightMeasureSpec) != MeasureSpec.UNSPECIFIED;
            int limit = limited ? MeasureSpec.getSize(heightMeasureSpec) : Integer.MAX_VALUE;
            int below = 0;
            if (action != null) {
                action.measure(exactWidth, MeasureSpec.makeMeasureSpec(actionHeight, MeasureSpec.EXACTLY));
                measuredGap = Math.max(Math.min(gap, smallestGap), Math.min(gap, limit - actionHeight - room));
                below = measuredGap + actionHeight;
            }
            body.measure(exactWidth, limited
                ? MeasureSpec.makeMeasureSpec(Math.max(0, limit - below), MeasureSpec.AT_MOST)
                : MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED));
            int height = Math.max(body.getMeasuredHeight() + below, minimumHeight);
            setMeasuredDimension(width, Math.min(height, limit));
        }

        @Override
        protected void onLayout(boolean changed, int left, int top, int right, int bottom) {
            int width = right - left;
            body.layout(0, 0, width, body.getMeasuredHeight());
            if (action == null) return;
            int y = atBottom ? bottom - top - actionHeight : body.getMeasuredHeight() + measuredGap;
            action.layout(0, y, width, y + actionHeight);
        }
    }

    private static final class Watcher implements TextWatcher {
        private final TextSink sink;

        Watcher(TextSink sink) {
            this.sink = sink;
        }

        @Override
        public void beforeTextChanged(CharSequence text, int start, int count, int after) {}

        @Override
        public void onTextChanged(CharSequence text, int start, int before, int count) {}

        @Override
        public void afterTextChanged(Editable text) {
            sink.accept(text.toString());
        }
    }

    private static final class Palette {
        final boolean dark;
        final int sheet;
        final int ink;
        final int caption;
        final int divider;
        final int field;
        final int fieldBorder;
        final int chip;
        final int chipInk;
        final int strong;
        final int strongInk;
        final int successBack;
        final int successInk;
        final int failBack;
        final int failInk;
        final int group;
        final int card;
        final int ripple;

        Palette(boolean dark) {
            this.dark = dark;
            sheet = dark ? 0xFF16171C : 0xFFFFFFFF;
            ink = dark ? 0xFFFFFFFF : 0xFF15161B;
            caption = dark ? 0xFFB9BECD : 0xFF717580;
            divider = dark ? 0xFF373943 : 0xFFE9E9EE;
            field = dark ? 0xFF22242B : 0xFFF6F7F8;
            fieldBorder = dark ? 0xFF3A3D47 : 0xFFDCDEE4;
            chip = dark ? 0xE614141A : 0xEAFFFFFF;
            chipInk = dark ? 0xFFFFFFFF : 0xFF15171D;
            strong = dark ? 0xFFFFFFFF : 0xFF18191D;
            strongInk = dark ? 0xFF15161B : 0xFFFFFFFF;
            successBack = dark ? 0xFF0F3A27 : 0xFFDBF8E9;
            successInk = dark ? 0xFF4FD99A : 0xFF029256;
            failBack = dark ? 0xFF45201A : 0xFFFFE7E2;
            failInk = dark ? 0xFFFF7A63 : 0xFFD43A22;
            group = dark ? 0xFF000000 : 0xFFF2F3F6;
            card = dark ? 0xFF1C1D22 : 0xFFFFFFFF;
            ripple = dark ? 0x33FFFFFF : 0x22000000;
        }
    }
}
